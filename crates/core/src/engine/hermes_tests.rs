//! The Hermes sections: listing what a server holds from elsewhere, reading and continuing it,
//! plain conversations with its agents, and the Hermes bots added to its list.

use serde_json::{Value, json};

use super::conversation_tests::{bodies, created, event, hermes_run, invalid, remote_id};
use super::tests::{Rig, noted, rig, rig_with};
use super::*;
use crate::adapters::hermes::tests::sample_transcript;
use crate::testkit::{FakeServer, Reply, Step};
use crate::view::HermesConversationView;

const KEY: &str = "hk-test-key";

impl Rig {
    /// Adds a Hermes server at the fake server, labelled Home.
    async fn hermes_server(&self, server: &FakeServer) -> BackendId {
        self.engine
            .add_backend(NewBackend {
                kind: BackendKind::Hermes,
                label: "Home".into(),
                base_url: server.url(),
                key: Some(Secret::new(KEY)),
                agent: String::new(),
            })
            .await
            .unwrap()
            .id
    }

    /// Adds a Hermes bot to a server's list, answering both checks as the server would.
    async fn add_hermes_bot(&self, server: &FakeServer, backend: &BackendId, handle: &str) {
        server.enqueue(Reply::json(200, r#"{"status":"ok"}"#));
        server.enqueue(session_list(&[], false));
        self.engine
            .hermes_add_bot(backend, handle, None)
            .await
            .unwrap();
    }

    /// The row of a section conversation, as the sections show it now.
    fn section_row(&self, session: &SessionId) -> HermesConversationView {
        self.engine
            .hermes_sections()
            .unwrap()
            .into_iter()
            .flat_map(|section| section.agents)
            .flat_map(|agent| agent.conversations)
            .find(|conversation| &conversation.row.conversation == session)
            .unwrap()
    }

    async fn wait_section(&self, session: &SessionId, state: RunState) {
        for _ in 0..400 {
            if self.section_row(session).row.state == state {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!(
            "the section conversation never became {state:?}; it is {:?}",
            self.section_row(session).row.state
        );
    }

    fn section_moments(&self) -> Vec<Moment> {
        lock(&self.sink.updates)
            .iter()
            .filter_map(|update| match update {
                ViewUpdate::Moment { moment } => Some(moment.clone()),
                _ => None,
            })
            .collect()
    }
}

fn session_list(sessions: &[Value], has_more: bool) -> Reply {
    Reply::json(
        200,
        json!({ "object": "list", "data": sessions, "has_more": has_more }).to_string(),
    )
}

fn listed(id: &str, source: &str, title: Option<&str>, last_active: f64) -> Value {
    json!({
        "id": id,
        "source": source,
        "title": title,
        "preview": format!("The first message of {id}"),
        "message_count": 4,
        "started_at": last_active - 60.0,
        "last_active": last_active,
        "parent_session_id": null,
    })
}

/// A run that asks for an approval and then waits for the answer.
fn asking_run(server: &FakeServer, run: &str) {
    server.enqueue(created(run));
    server.enqueue(Reply::Sse(vec![
        event(
            run,
            0,
            json!({
                "event": "approval.request",
                "prompt_id": "prm_1",
                "execution_generation": 1,
                "command": "docker image prune -a",
                "description": "delete unused images",
                "choices": ["once", "deny"],
            }),
        ),
        Step::Wait(Duration::from_secs(30)),
    ]));
}

fn paths(server: &FakeServer) -> Vec<String> {
    server.requests().into_iter().map(|r| r.path).collect()
}

fn texts(items: &[ThreadItem]) -> Vec<String> {
    items
        .iter()
        .map(|item| match item {
            ThreadItem::Message {
                author,
                text,
                reasoning,
                ..
            } if reasoning.is_empty() => format!("{author:?}: {text}"),
            ThreadItem::Message {
                author,
                text,
                reasoning,
                ..
            } => format!("{author:?}: {text} (thought: {reasoning})"),
            ThreadItem::Tools { calls, .. } => calls
                .iter()
                .map(|call| format!("tool {} {:?}: {}", call.name, call.status, call.summary))
                .collect::<Vec<_>>()
                .join(", "),
            ThreadItem::Usage { .. } => "usage".to_owned(),
            ThreadItem::Note { text, .. } => format!("note: {text}"),
            ThreadItem::Passed { to, .. } => format!("passed to {}", to.name),
        })
        .collect()
}

#[tokio::test]
async fn the_list_reads_every_page_and_shows_what_came_from_elsewhere() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    // One of Mosspit's own section conversations, already on the server.
    let own = rig
        .engine
        .hermes_new(&backend, "")
        .unwrap()
        .row
        .conversation;
    hermes_run(&server, "api_own", "Hello");
    rig.engine.send(&own, "Hi").await.unwrap();
    rig.wait_section(&own, RunState::Done).await;
    server.enqueue(session_list(
        &[
            listed("api_own", "api_server", Some("Hi"), 50.0),
            listed("local-1", "cli", Some("Refactor the upload worker"), 40.0),
        ],
        true,
    ));
    server.enqueue(session_list(
        &[
            listed("api_bot", "api_server", Some("A bot's conversation"), 30.0),
            listed("tg-1", "telegram", None, 20.0),
        ],
        false,
    ));

    let listed = rig.engine.hermes_list(&backend, "").await.unwrap();

    let shown: Vec<(&str, &str, &str)> = listed
        .iter()
        .map(|c| (c.id.as_str(), c.source.as_str(), c.title.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            ("local-1", "cli", "Refactor the upload worker"),
            ("tg-1", "telegram", "The first message of tg-1"),
        ]
    );
    assert_eq!(listed[0].last_active_ms, 40_000);
    assert_eq!(listed[0].message_count, 4);
    let reads: Vec<String> = paths(&server)
        .into_iter()
        .filter(|path| path.starts_with("/api/sessions"))
        .collect();
    assert_eq!(
        reads,
        [
            "/api/sessions?limit=200&offset=0",
            "/api/sessions?limit=200&offset=2",
        ]
    );
    // Mosspit's own is shown from what it keeps itself.
    let row = rig.section_row(&own);
    assert_eq!(row.remote_id.as_deref(), Some("api_own"));
    assert_eq!(row.row.title, "Hi");
}

#[tokio::test]
async fn a_conversation_from_elsewhere_is_read_from_the_server_and_not_stored() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    server.enqueue(Reply::json(200, sample_transcript().to_string()));

    let items = rig
        .engine
        .hermes_read(&backend, "", "api_1795853999_d1a12bc0")
        .await
        .unwrap();

    assert_eq!(
        texts(&items),
        [
            "You: Remember the word walnut. Reply with just OK.",
            "Bot:  (thought: The user wants me to remember the word \"walnut\". Should I save it to memory?)",
            "tool memory Ok: Applied 1 operation(s).",
            "Bot: OK (thought: The user just wants me to say \"OK\".)",
            "You: Which word did I ask you to remember? Reply with just the word.",
            "You: Just the word, no full stop.",
            "Bot: walnut (thought: The memory says \"walnut.\")",
        ]
    );
    assert!(rig.engine.inner.store.sessions().unwrap().is_empty());
}

#[tokio::test]
async fn continuing_makes_a_copy_keeps_its_history_and_sends_to_the_copy() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let rig = rig_with(Store::open(&path).unwrap());
    let backend = rig.hermes_server(&server).await;
    server.enqueue(session_list(
        &[listed("local-1", "desktop", Some("Remember a word"), 40.0)],
        false,
    ));
    rig.engine.hermes_list(&backend, "").await.unwrap();
    server.enqueue(Reply::json(
        201,
        json!({ "id": "api_copy", "source": "api_server", "title": "fork", "parent_session_id": "local-1" })
            .to_string(),
    ));
    server.enqueue(Reply::json(200, sample_transcript().to_string()));

    let copy = rig
        .engine
        .hermes_continue(&backend, "", "local-1")
        .await
        .unwrap();

    let session = copy.row.conversation.clone();
    assert_eq!(copy.row.id.as_str(), session.as_str());
    assert_eq!(copy.row.name, "Home");
    assert_eq!(copy.row.title, "Remember a word");
    assert_eq!(copy.continued_from, "desktop");
    assert_eq!(copy.remote_id.as_deref(), Some("api_copy"));
    let fork = &server.requests()[1];
    assert_eq!(
        (fork.method.as_str(), fork.path.as_str(), fork.body.as_str()),
        ("POST", "/api/sessions/local-1/fork", "{}")
    );
    let view = rig.engine.open(&session).unwrap();
    let history = texts(&view.items);
    assert_eq!(
        history.first().unwrap(),
        "You: Remember the word walnut. Reply with just OK."
    );
    assert_eq!(history.last().unwrap(), "note: Continued in Mosspit.");
    // The copied turns belong to the server's record, so none of them can be taken back.
    assert!(!view.last_turn.try_again && !view.last_turn.edit);

    hermes_run(&server, "run_next", "walnut");
    rig.engine.send(&session, "Which word?").await.unwrap();
    rig.wait_section(&session, RunState::Done).await;
    let runs = bodies(&server, "/v1/runs");
    assert_eq!(runs[0]["session_id"], "api_copy");
    assert_eq!(runs[0]["input"], "Which word?");
    assert_eq!(remote_id(&rig, &session).as_deref(), Some("api_copy"));
    let last = rig.engine.open(&session).unwrap().last_turn;
    assert!(!last.edit, "a Hermes turn after the first can't be edited");

    drop(rig);
    let again = rig_with(Store::open(&path).unwrap());
    let items = texts(&again.engine.open(&session).unwrap().items);
    assert!(items.contains(&"note: Continued in Mosspit.".to_owned()));
    assert_eq!(items[items.len() - 2], "Bot: walnut");
}

#[tokio::test]
async fn a_new_conversation_sends_the_note_alone_and_an_empty_one_is_reused() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;

    let first = rig.engine.hermes_new(&backend, "").unwrap();
    let again = rig.engine.hermes_new(&backend, "").unwrap();
    assert_eq!(first.row.conversation, again.row.conversation);
    assert_eq!(first.row.title, "");
    assert_eq!(first.row.look, "Home");
    assert!(first.row.steers);

    let session = first.row.conversation;
    hermes_run(&server, "run_1", "Hello there");
    rig.engine.send(&session, "Hello").await.unwrap();
    rig.wait_section(&session, RunState::Done).await;

    let runs = bodies(&server, "/v1/runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0]["instructions"],
        noted(BackendKind::Hermes, "", ""),
        "no name, role or instructions"
    );
    assert_eq!(runs[0].get("session_id"), None);
    assert_eq!(remote_id(&rig, &session).as_deref(), Some("run_1"));
    assert_eq!(rig.section_row(&session).row.title, "Hello");
    // With something in it, the next New makes another.
    let next = rig.engine.hermes_new(&backend, "").unwrap();
    assert_ne!(next.row.conversation, session);

    // With the backend's note off it sends nothing ahead of the message.
    rig.note_off();
    hermes_run(&server, "run_2", "Hi again");
    rig.engine.send(&session, "Again").await.unwrap();
    rig.wait_section(&session, RunState::Done).await;
    let runs = bodies(&server, "/v1/runs");
    assert_eq!(runs[1].get("instructions"), None, "{}", runs[1]);
}

#[tokio::test]
async fn two_section_conversations_work_at_once() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    let waiting = rig
        .engine
        .hermes_new(&backend, "")
        .unwrap()
        .row
        .conversation;
    asking_run(&server, "run_a");
    rig.engine.send(&waiting, "Clean up docker").await.unwrap();
    rig.wait_section(&waiting, RunState::Waiting).await;

    let working = rig
        .engine
        .hermes_new(&backend, "")
        .unwrap()
        .row
        .conversation;
    assert_ne!(working, waiting);
    hermes_run(&server, "run_b", "Done the other thing");
    rig.engine
        .send(&working, "Do the other thing")
        .await
        .unwrap();
    rig.wait_section(&working, RunState::Done).await;

    assert_eq!(rig.section_row(&waiting).row.state, RunState::Waiting);
    assert_eq!(
        texts(&rig.engine.open(&working).unwrap().items),
        [
            "You: Do the other thing",
            "Bot: Done the other thing",
            "usage"
        ]
    );
}

#[tokio::test]
async fn state_requests_and_moments_reach_the_views_under_the_conversation_s_own_row() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    let session = rig
        .engine
        .hermes_new(&backend, "")
        .unwrap()
        .row
        .conversation;
    let row = BotId::new(session.as_str());
    asking_run(&server, "run_a");

    rig.engine.send(&session, "Clean up docker").await.unwrap();
    rig.wait_section(&session, RunState::Waiting).await;

    let view = rig.section_row(&session);
    assert_eq!(view.row.id, row);
    assert_eq!(
        view.row.detail.as_deref(),
        Some("wants to run a command Hermes flagged: delete unused images.")
    );
    let pending = rig.engine.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!((&pending[0].bot, &pending[0].session), (&row, &session));
    assert_eq!(pending[0].bot_name, "Home");
    assert_eq!(rig.sink.last_pending().unwrap().len(), 1);
    let moments = rig.section_moments();
    assert_eq!(moments[0], Moment::TurnStarted { bot: row.clone() });
    assert!(matches!(
        &moments[1],
        Moment::RequestOpened { bot, name, command, .. }
            if bot == &row && name == "Home" && command.as_deref() == Some("docker image prune -a")
    ));
    let pushed = lock(&rig.sink.updates).iter().any(|update| {
        matches!(update, ViewUpdate::Hermes { sections }
            if sections[0].agents[0].conversations.iter().any(|c| c.row.state == RunState::Waiting))
    });
    assert!(
        pushed,
        "the sections were never told the conversation waits"
    );
    // A section conversation never shows up among the person's bots.
    assert!(rig.engine.bots().unwrap().is_empty());
}

#[tokio::test]
async fn an_added_hermes_bot_is_checked_listed_and_addressed_by_its_handle() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;

    rig.add_hermes_bot(&server, &backend, " researcher ").await;
    server.enqueue(Reply::json(
        404,
        r#"{"error":"Unknown or unconfigured profile","code":"profile_unknown"}"#,
    ));
    let unknown = rig
        .engine
        .hermes_add_bot(&backend, "nosuch", None)
        .await
        .unwrap_err();
    assert_eq!(invalid(unknown), "Hermes on Home has no bot called nosuch.");
    let default = rig
        .engine
        .hermes_add_bot(&backend, "Default", None)
        .await
        .unwrap_err();
    assert_eq!(
        invalid(default),
        "Default is Hermes on Home itself, which the section already shows."
    );
    assert_eq!(
        paths(&server),
        [
            "/p/researcher/health",
            "/p/researcher/api/sessions?limit=1&offset=0",
            "/p/nosuch/health"
        ]
    );

    let sections = rig.engine.hermes_sections().unwrap();
    let agents: Vec<(&str, &str)> = sections[0]
        .agents
        .iter()
        .map(|agent| (agent.handle.as_str(), agent.name.as_str()))
        .collect();
    assert_eq!(agents, [("", "Home"), ("researcher", "researcher")]);

    server.enqueue(session_list(
        &[listed("cli-r", "cli", Some("Read the paper"), 9.0)],
        false,
    ));
    let listed = rig
        .engine
        .hermes_list(&backend, "researcher")
        .await
        .unwrap();
    assert_eq!(listed[0].id, "cli-r");

    let view = rig.engine.hermes_new(&backend, "researcher").unwrap();
    assert_eq!(
        (view.row.name.as_str(), view.row.handle.as_str()),
        ("researcher", "researcher")
    );
    let session = view.row.conversation;
    hermes_run(&server, "run_r", "Reading");
    rig.engine.send(&session, "Read it").await.unwrap();
    rig.wait_section(&session, RunState::Done).await;
    let tail: Vec<String> = paths(&server).into_iter().skip(3).collect();
    assert_eq!(
        tail,
        [
            "/p/researcher/api/sessions?limit=200&offset=0",
            "/p/researcher/v1/runs",
            "/p/researcher/v1/runs/run_r/events",
        ]
    );
    let sections = rig.engine.hermes_sections().unwrap();
    assert!(sections[0].agents[0].conversations.is_empty());
    assert_eq!(sections[0].agents[1].conversations.len(), 1);
}

#[tokio::test]
async fn a_trial_runs_on_the_hermes_bot_it_was_opened_on() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    let refused = rig
        .engine
        .trial_open(&backend, "researcher", None)
        .unwrap_err();
    assert_eq!(
        invalid(refused),
        "Home has no Hermes bot called researcher on its list. Add it in the Hermes section first."
    );

    rig.add_hermes_bot(&server, &backend, "researcher").await;
    let trial = rig
        .engine
        .trial_open(&backend, "researcher", None)
        .unwrap()
        .bot;
    assert_eq!(trial.handle, "researcher");
    hermes_run(&server, "run_t", "Reading");
    let draft = TrialDraft {
        name: "Fern".into(),
        role: String::new(),
        instructions: String::new(),
        model: None,
        codex: None,
        agent: None,
    };
    rig.engine
        .trial_send(&trial.conversation, draft, "Read it")
        .await
        .unwrap();
    rig.wait_for_text(&trial.conversation, "Bot: Reading").await;
    let sent: Vec<String> = paths(&server).into_iter().skip(2).collect();
    assert_eq!(
        sent,
        [
            "/p/researcher/v1/runs",
            "/p/researcher/v1/runs/run_t/events"
        ]
    );
}

#[tokio::test]
async fn one_of_the_person_s_bots_runs_on_a_hermes_bot() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    let refused = rig
        .engine
        .new_bot(NewBot {
            handle: "researcher".into(),
            backend: backend.clone(),
            name: "Fern".into(),
            model: None,
            density: Density::Desk,
            role: "Reads papers".into(),
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap_err();
    assert_eq!(
        invalid(refused),
        "Home has no Hermes bot called researcher on its list. Add it in the Hermes section first."
    );
    rig.add_hermes_bot(&server, &backend, "researcher").await;

    let bot = rig
        .engine
        .new_bot(NewBot {
            handle: "researcher".into(),
            backend: backend.clone(),
            name: "Fern".into(),
            model: None,
            density: Density::Desk,
            role: "Reads papers".into(),
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap();
    assert_eq!(bot.handle, "researcher");
    hermes_run(&server, "run_f", "On it");
    rig.engine
        .send(&bot.conversation, "Read this")
        .await
        .unwrap();
    rig.wait_for(&bot.conversation, RunState::Done).await;
    let runs: Vec<Value> = bodies(&server, "/p/researcher/v1/runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0]["instructions"],
        noted(
            BackendKind::Hermes,
            "Your name is Fern. Your role: Reads papers.",
            ""
        )
    );

    // Moving to the default carries on in the same conversation, noted there.
    let edit = |handle: &str| EditBot {
        backend: None,
        handle: handle.into(),
        name: "Fern".into(),
        model: None,
        role: "Reads papers".into(),
        instructions: String::new(),
        look: String::new(),
        codex: None,
        agent: None,
    };
    let moved = rig.engine.edit_bot(&bot.id, edit("")).unwrap();
    assert_eq!(moved.handle, "");
    assert_eq!(moved.conversation, bot.conversation);
    assert_eq!(moved.conversations, 1);
    let back = rig.engine.edit_bot(&bot.id, edit("researcher")).unwrap();
    assert_eq!(back.conversation, moved.conversation);
    let lines = rig.texts(&back.conversation);
    assert_eq!(
        &lines[lines.len() - 2..],
        [
            "Quiet note: Now on Home.",
            "Quiet note: Now on researcher on Home."
        ]
    );
    let record = rig
        .engine
        .inner
        .store
        .session(&back.conversation)
        .unwrap()
        .unwrap();
    assert_eq!(record.handle, "researcher");

    let in_use = rig
        .engine
        .hermes_remove_bot(&backend, "researcher")
        .await
        .unwrap_err();
    assert_eq!(
        invalid(in_use),
        "Fern runs on researcher. Change what it runs on first."
    );
}

#[tokio::test]
async fn a_section_conversation_is_removed_only_at_rest_and_its_spend_still_counts() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    let done = rig
        .engine
        .hermes_new(&backend, "")
        .unwrap()
        .row
        .conversation;
    hermes_run(&server, "run_1", "Hi");
    rig.engine.send(&done, "Hi").await.unwrap();
    rig.wait_section(&done, RunState::Done).await;
    let waiting = rig
        .engine
        .hermes_new(&backend, "")
        .unwrap()
        .row
        .conversation;
    asking_run(&server, "run_2");
    rig.engine.send(&waiting, "Clean up").await.unwrap();
    rig.wait_section(&waiting, RunState::Waiting).await;

    let refused = rig.engine.hermes_remove(&waiting).unwrap_err();
    assert!(
        matches!(&refused, EngineError::Occupied(message)
            if message == "Home is waiting on you in this conversation. Stop it before removing it."),
        "{refused:?}"
    );
    let spent = rig.engine.spend_since(0).unwrap();
    rig.engine.hermes_remove(&done).unwrap();

    assert_eq!(rig.engine.inner.store.session(&done).unwrap(), None);
    assert_eq!(rig.engine.spend_since(0).unwrap(), spent);
    assert!(rig.section_moments().contains(&Moment::BotDeleted {
        bot: BotId::new(done.as_str())
    }));
    let left: Vec<SessionId> = rig.engine.hermes_sections().unwrap()[0].agents[0]
        .conversations
        .iter()
        .map(|c| c.row.conversation.clone())
        .collect();
    assert_eq!(left, [waiting]);
}

#[tokio::test]
async fn removing_a_hermes_bot_or_the_server_takes_its_section_with_it() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    rig.add_hermes_bot(&server, &backend, "researcher").await;
    rig.add_hermes_bot(&server, &backend, "writer").await;
    let researched = rig
        .engine
        .hermes_new(&backend, "researcher")
        .unwrap()
        .row
        .conversation;
    let own = rig
        .engine
        .hermes_new(&backend, "")
        .unwrap()
        .row
        .conversation;
    asking_run(&server, "run_w");
    let written = rig
        .engine
        .hermes_new(&backend, "writer")
        .unwrap()
        .row
        .conversation;
    rig.engine.send(&written, "Draft it").await.unwrap();
    rig.wait_section(&written, RunState::Waiting).await;

    rig.engine
        .hermes_remove_bot(&backend, "researcher")
        .await
        .unwrap();
    assert_eq!(rig.engine.inner.store.session(&researched).unwrap(), None);
    let handles: Vec<String> = rig.engine.hermes_sections().unwrap()[0]
        .agents
        .iter()
        .map(|agent| agent.handle.clone())
        .collect();
    assert_eq!(handles, ["", "writer"]);
    assert!(
        rig.engine
            .hermes_remove_bot(&backend, "writer")
            .await
            .is_err()
    );

    // The server is gone with its section, stopping the turn that waited.
    server.enqueue(Reply::json(200, r#"{"status":"stopping"}"#));
    rig.engine.remove_backend(&backend).await.unwrap();

    for session in [&own, &written] {
        assert_eq!(rig.engine.inner.store.session(session).unwrap(), None);
    }
    assert!(rig.engine.hermes_sections().unwrap().is_empty());
    assert!(rig.engine.pending().is_empty());
    assert!(
        rig.engine
            .inner
            .store
            .hermes_bots(&backend)
            .unwrap()
            .is_empty()
    );
    assert!(paths(&server).contains(&"/p/writer/v1/runs/run_w/stop".to_owned()));
}

#[tokio::test]
async fn a_section_conversation_mid_turn_is_picked_up_after_a_restart() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let first = rig_with(Store::open(&path).unwrap());
    let backend = first.hermes_server(&server).await;
    let session = first
        .engine
        .hermes_new(&backend, "")
        .unwrap()
        .row
        .conversation;
    server.enqueue(created("run_long"));
    server.enqueue(Reply::Sse(vec![
        event(
            "run_long",
            0,
            json!({ "event": "message.delta", "delta": "Half" }),
        ),
        Step::Wait(Duration::from_secs(30)),
    ]));
    first.engine.send(&session, "Take your time").await.unwrap();
    for _ in 0..400 {
        if first.engine.open(&session).unwrap().items.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(first);

    server.enqueue(Reply::Sse(vec![
        event(
            "run_long",
            0,
            json!({ "event": "message.delta", "delta": "Half" }),
        ),
        event(
            "run_long",
            1,
            json!({ "event": "message.delta", "delta": " done." }),
        ),
        event(
            "run_long",
            2,
            json!({
                "event": "run.completed",
                "output": "Half done.",
                "usage": { "input_tokens": 3, "output_tokens": 2 },
                "completed": true,
                "interrupted": false,
            }),
        ),
    ]));
    let second = rig_with(Store::open(&path).unwrap());
    second.engine.recover().await.unwrap();
    second.wait_section(&session, RunState::Done).await;

    assert_eq!(
        texts(&second.engine.open(&session).unwrap().items),
        ["You: Take your time", "Bot: Half done.", "usage"]
    );
    assert!(paths(&server).ends_with(&["/v1/runs/run_long/events".to_owned()]));
}

#[tokio::test]
async fn a_server_that_can_t_be_reached_says_so_and_the_section_still_draws() {
    let port = FakeServer::closed_port().await;
    let rig = rig();
    let backend = rig
        .engine
        .add_backend(NewBackend {
            kind: BackendKind::Hermes,
            label: "Away".into(),
            base_url: format!("http://127.0.0.1:{port}"),
            key: None,
            agent: String::new(),
        })
        .await
        .unwrap()
        .id;

    let error = rig.engine.hermes_list(&backend, "").await.unwrap_err();
    assert!(
        matches!(&error, EngineError::Backend(BackendError::Unreachable(_))),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        format!(
            "Couldn't reach the backend at 127.0.0.1:{port}. Check that it is running and the address is right."
        )
    );
    let error = rig
        .engine
        .hermes_add_bot(&backend, "researcher", None)
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        EngineError::Backend(BackendError::Unreachable(_))
    ));
    assert!(
        rig.engine
            .inner
            .store
            .hermes_bots(&backend)
            .unwrap()
            .is_empty()
    );
    let sections = rig.engine.hermes_sections().unwrap();
    assert_eq!(sections[0].label, "Away");
    assert_eq!(sections[0].agents.len(), 1);
}

fn unauthorized() -> Reply {
    Reply::json(401, r#"{"error":"Unauthorized"}"#)
}

fn rejected(error: EngineError) -> String {
    match error {
        EngineError::Rejected(message) => message,
        other => panic!("expected a refused key, got {other:?}"),
    }
}

fn bearer(server: &FakeServer, path: &str) -> Vec<String> {
    server
        .requests()
        .into_iter()
        .filter(|r| r.path.starts_with(path))
        .map(|r| r.header("authorization").unwrap_or_default().to_owned())
        .collect()
}

#[tokio::test]
async fn a_hermes_bot_with_its_own_key_is_added_only_with_that_key() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    let ok = || Reply::json(200, r#"{"status":"ok"}"#);

    server.enqueue(ok());
    server.enqueue(unauthorized());
    let missing = rig
        .engine
        .hermes_add_bot(&backend, "researcher", None)
        .await
        .unwrap_err();
    assert_eq!(
        rejected(missing),
        "researcher has its own key on Home. Enter it to add this bot."
    );
    server.enqueue(ok());
    server.enqueue(unauthorized());
    let wrong = rig
        .engine
        .hermes_add_bot(&backend, "researcher", Some(Secret::new("rk-wrong")))
        .await
        .unwrap_err();
    assert_eq!(
        rejected(wrong),
        "Home didn't accept that key for researcher."
    );
    assert!(
        rig.engine
            .inner
            .store
            .hermes_bots(&backend)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        rig.keys
            .get(&format!("hermes/{backend}/researcher"))
            .unwrap(),
        None
    );

    server.enqueue(ok());
    server.enqueue(session_list(&[], false));
    rig.engine
        .hermes_add_bot(&backend, "researcher", Some(Secret::new("rk-right")))
        .await
        .unwrap();
    let name = format!("hermes/{backend}/researcher");
    assert_eq!(
        rig.engine
            .inner
            .store
            .hermes_bot_key(&backend, "researcher")
            .unwrap(),
        Some(name.clone())
    );
    assert_eq!(
        rig.keys.get(&name).unwrap().map(|k| k.expose().to_owned()),
        Some("rk-right".to_owned())
    );
    let checks = bearer(&server, "/p/researcher/api/sessions");
    assert_eq!(
        checks,
        [
            format!("Bearer {KEY}"),
            "Bearer rk-wrong".to_owned(),
            "Bearer rk-right".to_owned()
        ]
    );

    // Every call for the handle carries its key, one of the person's bots included, and
    // the default agent keeps the server's.
    server.enqueue(session_list(&[], false));
    rig.engine
        .hermes_list(&backend, "researcher")
        .await
        .unwrap();
    let bot = rig
        .engine
        .new_bot(NewBot {
            handle: "researcher".into(),
            backend: backend.clone(),
            name: "Fern".into(),
            model: None,
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap();
    hermes_run(&server, "run_f", "On it");
    rig.engine
        .send(&bot.conversation, "Read this")
        .await
        .unwrap();
    rig.wait_for(&bot.conversation, RunState::Done).await;
    server.enqueue(session_list(&[], false));
    rig.engine.hermes_list(&backend, "").await.unwrap();

    assert!(
        bearer(&server, "/p/researcher/")
            .iter()
            .skip(6)
            .all(|header| header == "Bearer rk-right")
    );
    assert_eq!(bearer(&server, "/p/researcher/v1/runs").len(), 2);
    assert_eq!(bearer(&server, "/api/sessions"), [format!("Bearer {KEY}")]);
}

#[tokio::test]
async fn a_key_can_be_changed_and_goes_with_its_bot_and_its_server() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    rig.add_hermes_bot(&server, &backend, "researcher").await;
    rig.add_hermes_bot(&server, &backend, "writer").await;
    let name = |handle: &str| format!("hermes/{backend}/{handle}");

    for handle in ["researcher", "writer"] {
        server.enqueue(Reply::json(200, r#"{"status":"ok"}"#));
        server.enqueue(session_list(&[], false));
        rig.engine
            .hermes_add_bot(&backend, handle, Some(Secret::new(format!("{handle}-key"))))
            .await
            .unwrap();
    }
    assert!(rig.keys.get(&name("researcher")).unwrap().is_some());
    let handles: Vec<String> = rig.engine.hermes_sections().unwrap()[0]
        .agents
        .iter()
        .map(|agent| agent.handle.clone())
        .collect();
    assert_eq!(
        handles,
        ["", "researcher", "writer"],
        "a change keeps its place"
    );

    // Going back to the server's key lets go of the bot's own.
    server.enqueue(Reply::json(200, r#"{"status":"ok"}"#));
    server.enqueue(session_list(&[], false));
    rig.engine
        .hermes_add_bot(&backend, "researcher", None)
        .await
        .unwrap();
    assert_eq!(rig.keys.get(&name("researcher")).unwrap(), None);
    assert_eq!(
        rig.engine
            .inner
            .store
            .hermes_bot_key(&backend, "researcher")
            .unwrap(),
        None
    );

    rig.engine
        .hermes_remove_bot(&backend, "researcher")
        .await
        .unwrap();
    assert!(rig.keys.get(&name("writer")).unwrap().is_some());
    rig.engine.remove_backend(&backend).await.unwrap();
    assert_eq!(rig.keys.get(&name("writer")).unwrap(), None);
    assert_eq!(rig.keys.get(&format!("backend/{backend}")).unwrap(), None);
}

#[tokio::test]
async fn a_refused_key_points_at_the_section_for_listings_and_turns() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&server).await;
    rig.add_hermes_bot(&server, &backend, "researcher").await;
    const SENTENCE: &str = "researcher's key was rejected. Change it under the Hermes section.";

    server.enqueue(unauthorized());
    let listing = rig
        .engine
        .hermes_list(&backend, "researcher")
        .await
        .unwrap_err();
    assert_eq!(rejected(listing), SENTENCE);

    let session = rig
        .engine
        .hermes_new(&backend, "researcher")
        .unwrap()
        .row
        .conversation;
    server.enqueue(unauthorized());
    rig.engine.send(&session, "Hello").await.unwrap();
    rig.wait_section(&session, RunState::Error).await;
    assert_eq!(
        texts(&rig.engine.open(&session).unwrap().items)
            .last()
            .unwrap(),
        &format!("note: {SENTENCE}")
    );

    // The server's own agent still points at the backend's settings.
    server.enqueue(unauthorized());
    let default = rig.engine.hermes_list(&backend, "").await.unwrap_err();
    assert!(
        matches!(default, EngineError::Backend(BackendError::Unauthorized)),
        "{default:?}"
    );
}

mod abilities {
    use std::time::Instant;

    use super::*;
    use crate::adapters::hermes::tests::{SKILLS, SKILLS_FAULT, TOOLSETS};
    use crate::view::{SkillView, ToolsetView};

    const UNREACHABLE_TOOLS: &str = "Couldn't reach Hermes to list its tools.";
    const UNREACHABLE_SKILLS: &str = "Couldn't reach Hermes to list its skills.";
    const OLD_TOOLS: &str = "This Hermes server is too old to list its tools.";
    const OLD_SKILLS: &str = "This Hermes server is too old to list its skills.";
    const FAULT_TOOLS: &str =
        "Hermes couldn't list its tools. That is a fault on the server, not in Mosspit.";
    const FAULT_SKILLS: &str =
        "Hermes couldn't list its skills. That is a fault on the server, not in Mosspit.";

    fn not_found() -> Reply {
        Reply::json(404, r#"{"error":"Not Found"}"#)
    }

    #[tokio::test]
    async fn both_lists_are_read_from_the_agents_own_address() {
        let server = FakeServer::start().await;
        let rig = rig();
        let backend = rig.hermes_server(&server).await;
        rig.add_hermes_bot(&server, &backend, "researcher").await;
        server.enqueue_for("/p/researcher/v1/toolsets", Reply::json(200, TOOLSETS));
        server.enqueue_for("/p/researcher/v1/skills", Reply::json(200, SKILLS));

        let view = rig.engine.abilities(&backend, "researcher").await.unwrap();

        assert!(view.hermes);
        assert_eq!((view.toolsets_error, view.skills_error), (None, None));
        assert_eq!(view.toolsets.len(), 26);
        assert_eq!(view.toolsets[0].label, "Web Search & Scraping");
        assert_eq!(view.toolsets[0].tools, ["web_extract", "web_search"]);
        let speech = view.toolsets.iter().find(|t| t.name == "stt").unwrap();
        assert!(speech.tools.is_empty());
        assert_eq!(view.skills.len(), 12);
        assert_eq!(view.skills[0].category, None);
        assert_eq!(
            view.skills[1].category.as_deref(),
            Some("autonomous-ai-agents")
        );
        let mut asked = paths(&server)[2..].to_vec();
        asked.sort();
        assert_eq!(
            asked,
            ["/p/researcher/v1/skills", "/p/researcher/v1/toolsets"]
        );
    }

    #[tokio::test]
    async fn the_servers_own_agent_is_read_at_the_root() {
        let server = FakeServer::start().await;
        let rig = rig();
        let backend = rig.hermes_server(&server).await;
        server.enqueue_for("/v1/toolsets", Reply::json(200, TOOLSETS));
        server.enqueue_for("/v1/skills", Reply::json(200, SKILLS));

        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert_eq!((view.toolsets.len(), view.skills.len()), (26, 12));
        let mut asked = paths(&server);
        asked.sort();
        assert_eq!(asked, ["/v1/skills", "/v1/toolsets"]);
    }

    #[tokio::test]
    async fn the_skill_fault_on_current_servers_leaves_the_tools_shown() {
        let server = FakeServer::start().await;
        let rig = rig();
        let backend = rig.hermes_server(&server).await;
        server.enqueue_for("/v1/toolsets", Reply::json(200, TOOLSETS));
        server.enqueue_for("/v1/skills", Reply::json(500, SKILLS_FAULT));

        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert_eq!(view.toolsets.len(), 26);
        assert_eq!(view.toolsets_error, None);
        assert!(view.skills.is_empty());
        assert_eq!(view.skills_error.as_deref(), Some(FAULT_SKILLS));
    }

    #[tokio::test]
    async fn a_tool_list_that_fails_leaves_the_skills_shown() {
        let server = FakeServer::start().await;
        let rig = rig();
        let backend = rig.hermes_server(&server).await;
        server.enqueue_for("/v1/toolsets", Reply::json(503, r#"{"error":"busy"}"#));
        server.enqueue_for("/v1/skills", Reply::json(200, SKILLS));

        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert_eq!(view.toolsets_error.as_deref(), Some(FAULT_TOOLS));
        assert_eq!(view.skills.len(), 12);
        assert_eq!(view.skills_error, None);
    }

    #[tokio::test]
    async fn an_older_server_without_the_routes_is_too_old() {
        let server = FakeServer::start().await;
        let rig = rig();
        let backend = rig.hermes_server(&server).await;
        server.enqueue_for("/v1/toolsets", not_found());
        server.enqueue_for("/v1/skills", not_found());

        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert_eq!(view.toolsets_error.as_deref(), Some(OLD_TOOLS));
        assert_eq!(view.skills_error.as_deref(), Some(OLD_SKILLS));
    }

    #[tokio::test]
    async fn a_refused_key_is_not_called_a_fault_on_the_server() {
        let server = FakeServer::start().await;
        let rig = rig();
        let backend = rig.hermes_server(&server).await;
        let refused = || Reply::json(401, r#"{"error":{"message":"Invalid API key"}}"#);
        server.enqueue_for("/v1/toolsets", refused());
        server.enqueue_for("/v1/skills", refused());

        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert_eq!(
            view.toolsets_error.as_deref(),
            Some("Hermes refused the key, so its tools couldn't be listed.")
        );
        assert_eq!(
            view.skills_error.as_deref(),
            Some("Hermes refused the key, so its skills couldn't be listed.")
        );
    }

    #[tokio::test]
    async fn a_server_that_cannot_be_reached_says_so_for_each_list() {
        let port = FakeServer::closed_port().await;
        let rig = rig();
        let backend = rig
            .engine
            .add_backend(NewBackend {
                kind: BackendKind::Hermes,
                label: "Away".into(),
                base_url: format!("http://127.0.0.1:{port}"),
                key: None,
                agent: String::new(),
            })
            .await
            .unwrap()
            .id;

        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert_eq!(view.toolsets_error.as_deref(), Some(UNREACHABLE_TOOLS));
        assert_eq!(view.skills_error.as_deref(), Some(UNREACHABLE_SKILLS));
    }

    #[tokio::test]
    async fn a_list_that_never_comes_says_so_and_the_other_is_still_read() {
        let server = FakeServer::start().await;
        let rig = rig();
        let backend = rig.hermes_server(&server).await;
        server.enqueue_for("/v1/toolsets", Reply::json(200, TOOLSETS));
        server.enqueue_for("/v1/skills", Reply::Hang);

        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert_eq!(view.toolsets.len(), 26);
        assert_eq!(
            view.skills_error.as_deref(),
            Some("Hermes didn't answer in time, so its skills couldn't be listed.")
        );
    }

    #[tokio::test]
    async fn the_two_reads_do_not_wait_on_each_other() {
        let server = FakeServer::start().await;
        let rig = rig();
        let backend = rig.hermes_server(&server).await;
        let slow = |reply: Reply| Reply::Later(Duration::from_millis(600), Box::new(reply));
        server.enqueue_for("/v1/toolsets", slow(Reply::json(200, TOOLSETS)));
        server.enqueue_for("/v1/skills", slow(Reply::json(200, SKILLS)));

        let started = Instant::now();
        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert_eq!((view.toolsets.len(), view.skills.len()), (26, 12));
        assert!(
            started.elapsed() < Duration::from_millis(1100),
            "took {:?}",
            started.elapsed()
        );
    }

    #[tokio::test]
    async fn a_null_category_and_an_empty_toolset_are_kept() {
        let server = FakeServer::start().await;
        let rig = rig();
        let backend = rig.hermes_server(&server).await;
        let toolsets = json!({ "object": "list", "data": [
            { "name": "spare", "label": "🧩", "enabled": false, "configured": false, "tools": [] },
        ]});
        let skills = json!({ "object": "list", "data": [
            { "name": "loose", "description": "No home.", "category": null },
        ]});
        server.enqueue_for("/v1/toolsets", Reply::json(200, toolsets.to_string()));
        server.enqueue_for("/v1/skills", Reply::json(200, skills.to_string()));

        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert_eq!(
            view.toolsets,
            [ToolsetView {
                name: "spare".into(),
                label: "spare".into(),
                enabled: false,
                configured: false,
                tools: Vec::new(),
            }]
        );
        assert_eq!(
            view.skills,
            [SkillView {
                name: "loose".into(),
                description: "No home.".into(),
                category: None,
            }]
        );
    }

    #[tokio::test]
    async fn a_chat_backend_has_none_and_nothing_is_asked() {
        let server = FakeServer::start().await;
        let rig = rig();
        rig.chat_bot(&server).await;
        let backend = rig.engine.backends().unwrap()[0].id.clone();

        let view = rig.engine.abilities(&backend, "").await.unwrap();

        assert!(!view.hermes);
        assert!(view.toolsets.is_empty() && view.skills.is_empty());
        assert_eq!((view.toolsets_error, view.skills_error), (None, None));
        assert!(server.requests().is_empty());
    }
}

#[tokio::test]
async fn a_bot_on_a_hermes_bot_follows_its_server_to_a_new_address() {
    let old = FakeServer::start().await;
    let new = FakeServer::start().await;
    let rig = rig();
    let backend = rig.hermes_server(&old).await;
    rig.add_hermes_bot(&old, &backend, "researcher").await;
    let bot = rig
        .engine
        .new_bot(NewBot {
            handle: "researcher".into(),
            backend: backend.clone(),
            name: "Fern".into(),
            model: None,
            density: Density::Desk,
            role: String::new(),
            instructions: String::new(),
            look: String::new(),
            codex: None,
            agent: None,
            group: None,
        })
        .unwrap();
    hermes_run(&old, "run_a", "Before");
    rig.engine.send(&bot.conversation, "One").await.unwrap();
    rig.wait_for(&bot.conversation, RunState::Done).await;

    rig.engine
        .update_backend(
            &backend,
            BackendChange {
                label: "Home".into(),
                base_url: new.url(),
                key: None,
                forget_key: false,
            },
        )
        .await
        .unwrap();
    hermes_run(&new, "run_b", "After");
    rig.engine.send(&bot.conversation, "Two").await.unwrap();
    rig.wait_for_text(&bot.conversation, "Bot: After").await;

    assert_eq!(bodies(&old, "/p/researcher/v1/runs").len(), 1);
    assert_eq!(bodies(&new, "/p/researcher/v1/runs").len(), 1);
    let sent = bearer(&new, "/p/researcher/v1/runs");
    assert!(!sent.is_empty() && sent.iter().all(|key| *key == format!("Bearer {KEY}")));
}
