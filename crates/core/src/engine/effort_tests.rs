//! A bot's thinking effort set alone on an OpenAI-compatible server and on Hermes: what the
//! next turn is sent, what is refused, and when the effort goes back to the default. The
//! tests for ChatGPT, Claude Code and agents sit with each backend's own.

use super::move_tests::requests;
use super::tests::{Rig, Stub, at, done, rig, stub, text};
use super::*;
use crate::backend::ReasoningEffort;

fn chat_bot(rig: &Rig, stub: Arc<Stub>) -> BotView {
    let backend = rig.stub_on(BackendKind::OpenAi, "chat", "Devbox", stub);
    rig.engine
        .new_bot(NewBot {
            backend,
            handle: String::new(),
            name: "Fern".into(),
            model: Some("qwen3".into()),
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap()
}

fn refusal(result: Result<BotView, EngineError>) -> String {
    match result {
        Err(EngineError::Invalid(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

async fn wait_for_requests(stub: &Stub, count: usize) {
    for _ in 0..400 {
        if requests(stub).len() >= count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the backend never got {count} turns");
}

#[tokio::test]
async fn a_chat_server_gets_the_effort_from_the_next_turn_and_a_running_turn_is_left_alone() {
    let rig = rig();
    let (chat, feeds) = stub(3);
    let bot = chat_bot(&rig, chat.clone());
    assert_eq!(bot.effort, "", "a new bot starts on the server's default");
    let session = bot.conversation.clone();
    rig.talk(&session, &feeds[0], "Hello", "Hi").await;

    rig.engine.send(&session, "Think it over").await.unwrap();
    wait_for_requests(&chat, 2).await;
    let view = rig.engine.set_effort(&bot.id, "high").await.unwrap();
    assert_eq!(view.effort, "high");
    assert_eq!(rig.state(&session), RunState::Thinking);
    feeds[1].send(at(0, text("Thought"))).unwrap();
    feeds[1].send(at(1, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;
    rig.talk(&session, &feeds[2], "Again", "Sure").await;

    let sent: Vec<Option<ReasoningEffort>> = requests(&chat)
        .iter()
        .map(|request| request.reasoning_effort)
        .collect();
    assert_eq!(sent, [None, None, Some(ReasoningEffort::High)]);
    assert_eq!(
        rig.texts(&session),
        [
            "You: Hello",
            "Bot: Hi",
            "You: Think it over",
            "Bot: Thought",
            "You: Again",
            "Bot: Sure"
        ],
        "a change of effort writes nothing in the conversation"
    );
}

#[tokio::test]
async fn only_a_level_the_bot_can_use_is_taken() {
    let rig = rig();
    let (chat, _feeds) = stub(0);
    let bot = chat_bot(&rig, chat);
    assert_eq!(
        refusal(rig.engine.set_effort(&bot.id, "max").await),
        "That thinking effort isn't one this model offers. Choose another."
    );
    assert_eq!(rig.bot_record(&bot.id).effort, "");
    let view = rig.engine.set_effort(&bot.id, " xhigh ").await.unwrap();
    assert_eq!(view.effort, "xhigh");
    let view = rig.engine.set_effort(&bot.id, "").await.unwrap();
    assert_eq!(view.effort, "", "the server's default sends nothing");

    let (hermes, _feeds) = stub(0);
    let session = rig.stub_bot_named(hermes, "hermes", "Reed");
    let reed = rig.bot_of(&session);
    assert_eq!(
        refusal(rig.engine.set_effort(&reed, "high").await),
        "Hermes chooses its own thinking effort."
    );
}

#[tokio::test]
async fn the_effort_stays_with_the_same_model_and_goes_back_to_the_default_with_another() {
    let rig = rig();
    let (chat, _feeds) = stub(0);
    let bot = chat_bot(&rig, chat.clone());
    rig.engine.set_effort(&bot.id, "low").await.unwrap();
    let to = |model: &str| MoveBot {
        backend: bot.backend.clone(),
        handle: None,
        model: Some(model.into()),
        options: None,
    };

    let view = rig.engine.move_bot(&bot.id, to("qwen3")).unwrap();
    assert_eq!(view.effort, "low");
    let view = rig.engine.move_bot(&bot.id, to("llama")).unwrap();
    assert_eq!(view.effort, "", "another model starts on the default");

    rig.engine.set_effort(&bot.id, "high").await.unwrap();
    let other = rig.stub_on(BackendKind::OpenAi, "other", "Laptop", chat);
    let view = rig
        .engine
        .move_bot(
            &bot.id,
            MoveBot {
                backend: other,
                handle: None,
                model: Some("llama".into()),
                options: None,
            },
        )
        .unwrap();
    assert_eq!(view.effort, "", "another backend starts on the default");
}
