//! Images and text files attached to a message: what each backend is sent, the limits, and
//! how attachments follow a message through the draft, try again, edit and waiting.

use serde_json::{Value, json};

use super::conversation_tests::{
    bodies, created, event, hermes_instructions, hermes_run, invalid, system,
};
use super::tests::{Rig, reply, rig, rig_with};
use super::waiting_tests::{
    HELD, NEXT, RUN, SENT, accepted, assistant, capabilities, completed, delta, pause, slow_chat,
    stalled_chat, steer_bodies, steered, tool_completed, tool_started, user, whole_run,
};
use super::*;
use crate::attachment::base64;
use crate::attachment::tests::{jpeg, png};
use crate::testkit::{FakeServer, Reply, Step};

impl Rig {
    fn attach(
        &self,
        session: &SessionId,
        name: &str,
        media_type: &str,
        bytes: &[u8],
    ) -> Attachment {
        self.engine
            .attach(session, name, media_type, bytes, AttachTo::Draft)
            .unwrap()
    }

    fn refusal(&self, session: &SessionId, name: &str, media_type: &str, bytes: &[u8]) -> String {
        invalid(
            self.engine
                .attach(session, name, media_type, bytes, AttachTo::Draft)
                .unwrap_err(),
        )
    }

    /// Each message in the conversation with the names of its attachments.
    fn attached(&self, session: &SessionId) -> Vec<(String, Vec<String>)> {
        self.engine
            .open(session)
            .unwrap()
            .items
            .into_iter()
            .filter_map(|item| match item {
                ThreadItem::Message {
                    author: Author::You,
                    text,
                    attachments,
                    ..
                } => Some((text, attachments.into_iter().map(|a| a.name).collect())),
                _ => None,
            })
            .collect()
    }

    fn draft_names(&self, session: &SessionId) -> Vec<String> {
        self.engine
            .open(session)
            .unwrap()
            .draft_attachments
            .into_iter()
            .map(|a| a.name)
            .collect()
    }

    fn returned_attachments(&self) -> Vec<Vec<String>> {
        lock(&self.sink.updates)
            .iter()
            .filter_map(|update| match update {
                ViewUpdate::Returned { attachments, .. } => {
                    Some(attachments.iter().map(|a| a.name.clone()).collect())
                }
                _ => None,
            })
            .collect()
    }
}

fn image_part(media_type: &str, bytes: &[u8]) -> Value {
    json!({
        "type": "image_url",
        "image_url": { "url": format!("data:{media_type};base64,{}", base64(bytes)) },
    })
}

fn text_part(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn file_block(name: &str, content: &str) -> String {
    format!("Attached file: {name}\n```\n{content}\n```")
}

/// An image header padded to `size` bytes, which passes the checks.
fn padded_png(size: usize) -> Vec<u8> {
    let mut bytes = png(16, 16);
    bytes.resize(size, 0);
    bytes
}

// What is sent

#[tokio::test]
async fn a_chat_message_sends_files_as_text_and_images_as_parts() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    let shot = png(8, 6);

    rig.attach(&session, "build.log", "text/plain", b"error: one");
    rig.attach(&session, "shot.png", "image/png", &shot);
    rig.chat(&server, &session, "What failed?", "Line one.")
        .await;

    let chats = bodies(&server, "/chat/completions");
    let question = format!("What failed?\n\n{}", file_block("build.log", "error: one"));
    assert_eq!(
        chats[0]["messages"],
        json!([
            system(),
            { "role": "user", "content": [text_part(&question), image_part("image/png", &shot)] },
        ])
    );
    // The message is kept as written, with its attachments beside it.
    assert_eq!(
        rig.attached(&session),
        [(
            "What failed?".to_owned(),
            vec!["build.log".to_owned(), "shot.png".to_owned()]
        )]
    );
}

#[tokio::test]
async fn a_chat_message_can_be_an_image_alone_or_a_file_alone() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    let photo = jpeg(40, 30);

    rig.attach(&session, "photo.jpg", "image/jpeg", &photo);
    rig.chat(&server, &session, "", "A photo.").await;
    rig.attach(&session, "notes.md", "text/markdown", b"# Notes");
    rig.chat(&server, &session, "  ", "Notes.").await;

    let chats = bodies(&server, "/chat/completions");
    assert_eq!(
        chats[0]["messages"][1],
        json!({ "role": "user", "content": [image_part("image/jpeg", &photo)] })
    );
    assert_eq!(
        chats[1]["messages"][3],
        user(&file_block("notes.md", "# Notes"))
    );
}

#[tokio::test]
async fn several_attachments_go_in_the_order_they_were_added() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    let first = png(1, 1);
    let second = jpeg(2, 2);

    rig.attach(&session, "one.png", "image/png", &first);
    rig.attach(&session, "a.txt", "text/plain", b"A");
    rig.attach(&session, "two.jpg", "image/jpeg", &second);
    rig.attach(&session, "b.txt", "text/plain", b"B\n");
    rig.chat(&server, &session, "Compare", "Done.").await;

    let text = format!(
        "Compare\n\n{}\n\n{}",
        file_block("a.txt", "A"),
        file_block("b.txt", "B")
    );
    assert_eq!(
        bodies(&server, "/chat/completions")[0]["messages"][1]["content"],
        json!([
            text_part(&text),
            image_part("image/png", &first),
            image_part("image/jpeg", &second)
        ])
    );
}

#[tokio::test]
async fn a_chat_history_sends_earlier_images_and_files_again() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    let shot = png(3, 3);

    rig.attach(&session, "shot.png", "image/png", &shot);
    rig.attach(&session, "app.log", "text/plain", b"boom");
    rig.chat(&server, &session, "Look", "I see it.").await;
    rig.chat(&server, &session, "And now?", "Still there.")
        .await;

    let earlier = format!("Look\n\n{}", file_block("app.log", "boom"));
    assert_eq!(
        bodies(&server, "/chat/completions")[1]["messages"],
        json!([
            system(),
            { "role": "user", "content": [text_part(&earlier), image_part("image/png", &shot)] },
            assistant("I see it."),
            user("And now?"),
        ])
    );
}

#[tokio::test]
async fn a_hermes_run_takes_images_as_a_message_list_and_files_as_text() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    let shot = png(5, 5);
    let photo = jpeg(6, 6);

    rig.attach(&session, "shot.png", "image/png", &shot);
    hermes_run(&server, "run_1", "One.");
    rig.engine.send(&session, "What is this?").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;

    rig.attach(&session, "photo.jpg", "image/jpeg", &photo);
    hermes_run(&server, "run_2", "Two.");
    rig.engine.send(&session, "").await.unwrap();
    rig.wait_until_done(&session, "Bot: Two.").await;

    rig.attach(&session, "build.log", "text/plain", b"warning");
    hermes_run(&server, "run_3", "Three.");
    rig.engine.send(&session, "And this").await.unwrap();
    rig.wait_until_done(&session, "Bot: Three.").await;

    rig.attach(&session, "a.txt", "text/plain", b"A");
    rig.attach(&session, "shot.png", "image/png", &shot);
    rig.attach(&session, "photo.jpg", "image/jpeg", &photo);
    hermes_run(&server, "run_4", "Four.");
    rig.engine.send(&session, "All of it").await.unwrap();
    rig.wait_until_done(&session, "Bot: Four.").await;

    let runs = bodies(&server, "/v1/runs");
    assert_eq!(
        runs[0],
        json!({
            "input": [{
                "role": "user",
                "content": [text_part("What is this?"), image_part("image/png", &shot)],
            }],
            "instructions": hermes_instructions(),
        })
    );
    assert_eq!(
        runs[1]["input"],
        json!([{ "role": "user", "content": [image_part("image/jpeg", &photo)] }])
    );
    assert_eq!(runs[1]["session_id"], "run_1");
    assert_eq!(
        runs[2]["input"],
        json!(format!(
            "And this\n\n{}",
            file_block("build.log", "warning")
        ))
    );
    assert_eq!(
        runs[3]["input"],
        json!([{
            "role": "user",
            "content": [
                text_part(&format!("All of it\n\n{}", file_block("a.txt", "A"))),
                image_part("image/png", &shot),
                image_part("image/jpeg", &photo),
            ],
        }])
    );
}

#[tokio::test]
async fn a_message_without_attachments_is_sent_as_plain_text() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    hermes_run(&server, RUN, "Hi.");
    rig.engine.send(&session, "Hello").await.unwrap();
    rig.wait_for(&session, RunState::Done).await;
    assert_eq!(bodies(&server, "/v1/runs")[0]["input"], "Hello");

    // The stored event has no attachments field.
    let events = rig.engine.inner.store.events_after(&session, 0, 1).unwrap();
    let stored = serde_json::to_value(&events[0].event).unwrap();
    assert_eq!(stored, json!({ "type": "user_message", "text": "Hello" }));
}

// Limits

#[tokio::test]
async fn files_that_cannot_be_attached_are_refused_with_a_reason() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;

    assert_eq!(
        rig.refusal(
            &session,
            "tool.bin",
            "application/octet-stream",
            &[0xC3, 0x28, 0, 1]
        ),
        "tool.bin can't be attached. Mosspit sends images and text files."
    );
    assert_eq!(
        rig.refusal(&session, "huge.log", "text/plain", &vec![b'a'; 200_001]),
        "huge.log is too long to attach. Text files can be up to 200 KB."
    );
    assert_eq!(
        rig.refusal(&session, "broken.png", "image/png", b"\x89PNG broken"),
        "broken.png couldn't be read as an image."
    );
    assert_eq!(
        rig.refusal(&session, "big.png", "image/png", &padded_png(1_500_001)),
        "big.png is too large to attach. Images can be up to 1.5 MB."
    );
    assert!(rig.draft_names(&session).is_empty());
    assert!(matches!(
        rig.engine.send(&session, "  ").await,
        Err(EngineError::Invalid(message)) if message == "The message is empty."
    ));
}

#[tokio::test]
async fn a_message_carries_up_to_ten_attachments_and_six_megabytes_of_images() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;

    for n in 0..4 {
        rig.attach(
            &session,
            &format!("{n}.png"),
            "image/png",
            &padded_png(1_500_000),
        );
    }
    assert_eq!(
        rig.refusal(&session, "5.png", "image/png", &png(1, 1)),
        "These images are too large to send together. Remove one and try again."
    );
    for n in 4..10 {
        rig.attach(&session, &format!("{n}.txt"), "text/plain", b"x");
    }
    assert_eq!(
        rig.refusal(&session, "10.txt", "text/plain", b"x"),
        "A message can carry up to 10 attachments."
    );
    assert_eq!(rig.draft_names(&session).len(), 10);
}

#[tokio::test]
async fn the_try_out_pane_takes_no_attachments() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig
        .engine
        .add_backend(NewBackend {
            kind: BackendKind::OpenAi,
            label: "Fake".into(),
            base_url: format!("{}/v1", server.url()),
            key: None,
            agent: String::new(),
        })
        .await
        .unwrap();
    let trial = rig
        .engine
        .trial_open(&backend.id, "", Some("test-model".into()))
        .unwrap();
    assert_eq!(
        rig.refusal(&trial.thread.session, "a.txt", "text/plain", b"x"),
        "Attachments can't be added while trying out a bot."
    );
}

// The draft

#[tokio::test]
async fn the_drafts_attachments_survive_a_restart_and_go_with_the_message() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot_with_instructions(&server).await.conversation;
    let kept = first.attach(&session, "keep.txt", "text/plain", b"keep");
    let gone = first.attach(&session, "gone.txt", "text/plain", b"gone");
    first.engine.remove_attachment(&session, &gone.id).unwrap();
    first.attach(&session, "shot.png", "image/png", &png(2, 2));
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    assert_eq!(second.draft_names(&session), ["keep.txt", "shot.png"]);
    let (attachment, bytes) = second.engine.attachment(&kept.id).unwrap();
    assert_eq!((attachment, bytes), (kept.clone(), b"keep".to_vec()));
    assert!(second.engine.attachment(&gone.id).is_err());
    second.chat(&server, &session, "Here", "Got them.").await;
    assert!(second.draft_names(&session).is_empty());
    // A sent attachment stays with its message.
    assert!(matches!(
        second.engine.remove_attachment(&session, &kept.id),
        Err(EngineError::Invalid(_))
    ));
    drop(second);

    let third = rig_with(Store::open(&path).unwrap());
    assert!(third.draft_names(&session).is_empty());
    assert_eq!(
        third.attached(&session),
        [(
            "Here".to_owned(),
            vec!["keep.txt".to_owned(), "shot.png".to_owned()]
        )]
    );
}

#[tokio::test]
async fn a_first_message_without_text_takes_its_title_from_the_first_attachment() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    rig.attach(&bot.conversation, "crash-report.txt", "text/plain", b"x");
    rig.attach(&bot.conversation, "screen.png", "image/png", &png(1, 1));
    rig.chat(&server, &bot.conversation, "", "Read.").await;
    assert_eq!(
        rig.engine.bot_view_of(&bot.id).unwrap().title,
        "crash-report.txt"
    );
}

#[tokio::test]
async fn a_conversation_with_only_an_attachment_in_its_draft_is_not_empty() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    rig.attach(&bot.conversation, "a.txt", "text/plain", b"x");
    let next = rig.engine.new_conversation(&bot.id).unwrap();
    assert_ne!(next.conversation, bot.conversation);
    rig.engine
        .open_conversation(&bot.id, &bot.conversation)
        .unwrap();
    assert_eq!(rig.draft_names(&bot.conversation), ["a.txt"]);
}

#[tokio::test]
async fn deleting_a_conversation_deletes_its_attachments() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let session = bot.conversation.clone();
    rig.attach(&session, "sent.txt", "text/plain", b"x");
    rig.chat(&server, &session, "One", "Ok.").await;
    rig.attach(&session, "draft.txt", "text/plain", b"y");
    let store = &rig.engine.inner.store;
    assert_eq!(store.attachment_count(&session).unwrap(), 2);

    rig.engine.delete_conversation(&session).unwrap();
    assert_eq!(store.attachment_count(&session).unwrap(), 0);
}

// Try again and edit

#[tokio::test]
async fn trying_again_sends_the_same_attachments() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    let shot = png(4, 4);
    rig.attach(&session, "shot.png", "image/png", &shot);
    rig.chat(&server, &session, "Look", "First.").await;

    server.enqueue(reply("Second.", 1, 1));
    rig.engine.redo(&session, None).await.unwrap();
    rig.wait_until_done(&session, "Bot: Second.").await;

    let chats = bodies(&server, "/chat/completions");
    assert_eq!(chats[1]["messages"], chats[0]["messages"]);
    assert_eq!(
        chats[1]["messages"][1]["content"],
        json!([text_part("Look"), image_part("image/png", &shot)])
    );
    assert_eq!(
        rig.attached(&session),
        [("Look".to_owned(), vec!["shot.png".to_owned()])]
    );
}

#[tokio::test]
async fn an_edit_sends_the_set_it_was_given_and_keeps_what_it_left_out() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    let shot = png(4, 4);
    let image = rig.attach(&session, "shot.png", "image/png", &shot);
    let old = rig.attach(&session, "old.log", "text/plain", b"old");
    rig.chat(&server, &session, "Look", "First.").await;

    let new = rig
        .engine
        .attach(&session, "new.log", "text/plain", b"new", AttachTo::Edit)
        .unwrap();
    // Attached while editing, so the draft doesn't take it.
    assert!(rig.draft_names(&session).is_empty());
    server.enqueue(reply("Second.", 1, 1));
    rig.engine
        .redo_with(
            &session,
            Some("Look again"),
            Some(&[new.id.clone(), image.id.clone()]),
        )
        .await
        .unwrap();
    rig.wait_until_done(&session, "Bot: Second.").await;

    let text = format!("Look again\n\n{}", file_block("new.log", "new"));
    assert_eq!(
        bodies(&server, "/chat/completions")[1]["messages"][1]["content"],
        json!([text_part(&text), image_part("image/png", &shot)])
    );
    assert_eq!(
        rig.attached(&session),
        [(
            "Look again".to_owned(),
            vec!["new.log".to_owned(), "shot.png".to_owned()]
        )]
    );
    // The message taken back keeps its attachment stored.
    assert!(rig.engine.attachment(&old.id).is_ok());
    // An edit can't take an attachment from somewhere else.
    let elsewhere = AttachmentId::new("a-nowhere");
    assert_eq!(
        invalid(
            rig.engine
                .redo_with(&session, Some("x"), Some(&[elsewhere]))
                .await
                .unwrap_err()
        ),
        "One of the attachments is no longer there. Attach it again."
    );
}

#[tokio::test]
async fn an_edit_can_drop_every_attachment_or_keep_only_attachments() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    let shot = png(4, 4);
    let image = rig.attach(&session, "shot.png", "image/png", &shot);
    rig.chat(&server, &session, "Look", "First.").await;

    server.enqueue(reply("Second.", 1, 1));
    rig.engine
        .redo_with(&session, Some(""), Some(std::slice::from_ref(&image.id)))
        .await
        .unwrap();
    rig.wait_until_done(&session, "Bot: Second.").await;
    server.enqueue(reply("Third.", 1, 1));
    rig.engine
        .redo_with(&session, Some("Words only"), Some(&[]))
        .await
        .unwrap();
    rig.wait_until_done(&session, "Bot: Third.").await;
    assert!(matches!(
        rig.engine.redo_with(&session, Some(""), Some(&[])).await,
        Err(EngineError::Invalid(message)) if message == "The message is empty."
    ));

    let chats = bodies(&server, "/chat/completions");
    assert_eq!(
        chats[1]["messages"][1]["content"],
        json!([image_part("image/png", &shot)])
    );
    assert_eq!(chats[2]["messages"][1], user("Words only"));
}

#[tokio::test]
async fn attachments_added_to_an_edit_that_was_never_sent_are_gone_after_a_restart() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot_with_instructions(&server).await.conversation;
    first.chat(&server, &session, "Hi", "Hello.").await;
    let loose = first
        .engine
        .attach(&session, "maybe.txt", "text/plain", b"x", AttachTo::Edit)
        .unwrap();
    drop(first);

    let second = rig_with(Store::open(&path).unwrap());
    assert!(second.engine.attachment(&loose.id).is_err());
}

// While the bot works: Hermes

#[tokio::test]
async fn a_hermes_message_with_a_file_goes_to_the_run_and_lands_with_it() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let rig = rig_with(Store::open(&path).unwrap());
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        tool_started(RUN, 0),
        pause(),
        tool_completed(RUN, 1),
        steered(RUN, 2),
        delta(RUN, 3, "Skipped them."),
        completed(RUN, 4, "Skipped them.", None),
    ]));
    server.enqueue(capabilities(true));
    server.enqueue(accepted(RUN));

    rig.engine.send(&session, "Tidy the build").await.unwrap();
    rig.wait_for_text(&session, "tools: 1").await;
    rig.attach(&session, "skip.txt", "text/plain", b"docs\ntests");
    rig.engine.send(&session, "Skip these").await.unwrap();
    rig.wait_for_waiting(&session, &[("Skip these", SENT)])
        .await;
    assert_eq!(
        rig.engine.open(&session).unwrap().waiting[0].attachments[0].name,
        "skip.txt"
    );
    rig.wait_for(&session, RunState::Done).await;

    assert_eq!(
        steer_bodies(&server, RUN),
        [json!({ "input": format!("Skip these\n\n{}", file_block("skip.txt", "docs\ntests")) })]
    );
    assert_eq!(
        rig.attached(&session),
        [
            ("Tidy the build".to_owned(), vec![]),
            ("Skip these".to_owned(), vec!["skip.txt".to_owned()])
        ]
    );
    assert!(rig.draft_names(&session).is_empty());
    rig.assert_patches_match(&session);
    let items = rig.engine.open(&session).unwrap().items;
    drop(rig);

    // Replaying the stored events gives the same conversation.
    let again = rig_with(Store::open(&path).unwrap());
    assert_eq!(again.engine.open(&session).unwrap().items, items);
}

#[tokio::test]
async fn a_hermes_message_with_an_image_is_held_and_starts_the_next_run() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    let shot = png(9, 9);
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Working."),
        pause(),
        completed(RUN, 1, "Working.", None),
    ]));
    whole_run(&server, NEXT, "Seen it.");

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Working.").await;
    rig.attach(&session, "shot.png", "image/png", &shot);
    rig.engine.send(&session, "Look at this").await.unwrap();
    rig.wait_for_waiting(&session, &[("Look at this", HELD)])
        .await;
    // The bot still takes plain messages during a run; this one only waits.
    assert!(rig.steers(&session));
    rig.wait_until_done(&session, "Bot: Seen it.").await;

    assert!(steer_bodies(&server, RUN).is_empty());
    let runs = bodies(&server, "/v1/runs");
    assert_eq!(
        runs[1]["input"],
        json!([{
            "role": "user",
            "content": [text_part("Look at this"), image_part("image/png", &shot)],
        }])
    );
    assert_eq!(
        rig.attached(&session)[1],
        ("Look at this".to_owned(), vec!["shot.png".to_owned()])
    );
    rig.assert_patches_match(&session);
}

#[tokio::test]
async fn after_a_held_image_later_hermes_messages_wait_too() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Working."),
        pause(),
        completed(RUN, 1, "Working.", None),
    ]));
    whole_run(&server, NEXT, "Both.");

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Working.").await;
    rig.attach(&session, "shot.png", "image/png", &png(2, 2));
    rig.engine.send(&session, "First").await.unwrap();
    rig.engine.send(&session, "Second").await.unwrap();
    rig.wait_for_waiting(&session, &[("First", HELD), ("Second", HELD)])
        .await;
    rig.wait_until_done(&session, "Bot: Both.").await;

    let input = &bodies(&server, "/v1/runs")[1]["input"];
    assert_eq!(input[0]["content"][0], text_part("First\n\nSecond"));
    assert_eq!(
        rig.attached(&session)[1..],
        [
            ("First".to_owned(), vec!["shot.png".to_owned()]),
            ("Second".to_owned(), vec![])
        ]
    );
    rig.assert_patches_match(&session);
}

#[tokio::test]
async fn held_images_on_one_turn_count_together() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(stalled_chat("Part"));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part").await;

    for name in ["1.png", "2.png", "3.png"] {
        rig.attach(&session, name, "image/png", &padded_png(1_500_000));
    }
    rig.engine.send(&session, "Three").await.unwrap();
    rig.attach(&session, "4.png", "image/png", &padded_png(1_500_000));
    rig.attach(&session, "5.png", "image/png", &padded_png(1_000));
    assert_eq!(
        invalid(rig.engine.send(&session, "Two more").await.unwrap_err()),
        "These images are too large to send together. Remove one and try again."
    );
    // Refused whole, so the draft keeps them.
    assert_eq!(rig.draft_names(&session), ["4.png", "5.png"]);
    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::Idle).await;
}

#[tokio::test]
async fn a_failed_hermes_run_returns_attachments_to_the_composer() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.hermes_bot_with_instructions(&server).await.conversation;
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Working."),
        pause(),
        event(
            RUN,
            1,
            json!({ "event": "run.failed", "error": "provider timed out" }),
        ),
    ]));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Working.").await;
    rig.attach(&session, "shot.png", "image/png", &png(2, 2));
    rig.engine.send(&session, "Look").await.unwrap();
    rig.wait_for_waiting(&session, &[("Look", HELD)]).await;
    rig.attach(&session, "later.txt", "text/plain", b"x");
    rig.wait_for(&session, RunState::Error).await;

    let view = rig.engine.open(&session).unwrap();
    assert_eq!(view.draft, "Look");
    assert!(view.waiting.is_empty());
    assert_eq!(rig.draft_names(&session), ["shot.png", "later.txt"]);
    assert_eq!(rig.returned(), ["Look"]);
    assert_eq!(
        rig.returned_attachments(),
        [vec!["shot.png".to_owned(), "later.txt".to_owned()]]
    );
    assert_eq!(bodies(&server, "/v1/runs").len(), 1);
}

#[tokio::test]
async fn a_restart_keeps_the_attachments_of_a_message_waiting_on_a_run_it_picks_up() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first
        .hermes_bot_with_instructions(&server)
        .await
        .conversation;
    let shot = png(7, 7);
    server.enqueue(created(RUN));
    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        Step::Wait(Duration::from_secs(30)),
    ]));
    first.engine.send(&session, "Check it").await.unwrap();
    first.wait_for_text(&session, "Bot: Looking.").await;
    first.attach(&session, "shot.png", "image/png", &shot);
    first.engine.send(&session, "This one").await.unwrap();
    first
        .wait_for_waiting(&session, &[("This one", HELD)])
        .await;

    server.enqueue(Reply::Sse(vec![
        delta(RUN, 0, "Looking."),
        completed(RUN, 1, "Looking.", None),
    ]));
    whole_run(&server, NEXT, "That one.");
    let second = rig_with(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();
    assert_eq!(
        second.engine.open(&session).unwrap().waiting[0].attachments[0].name,
        "shot.png"
    );
    second.wait_until_done(&session, "Bot: That one.").await;

    assert_eq!(
        bodies(&server, "/v1/runs")[1]["input"][0]["content"],
        json!([text_part("This one"), image_part("image/png", &shot)])
    );
}

// While the bot works: chat

#[tokio::test]
async fn a_held_chat_message_carries_its_attachments_into_the_next_turn() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    let shot = png(3, 2);
    server.enqueue(slow_chat("Part one", " and two."));
    server.enqueue(reply("Noted.", 1, 1));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part one").await;
    rig.attach(&session, "shot.png", "image/png", &shot);
    rig.engine.send(&session, "").await.unwrap();
    rig.attach(&session, "todo.txt", "text/plain", b"one");
    rig.engine.send(&session, "And this").await.unwrap();
    assert_eq!(
        rig.waiting(&session),
        [("".to_owned(), HELD), ("And this".to_owned(), HELD)]
    );
    rig.wait_until_done(&session, "Bot: Noted.").await;

    let content = format!("And this\n\n{}", file_block("todo.txt", "one"));
    assert_eq!(
        bodies(&server, "/chat/completions")[1]["messages"][3],
        json!({
            "role": "user",
            "content": [text_part(&content), image_part("image/png", &shot)],
        })
    );
    assert_eq!(
        rig.attached(&session)[1..],
        [
            ("".to_owned(), vec!["shot.png".to_owned()]),
            ("And this".to_owned(), vec!["todo.txt".to_owned()])
        ]
    );
    rig.assert_patches_match(&session);
}

#[tokio::test]
async fn a_stop_returns_a_held_messages_attachments_ahead_of_the_drafts() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(stalled_chat("Part"));

    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part").await;
    rig.attach(&session, "one.txt", "text/plain", b"1");
    rig.engine.send(&session, "").await.unwrap();
    rig.attach(&session, "two.txt", "text/plain", b"2");
    rig.engine.send(&session, "Two").await.unwrap();
    rig.attach(&session, "draft.txt", "text/plain", b"3");
    rig.engine.set_draft(&session, "half a thought").unwrap();

    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::Idle).await;

    let view = rig.engine.open(&session).unwrap();
    assert_eq!(view.draft, "Two\n\nhalf a thought");
    assert_eq!(
        rig.draft_names(&session),
        ["one.txt", "two.txt", "draft.txt"]
    );
    assert_eq!(rig.returned(), ["Two"]);
}

#[tokio::test]
async fn removing_a_held_message_deletes_its_attachments() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(stalled_chat("Part"));
    rig.engine.send(&session, "Go").await.unwrap();
    rig.wait_for_text(&session, "Bot: Part").await;
    let file = rig.attach(&session, "never.txt", "text/plain", b"x");
    rig.engine.send(&session, "Never mind").await.unwrap();
    let id = rig.engine.open(&session).unwrap().waiting[0].id.clone();

    rig.engine.remove_waiting(&session, &id).unwrap();
    assert!(rig.engine.attachment(&file.id).is_err());
    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::Idle).await;
    assert!(rig.draft_names(&session).is_empty());
}

#[tokio::test]
async fn a_restart_returns_a_waiting_messages_attachments_when_its_turn_is_lost() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let session = first.chat_bot_with_instructions(&server).await.conversation;
    server.enqueue(stalled_chat("Part"));
    first.engine.send(&session, "Go").await.unwrap();
    first.wait_for_text(&session, "Bot: Part").await;
    first.attach(&session, "later.txt", "text/plain", b"x");
    first.engine.send(&session, "Also this").await.unwrap();

    let second = rig_with(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();
    second.wait_for(&session, RunState::Error).await;

    let view = second.engine.open(&session).unwrap();
    assert_eq!(view.draft, "Also this");
    assert!(view.waiting.is_empty());
    assert_eq!(second.draft_names(&session), ["later.txt"]);
}

#[tokio::test]
async fn trying_again_takes_nothing_back_when_an_earlier_attachment_is_gone() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot_with_instructions(&server).await.conversation;
    let file = rig.attach(&session, "build.log", "text/plain", b"error: one");
    rig.chat(&server, &session, "First", "One.").await;
    rig.chat(&server, &session, "Second", "Two.").await;
    let store = &rig.engine.inner.store;
    store.delete_attachments(&[&file.id]).unwrap();
    let texts = rig.texts(&session);
    let stored = store.events_after(&session, 0, usize::MAX).unwrap();

    for text in [None, Some("Second, better")] {
        let failed = rig.engine.redo(&session, text).await;
        assert!(matches!(failed, Err(EngineError::NotFound(_))));
    }

    assert_eq!(rig.texts(&session), texts);
    assert_eq!(store.events_after(&session, 0, usize::MAX).unwrap(), stored);
    assert_eq!(rig.state(&session), RunState::Idle);
}
