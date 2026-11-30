//! A bot with many conversations: starting, listing, opening and deleting them, and what each
//! one sends to its backend.

use serde_json::{Value, json};

use super::tests::{Rig, ask, at, done, noted, notes, reply, rig, rig_with, stub, text};
use super::*;
use crate::testkit::{FakeServer, Reply, Step};

const KEY: &str = "sk-test-key";

impl Rig {
    /// Adds a chat backend at the fake server and a bot on it with instructions.
    pub(super) async fn chat_bot_with_instructions(&self, server: &FakeServer) -> BotView {
        self.bot_on(BackendKind::OpenAi, format!("{}/v1", server.url()))
            .await
    }

    /// Adds a Hermes backend at the fake server and a bot on it with instructions.
    pub(super) async fn hermes_bot_with_instructions(&self, server: &FakeServer) -> BotView {
        self.bot_on(BackendKind::Hermes, server.url()).await
    }

    async fn bot_on(&self, kind: BackendKind, base_url: String) -> BotView {
        let backend = self
            .engine
            .add_backend(NewBackend {
                kind,
                label: "Fake".into(),
                base_url,
                key: Some(Secret::new(KEY)),
                agent: String::new(),
            })
            .await
            .unwrap();
        let model = (kind == BackendKind::OpenAi).then(|| "test-model".to_owned());
        self.engine
            .new_bot(NewBot {
                handle: String::new(),
                backend: backend.id,
                name: "Fern".into(),
                model,
                density: Density::Desk,
                role: String::new(),
                instructions: "Be brief.".into(),
                look: String::new(),
                codex: None,
                agent: None,
                group: None,
            })
            .unwrap()
    }

    /// Sends a message to a chat conversation and waits for its reply.
    pub(super) async fn chat(
        &self,
        server: &FakeServer,
        session: &SessionId,
        message: &str,
        answer: &str,
    ) {
        server.enqueue(reply(answer, 1, 1));
        self.engine.send(session, message).await.unwrap();
        self.wait_for(session, RunState::Done).await;
    }

    fn view(&self, bot: &BotId) -> BotView {
        self.engine.bot_view_of(bot).unwrap()
    }
}

/// The bodies of every request sent to a path, oldest first.
pub(super) fn bodies(server: &FakeServer, path: &str) -> Vec<Value> {
    server
        .requests()
        .into_iter()
        .filter(|recorded| recorded.method == "POST" && recorded.path.ends_with(path))
        .map(|recorded| serde_json::from_str(&recorded.body).unwrap())
        .collect()
}

/// The system message a chat bot made by `chat_bot_with_instructions` is sent.
pub(super) fn system() -> Value {
    json!({
        "role": "system",
        "content": noted(BackendKind::OpenAi, "Your name is Fern.", "Be brief."),
    })
}

/// What a Hermes bot made by `hermes_bot_with_instructions` hands every run.
pub(super) fn hermes_instructions() -> String {
    noted(BackendKind::Hermes, "Your name is Fern.", "Be brief.")
}

/// A Hermes run that starts with the given id.
pub(super) fn created(run: &str) -> Reply {
    Reply::json(
        202,
        json!({ "run_id": run, "status": "started" }).to_string(),
    )
}

pub(super) fn event(run: &str, seq: u64, mut payload: Value) -> Step {
    payload["run_id"] = json!(run);
    payload["seq"] = json!(seq);
    Step::Send(format!("id: {seq}\ndata: {payload}\n\n"))
}

/// A whole Hermes run that answers with `output`.
pub(super) fn hermes_run(server: &FakeServer, run: &str, output: &str) {
    server.enqueue(created(run));
    server.enqueue(Reply::Sse(vec![
        event(run, 0, json!({ "event": "message.delta", "delta": output })),
        event(
            run,
            1,
            json!({
                "event": "run.completed",
                "output": output,
                "usage": { "input_tokens": 3, "output_tokens": 2 },
                "completed": true,
                "interrupted": false,
            }),
        ),
    ]));
}

pub(super) fn remote_id(rig: &Rig, session: &SessionId) -> Option<String> {
    rig.engine
        .inner
        .store
        .session(session)
        .unwrap()
        .unwrap()
        .remote_id
}

fn occupied(error: EngineError) -> String {
    match error {
        EngineError::Occupied(message) => message,
        other => panic!("expected a refusal naming the bot, got {other:?}"),
    }
}

pub(super) fn invalid(error: EngineError) -> String {
    match error {
        EngineError::Invalid(message) => message,
        other => panic!("expected an invalid request, got {other:?}"),
    }
}

#[tokio::test]
async fn a_new_bot_has_one_empty_conversation_and_a_new_one_starts_without_history() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    assert_eq!(bot.conversations, 1);
    assert_eq!(rig.engine.bots().unwrap(), std::slice::from_ref(&bot));
    let first = bot.conversation.clone();
    assert!(rig.engine.open(&first).unwrap().items.is_empty());

    rig.chat(&server, &first, "First", "One").await;
    let view = rig.engine.new_conversation(&bot.id).unwrap();
    let second = view.conversation.clone();
    assert_ne!(second, first);
    assert_eq!(view.conversations, 2);
    assert_eq!(view.title, "");
    assert_eq!(view.state, RunState::Idle);
    assert!(rig.engine.open(&second).unwrap().items.is_empty());
    assert_eq!(rig.engine.bots().unwrap()[0].conversation, second);

    rig.chat(&server, &second, "Second", "Two").await;
    let sent = bodies(&server, "/chat/completions");
    assert_eq!(
        sent[0]["messages"],
        json!([system(), { "role": "user", "content": "First" }])
    );
    assert_eq!(
        sent[1]["messages"],
        json!([system(), { "role": "user", "content": "Second" }]),
        "the new conversation carries only its own history"
    );
    assert_eq!(rig.texts(&first), ["You: First", "Bot: One", "usage"]);
}

#[tokio::test]
async fn conversations_are_listed_newest_activity_first_with_their_titles_and_the_current_one() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "Review the parser\nand more", "Done")
        .await;
    let second = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    rig.chat(&server, &second, "Write the notes", "Done").await;

    let listed = rig.engine.conversations(&bot.id).unwrap();
    let summary: Vec<(&SessionId, &str, RunState, bool)> = listed
        .iter()
        .map(|c| (&c.id, c.title.as_str(), c.state, c.current))
        .collect();
    assert_eq!(
        summary,
        [
            (&second, "Write the notes", RunState::Done, true),
            (&first, "Review the parser", RunState::Done, false),
        ]
    );
    assert!(listed[0].updated_at_ms > listed[1].updated_at_ms);
    assert!(listed[0].created_at_ms > listed[1].created_at_ms);
    assert!(matches!(
        rig.engine.conversations(&BotId::new("nope")),
        Err(EngineError::NotFound(_))
    ));
}

#[tokio::test]
async fn opening_an_earlier_conversation_shows_its_thread_and_continues_its_history() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;
    let second = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    rig.chat(&server, &second, "Second", "Two").await;

    let view = rig.engine.open_conversation(&bot.id, &first).unwrap();
    assert_eq!(view.conversation, first);
    assert_eq!(view.title, "First");
    assert_eq!(view.conversations, 2);
    assert_eq!(rig.texts(&first), ["You: First", "Bot: One", "usage"]);

    rig.chat(&server, &first, "Third", "Three").await;
    let sent = bodies(&server, "/chat/completions");
    assert_eq!(
        sent[2]["messages"],
        json!([
            system(),
            { "role": "user", "content": "First" },
            { "role": "assistant", "content": "One" },
            { "role": "user", "content": "Third" },
        ])
    );
    // Opening the current one again changes nothing.
    assert_eq!(
        rig.engine.open_conversation(&bot.id, &first).unwrap(),
        rig.view(&bot.id)
    );
}

#[tokio::test]
async fn each_hermes_conversation_keeps_its_own_session() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.hermes_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    hermes_run(&server, "run_a", "One");
    rig.engine.send(&first, "First").await.unwrap();
    rig.wait_for(&first, RunState::Done).await;
    assert_eq!(remote_id(&rig, &first).as_deref(), Some("run_a"));

    let second = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    hermes_run(&server, "run_b", "Two");
    rig.engine.send(&second, "Second").await.unwrap();
    rig.wait_for(&second, RunState::Done).await;
    assert_eq!(remote_id(&rig, &second).as_deref(), Some("run_b"));

    rig.engine.open_conversation(&bot.id, &first).unwrap();
    hermes_run(&server, "run_c", "Three");
    rig.engine.send(&first, "Third").await.unwrap();
    rig.wait_for(&first, RunState::Done).await;

    let instructions = hermes_instructions();
    assert_eq!(
        bodies(&server, "/v1/runs"),
        [
            json!({ "input": "First", "instructions": instructions }),
            json!({ "input": "Second", "instructions": instructions }),
            json!({ "input": "Third", "instructions": instructions, "session_id": "run_a" }),
        ]
    );
    assert_eq!(remote_id(&rig, &first).as_deref(), Some("run_a"));
}

#[tokio::test]
async fn switching_is_refused_while_the_current_conversation_works_or_waits() {
    let (stub, feeds) = stub(2);
    let rig = rig();
    let first = rig.stub_bot(stub);
    let bot = rig.bot_of(&first);
    rig.engine.send(&first, "Go").await.unwrap();
    feeds[0].send(at(0, text("Hi"))).unwrap();
    feeds[0].send(at(1, done())).unwrap();
    rig.wait_for(&first, RunState::Done).await;
    let second = rig.engine.new_conversation(&bot).unwrap().conversation;

    rig.engine.send(&second, "Again").await.unwrap();
    rig.wait_for(&second, RunState::Thinking).await;
    let working = "Reed is still working on this conversation.";
    assert_eq!(
        occupied(rig.engine.new_conversation(&bot).unwrap_err()),
        working
    );
    assert_eq!(
        occupied(rig.engine.open_conversation(&bot, &first).unwrap_err()),
        working
    );
    assert_eq!(
        occupied(rig.engine.delete_conversation(&second).unwrap_err()),
        "Reed is still working on this conversation. Stop it before deleting it."
    );

    feeds[1]
        .send(at(0, ask("req-1", RequestKind::Approval, "wants to push.")))
        .unwrap();
    rig.wait_for(&second, RunState::Waiting).await;
    let waiting = "Reed is waiting on you in this conversation.";
    assert_eq!(
        occupied(rig.engine.new_conversation(&bot).unwrap_err()),
        waiting
    );
    assert_eq!(
        occupied(rig.engine.open_conversation(&bot, &first).unwrap_err()),
        waiting
    );
    assert_eq!(
        occupied(rig.engine.delete_conversation(&second).unwrap_err()),
        "Reed is waiting on you in this conversation. Stop it before deleting it."
    );

    let view = rig.view(&bot);
    assert_eq!((view.conversation, view.conversations), (second.clone(), 2));
    assert_eq!(rig.engine.conversations(&bot).unwrap().len(), 2);
}

#[tokio::test]
async fn only_the_current_conversation_can_be_sent_to() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;
    rig.engine.new_conversation(&bot.id).unwrap();

    let refused = rig.engine.send(&first, "More").await.unwrap_err();
    assert_eq!(
        invalid(refused),
        "This isn't Fern's current conversation. Open it to continue it."
    );
    assert_eq!(rig.texts(&first), ["You: First", "Bot: One", "usage"]);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_conversation_of_another_bot_cannot_be_opened() {
    let (first_stub, _) = stub(0);
    let (second_stub, _) = stub(0);
    let rig = rig();
    let reed = rig.bot_of(&rig.stub_bot_named(first_stub, "stub-1", "Reed"));
    let fern_conversation = rig.stub_bot_named(second_stub, "stub-2", "Fern");

    let refused = rig
        .engine
        .open_conversation(&reed, &fern_conversation)
        .unwrap_err();
    assert_eq!(invalid(refused), "That conversation isn't one of Reed's.");
    assert!(matches!(
        rig.engine
            .open_conversation(&reed, &SessionId::new("missing")),
        Err(EngineError::NotFound(_))
    ));
    assert_eq!(rig.engine.bots().unwrap().len(), 2);
}

#[tokio::test]
async fn a_new_conversation_from_an_empty_one_does_nothing() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let updates = lock(&rig.sink.updates).len();

    let view = rig.engine.new_conversation(&bot.id).unwrap();

    assert_eq!(view, bot);
    assert_eq!(rig.engine.conversations(&bot.id).unwrap().len(), 1);
    assert_eq!(lock(&rig.sink.updates).len(), updates);
}

#[tokio::test]
async fn an_empty_conversation_left_behind_by_a_switch_is_deleted() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;
    let empty = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    // A draft of only spaces is nothing typed.
    rig.engine.set_draft(&empty, "  ").unwrap();

    let view = rig.engine.open_conversation(&bot.id, &first).unwrap();

    assert_eq!((view.conversation, view.conversations), (first, 1));
    assert_eq!(rig.engine.inner.store.session(&empty).unwrap(), None);
    assert_eq!(rig.engine.conversations(&bot.id).unwrap().len(), 1);
}

#[tokio::test]
async fn a_new_conversation_with_something_typed_is_kept_with_its_draft() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;
    let drafted = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    rig.engine.set_draft(&drafted, "half a thought").unwrap();

    let view = rig.engine.open_conversation(&bot.id, &first).unwrap();
    assert_eq!((view.conversation, view.conversations), (first, 2));

    let back = rig.engine.open_conversation(&bot.id, &drafted).unwrap();
    assert_eq!(back.conversation, drafted);
    assert_eq!(rig.engine.open(&drafted).unwrap().draft, "half a thought");
}

#[tokio::test]
async fn deleting_a_conversation_that_is_not_current_keeps_its_spend() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;
    let second = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    rig.chat(&server, &second, "Second", "Two").await;

    let view = rig.engine.delete_conversation(&first).unwrap();

    assert_eq!((view.conversation, view.conversations), (second, 1));
    assert_eq!(rig.engine.inner.store.session(&first).unwrap(), None);
    assert!(rig.engine.usage(&first).unwrap().is_empty());
    assert_eq!(rig.engine.spend_since(0).unwrap().unknown_turns, 2);
    assert_eq!(rig.engine.bot_spend(&bot.id).unwrap().unknown_turns, 2);
    assert!(matches!(
        rig.engine.bot_spend(&BotId::new("nope")),
        Err(EngineError::NotFound(_))
    ));
}

#[tokio::test]
async fn deleting_the_current_conversation_opens_the_most_recently_active_other_one() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;
    let second = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    rig.chat(&server, &second, "Second", "Two").await;
    let third = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    rig.chat(&server, &third, "Third", "Three").await;
    rig.engine.open_conversation(&bot.id, &first).unwrap();

    let view = rig.engine.delete_conversation(&first).unwrap();

    assert_eq!(view.conversation, third);
    assert_eq!(view.title, "Third");
    assert_eq!(view.conversations, 2);
    assert_eq!(rig.engine.bots().unwrap(), [view]);
}

#[tokio::test]
async fn deleting_the_only_conversation_leaves_a_new_empty_one() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;

    let view = rig.engine.delete_conversation(&first).unwrap();

    assert_ne!(view.conversation, first);
    assert_eq!((view.conversations, view.title.as_str()), (1, ""));
    assert!(
        rig.engine
            .open(&view.conversation)
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(rig.engine.bot_spend(&bot.id).unwrap().unknown_turns, 1);
    assert_eq!(rig.engine.spend_since(0).unwrap().unknown_turns, 1);
}

#[tokio::test]
async fn a_new_role_is_noted_in_the_current_conversation_only() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;
    let second = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    rig.chat(&server, &second, "Second", "Two").await;

    rig.engine
        .edit_bot(
            &bot.id,
            EditBot {
                backend: None,
                handle: String::new(),
                name: "Fern".into(),
                model: Some("test-model".into()),
                role: "Reviews code".into(),
                instructions: "Be brief.".into(),
                look: String::new(),
                codex: None,
                agent: None,
            },
        )
        .unwrap();

    assert_eq!(
        notes(&rig, &second),
        ["Quiet note: Role is now \"Reviews code\"."]
    );
    assert!(notes(&rig, &first).is_empty());
    assert_eq!(rig.engine.identity(&bot.id).unwrap().role, "Reviews code");
}

#[tokio::test]
async fn deleting_a_bot_removes_every_conversation() {
    let server = FakeServer::start().await;
    let rig = rig();
    let bot = rig.chat_bot_with_instructions(&server).await;
    let first = bot.conversation.clone();
    rig.chat(&server, &first, "First", "One").await;
    let second = rig.engine.new_conversation(&bot.id).unwrap().conversation;
    rig.chat(&server, &second, "Second", "Two").await;

    rig.engine.delete_bot(&bot.id).await.unwrap();

    assert!(rig.engine.bots().unwrap().is_empty());
    for session in [&first, &second] {
        assert_eq!(rig.engine.inner.store.session(session).unwrap(), None);
        assert!(!lock(&rig.engine.inner.live).contains_key(session));
    }
    assert!(matches!(
        rig.engine.conversations(&bot.id),
        Err(EngineError::NotFound(_))
    ));
    assert_eq!(rig.engine.spend_since(0).unwrap().unknown_turns, 0);
}

#[tokio::test]
async fn a_waiting_conversation_is_listed_with_its_bot_and_stays_current_after_a_restart() {
    let ask = |run: &str| {
        event(
            run,
            0,
            json!({
                "event": "approval.request",
                "prompt_id": "prm_1",
                "execution_generation": 1,
                "command": "rm -rf /tmp/build",
                "description": "delete in root path",
                "choices": ["once", "deny"],
            }),
        )
    };
    let hang = || Step::Wait(Duration::from_secs(30));
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let bot = first.hermes_bot_with_instructions(&server).await;
    let earlier = bot.conversation.clone();
    hermes_run(&server, "run_a", "One");
    first.engine.send(&earlier, "First").await.unwrap();
    first.wait_for(&earlier, RunState::Done).await;
    let waiting = first.engine.new_conversation(&bot.id).unwrap().conversation;
    server.enqueue(created("run_b"));
    server.enqueue(Reply::Sse(vec![ask("run_b"), hang()]));
    first.engine.send(&waiting, "Clean up").await.unwrap();
    first.wait_for(&waiting, RunState::Waiting).await;

    let pending = first.engine.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!((&pending[0].bot, &pending[0].session), (&bot.id, &waiting));
    assert_eq!(pending[0].bot_name, "Fern");

    server.enqueue(Reply::Sse(vec![ask("run_b"), hang()]));
    let second = rig_with(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();

    let view = second.view(&bot.id);
    assert_eq!(view.conversation, waiting);
    assert_eq!(view.conversations, 2);
    assert_eq!(view.state, RunState::Waiting);
    let pending = second.engine.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!((&pending[0].bot, &pending[0].session), (&bot.id, &waiting));
    assert_eq!(
        occupied(
            second
                .engine
                .open_conversation(&bot.id, &earlier)
                .unwrap_err()
        ),
        "Fern is waiting on you in this conversation."
    );
}
