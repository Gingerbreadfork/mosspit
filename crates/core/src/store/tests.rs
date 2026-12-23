use std::sync::Arc;
use std::thread;

use super::*;
use crate::backend::{
    ApprovalSupport, ReplaySupport, SessionSupport, StopSupport, ToolSupport, UsageSupport,
};
use crate::cost::{Billing, Micros};
use crate::event::{EndReason, RequestOutcome, Sender};
use crate::ids::ToolCallId;

fn backend(id: &str, label: &str) -> BackendRecord {
    BackendRecord {
        id: BackendId::new(id),
        kind: BackendKind::OpenAi,
        label: label.to_owned(),
        base_url: "http://localhost:8080/v1".to_owned(),
        key_ref: Some(format!("mosspit/{id}")),
        capabilities: Some(Capabilities {
            tools: ToolSupport::OnServer,
            approvals: ApprovalSupport::WhileAttached,
            stop: StopSupport::Endpoint,
            replay: ReplaySupport::BySequence,
            sessions: SessionSupport::Server,
            usage: UsageSupport::Tokens,
        }),
        note_on: true,
        note: None,
        agent: String::new(),
        command: None,
    }
}

fn session(id: &str, backend: &str, at_ms: i64) -> SessionRecord {
    SessionRecord {
        id: SessionId::new(id),
        backend: BackendId::new(backend),
        bot: None,
        remote_id: None,
        name: "Fern".to_owned(),
        title: "Tidy the build".to_owned(),
        model: Some("gpt-test".to_owned()),
        state: RunState::Idle,
        density: Density::Desk,
        created_at_ms: at_ms,
        updated_at_ms: at_ms,
        role: String::new(),
        instructions: String::new(),
        look: "Fern".to_owned(),
        trial: false,
        handle: String::new(),
        section: false,
        origin: String::new(),
        schedule: String::new(),
    }
}

fn request(session: &str, id: &str, asked_at_ms: i64) -> RequestRecord {
    RequestRecord {
        session: SessionId::new(session),
        turn: Some(TurnId::new("t1")),
        id: RequestId::new(id),
        kind: RequestKind::Approval,
        summary: "Run the tests".to_owned(),
        command: Some("cargo test".to_owned()),
        asked_at_ms,
        answer: None,
        answered_at_ms: None,
        outcome: None,
        closed_at_ms: None,
    }
}

fn usage(session: &str, turn: &str, at_ms: i64, input: u64) -> UsageRecord {
    UsageRecord {
        session: SessionId::new(session),
        turn: TurnId::new(turn),
        model: Some("gpt-test".to_owned()),
        usage: Usage {
            input_tokens: Some(input),
            output_tokens: Some(20),
            reasoning_tokens: None,
            cached_input_tokens: Some(0),
        },
        cost: Cost::Known {
            micros: Micros(1_500),
            billing: Billing::Metered,
        },
        at_ms,
    }
}

fn price(input: u64) -> Price {
    Price {
        input: Micros(input),
        output: Micros(8_000_000),
        cached_input: None,
        billing: Billing::Metered,
        source: "user".to_owned(),
    }
}

fn text(delta: &str) -> BackendEvent {
    BackendEvent::Text {
        delta: delta.to_owned(),
    }
}

/// A store with backend `b1` and sessions `s1` and `s2`.
fn store_with_sessions() -> Store {
    let store = Store::open_in_memory().unwrap();
    store.save_backend(&backend("b1", "Local")).unwrap();
    store.save_session(&session("s1", "b1", 100)).unwrap();
    store.save_session(&session("s2", "b1", 200)).unwrap();
    store
}

fn sid(id: &str) -> SessionId {
    SessionId::new(id)
}

fn seqs(events: &[StoredEvent]) -> Vec<u64> {
    events.iter().map(|e| e.seq).collect()
}

#[test]
fn saves_and_lists_backends_by_label() {
    let store = Store::open_in_memory().unwrap();
    store.save_backend(&backend("b1", "Zeta")).unwrap();
    let mut plain = backend("b2", "Alpha");
    plain.kind = BackendKind::Hermes;
    plain.key_ref = None;
    plain.capabilities = None;
    store.save_backend(&plain).unwrap();

    assert_eq!(
        store.backends().unwrap(),
        vec![plain, backend("b1", "Zeta")]
    );
}

#[test]
fn saving_a_backend_twice_updates_it() {
    let store = Store::open_in_memory().unwrap();
    store.save_backend(&backend("b1", "Old")).unwrap();
    let mut changed = backend("b1", "New");
    changed.base_url = "https://example.test".to_owned();
    changed.capabilities = None;
    store.save_backend(&changed).unwrap();

    assert_eq!(store.backends().unwrap(), vec![changed]);
}

#[test]
fn delete_backend_is_refused_while_sessions_use_it() {
    let store = store_with_sessions();
    let id = BackendId::new("b1");

    assert!(matches!(
        store.delete_backend(&id),
        Err(StoreError::InUse(_))
    ));
    assert_eq!(store.backends().unwrap().len(), 1);

    store.delete_session(&sid("s1")).unwrap();
    store.delete_session(&sid("s2")).unwrap();
    store.delete_backend(&id).unwrap();
    assert!(store.backends().unwrap().is_empty());
}

#[test]
fn saves_and_reads_a_session() {
    let store = store_with_sessions();
    let mut full = session("s3", "b1", 300);
    full.remote_id = Some("remote-1".to_owned());
    full.density = Density::Home;
    full.state = RunState::StopUnconfirmed;
    full.role = "Reviews pull requests".to_owned();
    full.instructions = "Be brief.\nNo emoji.".to_owned();
    full.look = "moss-7".to_owned();
    full.trial = true;
    store.save_session(&full).unwrap();

    assert_eq!(store.session(&sid("s3")).unwrap(), Some(full));
    assert_eq!(store.session(&sid("missing")).unwrap(), None);
}

#[test]
fn save_session_keeps_created_at_on_update() {
    let store = store_with_sessions();
    let mut changed = session("s1", "b1", 999);
    changed.title = "New task".to_owned();
    store.save_session(&changed).unwrap();

    let stored = store.session(&sid("s1")).unwrap().unwrap();
    assert_eq!(stored.created_at_ms, 100);
    assert_eq!(stored.updated_at_ms, 999);
    assert_eq!(stored.title, "New task");
}

#[test]
fn save_session_for_unknown_backend_fails() {
    let store = Store::open_in_memory().unwrap();
    let result = store.save_session(&session("s1", "nope", 1));
    assert!(matches!(result, Err(StoreError::NotFound(_))));
    assert!(store.sessions().unwrap().is_empty());
}

#[test]
fn sessions_are_listed_newest_updated_first() {
    let store = store_with_sessions();
    let ids: Vec<_> = store
        .sessions()
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, vec![sid("s2"), sid("s1")]);

    store
        .set_session_state(&sid("s1"), RunState::Thinking, 500)
        .unwrap();
    let ids: Vec<_> = store
        .sessions()
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids, vec![sid("s1"), sid("s2")]);
}

#[test]
fn set_session_state_updates_state_and_time() {
    let store = store_with_sessions();
    store
        .set_session_state(&sid("s1"), RunState::Waiting, 400)
        .unwrap();
    let stored = store.session(&sid("s1")).unwrap().unwrap();
    assert_eq!(stored.state, RunState::Waiting);
    assert_eq!(stored.updated_at_ms, 400);
    assert_eq!(stored.created_at_ms, 100);

    assert!(matches!(
        store.set_session_state(&sid("missing"), RunState::Done, 1),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn delete_session_removes_only_its_own_data() {
    let store = store_with_sessions();
    for id in ["s1", "s2"] {
        store.append_event(&sid(id), None, &text("hi"), 1).unwrap();
        store.record_request(&request(id, "r1", 1)).unwrap();
        store.record_usage(&usage(id, "t1", 1, 10)).unwrap();
        store.set_draft(&sid(id), "unsent").unwrap();
    }

    store.delete_session(&sid("s1")).unwrap();

    assert_eq!(store.session(&sid("s1")).unwrap(), None);
    assert!(store.events_after(&sid("s1"), 0, 10).unwrap().is_empty());
    assert!(store.requests(&sid("s1")).unwrap().is_empty());
    assert!(store.usage_for(&sid("s1")).unwrap().is_empty());
    assert_eq!(store.draft(&sid("s1")).unwrap(), None);

    assert!(store.session(&sid("s2")).unwrap().is_some());
    assert_eq!(store.events_after(&sid("s2"), 0, 10).unwrap().len(), 1);
    assert_eq!(store.requests(&sid("s2")).unwrap().len(), 1);
    assert_eq!(store.usage_for(&sid("s2")).unwrap().len(), 1);
    assert_eq!(store.draft(&sid("s2")).unwrap().as_deref(), Some("unsent"));
}

#[test]
fn sequence_numbers_are_per_session() {
    let store = store_with_sessions();
    assert_eq!(
        store.append_event(&sid("s1"), None, &text("a"), 1).unwrap(),
        1
    );
    assert_eq!(
        store.append_event(&sid("s1"), None, &text("b"), 2).unwrap(),
        2
    );
    assert_eq!(
        store.append_event(&sid("s2"), None, &text("c"), 3).unwrap(),
        1
    );
    assert_eq!(
        store.append_event(&sid("s1"), None, &text("d"), 4).unwrap(),
        3
    );
    assert_eq!(
        store.append_event(&sid("s2"), None, &text("e"), 5).unwrap(),
        2
    );
}

#[test]
fn append_event_to_unknown_session_fails() {
    let store = store_with_sessions();
    let result = store.append_event(&sid("missing"), None, &text("a"), 1);
    assert!(matches!(result, Err(StoreError::NotFound(_))));
}

#[test]
fn repeated_remote_seq_is_not_stored_twice() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    assert_eq!(store.append_event(&s1, Some(7), &text("a"), 1).unwrap(), 1);
    assert_eq!(store.append_event(&s1, None, &text("b"), 2).unwrap(), 2);
    assert_eq!(store.append_event(&s1, None, &text("c"), 3).unwrap(), 3);
    assert_eq!(
        store.append_event(&s1, Some(7), &text("again"), 4).unwrap(),
        1
    );
    assert_eq!(store.append_event(&s1, Some(8), &text("d"), 5).unwrap(), 4);

    let events = store.events_after(&s1, 0, 100).unwrap();
    assert_eq!(seqs(&events), vec![1, 2, 3, 4]);
    assert_eq!(events[0].event, text("a"));

    // The same remote number in another session is a different event.
    assert_eq!(
        store
            .append_event(&sid("s2"), Some(7), &text("x"), 6)
            .unwrap(),
        1
    );
}

#[test]
fn events_after_pages_with_limit() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    for i in 0..5 {
        store
            .append_event(&s1, Some(100 + i), &text("x"), 10 + i as i64)
            .unwrap();
    }

    assert_eq!(seqs(&store.events_after(&s1, 0, 2).unwrap()), vec![1, 2]);
    assert_eq!(seqs(&store.events_after(&s1, 2, 2).unwrap()), vec![3, 4]);
    assert_eq!(seqs(&store.events_after(&s1, 4, 2).unwrap()), vec![5]);
    assert!(store.events_after(&s1, 5, 2).unwrap().is_empty());
    assert!(store.events_after(&s1, 0, 0).unwrap().is_empty());

    let third = &store.events_after(&s1, 2, 1).unwrap()[0];
    assert_eq!(third.remote_seq, Some(102));
    assert_eq!(third.at_ms, 12);
}

#[test]
fn the_largest_limit_means_no_limit() {
    let store = store_with_sessions();
    for _ in 0..3 {
        store
            .append_event(&sid("s1"), None, &BackendEvent::TurnStarted, 1)
            .unwrap();
    }
    let all = store.events_after(&sid("s1"), 0, usize::MAX).unwrap();
    assert_eq!(seqs(&all), [1, 2, 3]);
}

#[test]
fn last_remote_seq_is_the_highest_stored() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    assert_eq!(store.last_remote_seq(&s1).unwrap(), None);
    store.append_event(&s1, None, &text("a"), 1).unwrap();
    assert_eq!(store.last_remote_seq(&s1).unwrap(), None);
    store.append_event(&s1, Some(5), &text("b"), 2).unwrap();
    store.append_event(&s1, Some(9), &text("c"), 3).unwrap();
    store.append_event(&s1, None, &text("d"), 4).unwrap();
    assert_eq!(store.last_remote_seq(&s1).unwrap(), Some(9));
    assert_eq!(store.last_remote_seq(&sid("s2")).unwrap(), None);
}

#[test]
fn clear_events_keeps_requests_and_usage_and_restarts_numbering() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    store.append_event(&s1, Some(1), &text("a"), 1).unwrap();
    store.append_event(&s1, Some(2), &text("b"), 2).unwrap();
    store
        .append_event(&sid("s2"), None, &text("other"), 3)
        .unwrap();
    store.record_request(&request("s1", "r1", 1)).unwrap();
    store.record_usage(&usage("s1", "t1", 1, 10)).unwrap();

    store.clear_events(&s1).unwrap();

    assert!(store.events_after(&s1, 0, 10).unwrap().is_empty());
    assert_eq!(store.last_remote_seq(&s1).unwrap(), None);
    assert_eq!(store.requests(&s1).unwrap().len(), 1);
    assert_eq!(store.usage_for(&s1).unwrap().len(), 1);
    assert_eq!(store.events_after(&sid("s2"), 0, 10).unwrap().len(), 1);
    assert_eq!(store.append_event(&s1, None, &text("c"), 4).unwrap(), 1);
}

#[test]
fn every_event_variant_round_trips() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    let events = vec![
        BackendEvent::TurnStarted,
        text("hello"),
        BackendEvent::Reasoning {
            delta: "thinking".to_owned(),
        },
        BackendEvent::ToolStarted {
            id: ToolCallId::new("c1"),
            name: "shell".to_owned(),
            input: "ls -la".to_owned(),
        },
        BackendEvent::ToolProgress {
            id: ToolCallId::new("c1"),
            output: "file.txt\n".to_owned(),
        },
        BackendEvent::ToolFinished {
            id: ToolCallId::new("c1"),
            ok: true,
            summary: "1 file".to_owned(),
        },
        BackendEvent::RequestOpened {
            id: RequestId::new("r1"),
            kind: RequestKind::Question,
            summary: "Which branch?".to_owned(),
            command: None,
            choices: vec!["main".to_owned(), "dev".to_owned()],
            flagged: false,
        },
        BackendEvent::RequestOpened {
            id: RequestId::new("r2"),
            kind: RequestKind::Approval,
            summary: "wants to run a command Hermes flagged: delete in root path.".to_owned(),
            command: Some("rm -rf /tmp/build".to_owned()),
            choices: vec!["once".to_owned(), "deny".to_owned()],
            flagged: true,
        },
        BackendEvent::RequestClosed {
            id: RequestId::new("r1"),
            outcome: RequestOutcome::Answered,
        },
        BackendEvent::Usage(Usage {
            input_tokens: Some(u64::MAX),
            output_tokens: None,
            reasoning_tokens: Some(3),
            cached_input_tokens: None,
        }),
        BackendEvent::TurnEnded {
            reason: EndReason::Truncated,
        },
        BackendEvent::Error {
            message: "boom".to_owned(),
            code: Some(503),
        },
        BackendEvent::Gap,
        BackendEvent::IdentityChanged {
            role: Some(String::new()),
            instructions: true,
        },
        BackendEvent::IdentityChanged {
            role: None,
            instructions: false,
        },
        BackendEvent::TakenBack { from: 7 },
        BackendEvent::Interjected {
            texts: vec!["Also this".to_owned(), "And that".to_owned()],
            cut: Some(12),
            attachments: Vec::new(),
        },
        BackendEvent::Interjected {
            texts: vec!["Only this".to_owned()],
            cut: None,
            attachments: Vec::new(),
        },
    ];
    for (at, event) in events.iter().enumerate() {
        store.append_event(&s1, None, event, at as i64).unwrap();
    }

    let stored: Vec<_> = store
        .events_after(&s1, 0, 100)
        .unwrap()
        .into_iter()
        .map(|e| e.event)
        .collect();
    assert_eq!(stored, events);
}

#[test]
fn a_request_stored_before_flags_existed_reads_as_not_flagged() {
    let store = store_with_sessions();
    store
        .conn()
        .execute(
            "INSERT INTO events (session, seq, remote_seq, at_ms, event) VALUES ('s1', 1, NULL, 5, ?1)",
            [r#"{"type":"request_opened","id":"r1","kind":"approval","summary":"wants to run a command.","command":"ls","choices":["once","deny"]}"#],
        )
        .unwrap();

    let stored = store.events_after(&sid("s1"), 0, 10).unwrap();

    assert_eq!(
        stored[0].event,
        BackendEvent::RequestOpened {
            id: RequestId::new("r1"),
            kind: RequestKind::Approval,
            summary: "wants to run a command.".to_owned(),
            command: Some("ls".to_owned()),
            choices: vec!["once".to_owned(), "deny".to_owned()],
            flagged: false,
        }
    );
}

#[test]
fn remote_seq_beyond_i64_is_refused() {
    let store = store_with_sessions();
    let result = store.append_event(&sid("s1"), Some(u64::MAX), &text("a"), 1);
    assert!(matches!(result, Err(StoreError::OutOfRange(_))));
    assert!(matches!(
        store.events_after(&sid("s1"), u64::MAX, 1),
        Err(StoreError::OutOfRange(_))
    ));
}

#[test]
fn requests_are_listed_newest_first_and_repeats_ignored() {
    let store = store_with_sessions();
    store.record_request(&request("s1", "r1", 10)).unwrap();
    store.record_request(&request("s1", "r2", 20)).unwrap();
    let mut repeat = request("s1", "r1", 30);
    repeat.summary = "Changed".to_owned();
    store.record_request(&repeat).unwrap();

    let listed = store.requests(&sid("s1")).unwrap();
    assert_eq!(
        listed,
        vec![request("s1", "r2", 20), request("s1", "r1", 10)]
    );
    assert!(store.requests(&sid("s2")).unwrap().is_empty());
}

#[test]
fn record_request_for_unknown_session_fails() {
    let store = store_with_sessions();
    let result = store.record_request(&request("missing", "r1", 1));
    assert!(matches!(result, Err(StoreError::NotFound(_))));
}

#[test]
fn answers_are_recorded_once() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    let r1 = RequestId::new("r1");
    store.record_request(&request("s1", "r1", 10)).unwrap();

    store
        .record_answer(&s1, &r1, &Answer::AllowOnce, 15)
        .unwrap();
    assert!(matches!(
        store.record_answer(&s1, &r1, &Answer::Deny, 16),
        Err(StoreError::AlreadyAnswered)
    ));
    assert!(matches!(
        store.record_answer(&s1, &RequestId::new("missing"), &Answer::Deny, 16),
        Err(StoreError::NotFound(_))
    ));
    // The id exists, but in another session.
    assert!(matches!(
        store.record_answer(&sid("s2"), &r1, &Answer::Deny, 16),
        Err(StoreError::NotFound(_))
    ));

    let stored = &store.requests(&s1).unwrap()[0];
    assert_eq!(stored.answer, Some(Answer::AllowOnce));
    assert_eq!(stored.answered_at_ms, Some(15));
}

#[test]
fn text_answers_round_trip() {
    let store = store_with_sessions();
    let mut question = request("s1", "r1", 10);
    question.turn = None;
    question.kind = RequestKind::Question;
    question.command = None;
    store.record_request(&question).unwrap();
    let answer = Answer::Text {
        value: "main".to_owned(),
    };
    store
        .record_answer(&sid("s1"), &RequestId::new("r1"), &answer, 11)
        .unwrap();

    question.answer = Some(answer);
    question.answered_at_ms = Some(11);
    assert_eq!(store.requests(&sid("s1")).unwrap(), vec![question]);
}

#[test]
fn a_request_keeps_its_first_outcome() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    let r1 = RequestId::new("r1");
    store.record_request(&request("s1", "r1", 10)).unwrap();
    assert_eq!(store.requests(&s1).unwrap()[0].outcome, None);

    store
        .record_outcome(&s1, &r1, RequestOutcome::Allowed, 12)
        .unwrap();
    store
        .record_outcome(&s1, &r1, RequestOutcome::Withdrawn, 13)
        .unwrap();
    // A request this store never saw is not an error.
    store
        .record_outcome(&s1, &RequestId::new("missing"), RequestOutcome::Denied, 13)
        .unwrap();

    let stored = &store.requests(&s1).unwrap()[0];
    assert_eq!(stored.outcome, Some(RequestOutcome::Allowed));
    assert_eq!(stored.closed_at_ms, Some(12));
}

#[test]
fn closing_open_requests_leaves_closed_ones_and_other_sessions() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    store.record_request(&request("s1", "r1", 10)).unwrap();
    store.record_request(&request("s1", "r2", 11)).unwrap();
    store.record_request(&request("s2", "r3", 12)).unwrap();
    store
        .record_outcome(&s1, &RequestId::new("r1"), RequestOutcome::Denied, 13)
        .unwrap();

    store
        .close_open_requests(&s1, RequestOutcome::Withdrawn, 20)
        .unwrap();

    let closed: Vec<_> = store
        .requests(&s1)
        .unwrap()
        .into_iter()
        .map(|r| (r.id.as_str().to_owned(), r.outcome, r.closed_at_ms))
        .collect();
    assert_eq!(
        closed,
        [
            ("r2".to_owned(), Some(RequestOutcome::Withdrawn), Some(20)),
            ("r1".to_owned(), Some(RequestOutcome::Denied), Some(13)),
        ]
    );
    assert_eq!(store.requests(&sid("s2")).unwrap()[0].closed_at_ms, None);
}

#[test]
fn usage_is_one_row_per_turn() {
    let store = store_with_sessions();
    store.record_usage(&usage("s1", "t1", 10, 100)).unwrap();
    store.record_usage(&usage("s1", "t2", 20, 200)).unwrap();
    let mut replacement = usage("s1", "t1", 30, 150);
    replacement.cost = Cost::Unknown;
    replacement.model = None;
    store.record_usage(&replacement).unwrap();

    assert_eq!(
        store.usage_for(&sid("s1")).unwrap(),
        vec![usage("s1", "t2", 20, 200), replacement]
    );
    assert!(store.usage_for(&sid("s2")).unwrap().is_empty());
}

#[test]
fn record_usage_for_unknown_session_fails() {
    let store = store_with_sessions();
    let result = store.record_usage(&usage("missing", "t1", 1, 1));
    assert!(matches!(result, Err(StoreError::NotFound(_))));
}

#[test]
fn usage_since_includes_the_boundary() {
    let store = store_with_sessions();
    store.record_usage(&usage("s1", "t1", 99, 1)).unwrap();
    store.record_usage(&usage("s2", "t1", 100, 2)).unwrap();
    let mut subscription = usage("s1", "t2", 101, 3);
    subscription.cost = Cost::Subscription;
    store.record_usage(&subscription).unwrap();

    assert_eq!(
        store.usage_since(100).unwrap(),
        vec![usage("s2", "t1", 100, 2), subscription]
    );
    assert_eq!(store.usage_since(0).unwrap().len(), 3);
    assert!(store.usage_since(102).unwrap().is_empty());
}

#[test]
fn prices_are_saved_listed_and_deleted() {
    let store = Store::open_in_memory().unwrap();
    store.save_price("zeta", &price(1)).unwrap();
    store.save_price("alpha", &price(2)).unwrap();
    let mut cheaper = price(3);
    cheaper.cached_input = Some(Micros(500));
    cheaper.billing = Billing::Local;
    store.save_price("zeta", &cheaper).unwrap();

    assert_eq!(
        store.prices().unwrap(),
        vec![("alpha".to_owned(), price(2)), ("zeta".to_owned(), cheaper)]
    );

    store.delete_price("alpha").unwrap();
    store.delete_price("never-saved").unwrap();
    assert_eq!(store.prices().unwrap().len(), 1);
}

#[test]
fn settings_are_saved_and_overwritten() {
    let store = Store::open_in_memory().unwrap();
    assert_eq!(store.setting("theme").unwrap(), None);
    store.set_setting("theme", "dark").unwrap();
    store.set_setting("theme", "light").unwrap();
    assert_eq!(store.setting("theme").unwrap().as_deref(), Some("light"));
}

#[test]
fn drafts_are_saved_and_empty_text_removes_them() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    assert_eq!(store.draft(&s1).unwrap(), None);
    store.set_draft(&s1, "first").unwrap();
    store.set_draft(&s1, "second").unwrap();
    assert_eq!(store.draft(&s1).unwrap().as_deref(), Some("second"));

    store.set_draft(&s1, "").unwrap();
    assert_eq!(store.draft(&s1).unwrap(), None);

    assert!(matches!(
        store.set_draft(&sid("missing"), "text"),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn an_open_turn_keeps_its_cursor_until_it_is_closed() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    assert_eq!(store.open_turn_of(&s1).unwrap(), None);

    store.open_turn(&s1, &TurnId::new("run_1")).unwrap();
    assert_eq!(
        store.open_turn_of(&s1).unwrap(),
        Some(OpenTurn {
            turn: TurnId::new("run_1"),
            cursor: None
        })
    );
    let seq = store.append_turn_event(&s1, &text("a"), 5, 7).unwrap();
    assert_eq!(seqs(&store.events_after(&s1, 0, 10).unwrap()), [seq]);
    assert_eq!(store.open_turn_of(&s1).unwrap().unwrap().cursor, Some(7));

    // A new turn starts with no cursor of its own.
    store.open_turn(&s1, &TurnId::new("run_2")).unwrap();
    assert_eq!(
        store.open_turn_of(&s1).unwrap(),
        Some(OpenTurn {
            turn: TurnId::new("run_2"),
            cursor: None
        })
    );
    store.close_turn(&s1).unwrap();
    assert_eq!(store.open_turn_of(&s1).unwrap(), None);
    // With no open turn the event is still stored.
    store.append_turn_event(&s1, &text("b"), 6, 9).unwrap();
    assert_eq!(store.events_after(&s1, 0, 10).unwrap().len(), 2);
    assert_eq!(store.open_turn_of(&s1).unwrap(), None);
}

#[test]
fn an_open_turn_goes_with_its_session_and_needs_one() {
    let store = store_with_sessions();
    store.open_turn(&sid("s1"), &TurnId::new("run_1")).unwrap();
    store.delete_session(&sid("s1")).unwrap();
    assert_eq!(store.open_turn_of(&sid("s1")).unwrap(), None);
    assert!(matches!(
        store.open_turn(&sid("missing"), &TurnId::new("run_1")),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn a_version_1_database_is_brought_up_to_date() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
    }

    let store = Store::open(&path).unwrap();
    store.save_backend(&backend("b1", "Local")).unwrap();
    store.save_session(&session("s1", "b1", 1)).unwrap();
    store.open_turn(&sid("s1"), &TurnId::new("run_1")).unwrap();
    assert!(store.open_turn_of(&sid("s1")).unwrap().is_some());
}

#[test]
fn a_version_2_database_keeps_its_requests_and_gains_outcomes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(SCHEMA_V2).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
        conn.execute_batch(
            "INSERT INTO backends (id, kind, label, base_url) VALUES ('b1', 'open_ai', 'Local', 'x');
             INSERT INTO sessions (id, backend, name, title, state, density, created_at_ms,
                updated_at_ms) VALUES ('s1', 'b1', 'Fern', '', 'idle', 'desk', 1, 1);
             INSERT INTO requests (session, id, kind, summary, asked_at_ms)
                VALUES ('s1', 'r1', 'approval', 'Run the tests', 5);",
        )
        .unwrap();
    }

    let store = Store::open(&path).unwrap();
    let s1 = sid("s1");
    let old = &store.requests(&s1).unwrap()[0];
    assert_eq!((old.outcome, old.closed_at_ms), (None, None));
    store
        .record_outcome(&s1, &RequestId::new("r1"), RequestOutcome::Withdrawn, 9)
        .unwrap();
    let closed = &store.requests(&s1).unwrap()[0];
    assert_eq!(closed.outcome, Some(RequestOutcome::Withdrawn));
    assert_eq!(closed.closed_at_ms, Some(9));
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
}

#[test]
fn a_version_3_database_gains_identities_and_keeps_every_face() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(SCHEMA_V2).unwrap();
        conn.execute_batch(SCHEMA_V3).unwrap();
        conn.pragma_update(None, "user_version", 3).unwrap();
        conn.execute_batch(
            "INSERT INTO backends (id, kind, label, base_url) VALUES ('b1', 'open_ai', 'Local', 'x');
             INSERT INTO sessions (id, backend, name, title, state, density, created_at_ms,
                updated_at_ms) VALUES ('s1', 'b1', 'Fern', '', 'idle', 'desk', 1, 1);
             INSERT INTO sessions (id, backend, name, title, state, density, created_at_ms,
                updated_at_ms) VALUES ('s2', 'b1', 'Reed', '', 'idle', 'desk', 2, 2);",
        )
        .unwrap();
    }

    let store = Store::open(&path).unwrap();
    for (id, name) in [("s1", "Fern"), ("s2", "Reed")] {
        let record = store.session(&sid(id)).unwrap().unwrap();
        assert_eq!(record.name, name);
        assert_eq!(record.look, name);
        assert_eq!(record.role, "");
        assert_eq!(record.instructions, "");
        assert!(!record.trial);
        assert_eq!(record.bot, Some(BotId::new(id)));
        let bot = store.bot(&BotId::new(id)).unwrap().unwrap();
        assert_eq!((bot.name.as_str(), bot.look.as_str()), (name, name));
        assert_eq!(bot.current, Some(sid(id)));
    }
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
}

#[test]
fn edit_session_sets_the_identity_and_leaves_state_and_times() {
    let store = store_with_sessions();
    store
        .set_session_state(&sid("s1"), RunState::Done, 300)
        .unwrap();
    let mut edited = session("s1", "b1", 999);
    edited.name = "Moss".to_owned();
    edited.model = None;
    edited.role = "Reviews code".to_owned();
    edited.instructions = "Be brief.".to_owned();
    edited.look = "Fern".to_owned();
    store.edit_session(&edited).unwrap();

    let stored = store.session(&sid("s1")).unwrap().unwrap();
    assert_eq!(
        (stored.name.as_str(), stored.model.as_deref()),
        ("Moss", None)
    );
    assert_eq!(stored.role, "Reviews code");
    assert_eq!(stored.instructions, "Be brief.");
    assert_eq!(stored.look, "Fern");
    assert_eq!(stored.state, RunState::Done);
    assert_eq!((stored.created_at_ms, stored.updated_at_ms), (100, 300));

    assert!(matches!(
        store.edit_session(&session("missing", "b1", 1)),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn a_deleted_trial_keeps_its_usage_in_the_spend() {
    let store = store_with_sessions();
    let mut trial = session("t1", "b1", 300);
    trial.trial = true;
    store.save_session(&trial).unwrap();
    store
        .append_event(&sid("t1"), None, &text("hi"), 1)
        .unwrap();
    store.record_usage(&usage("t1", "run-1", 400, 10)).unwrap();
    store.record_usage(&usage("s1", "run-1", 500, 20)).unwrap();
    assert_eq!(store.trials().unwrap(), [sid("t1")]);

    store.delete_trial(&sid("t1")).unwrap();

    assert_eq!(store.session(&sid("t1")).unwrap(), None);
    assert!(store.trials().unwrap().is_empty());
    assert!(store.events_after(&sid("t1"), 0, 10).unwrap().is_empty());
    assert!(store.usage_for(&sid("t1")).unwrap().is_empty());
    assert_eq!(
        store.usage_since(0).unwrap(),
        vec![usage("t1", "run-1", 400, 10), usage("s1", "run-1", 500, 20)]
    );
    assert_eq!(store.usage_since(450).unwrap().len(), 1);

    // A later price reaches the kept row too.
    store
        .set_usage_cost(&sid("t1"), &TurnId::new("run-1"), &Cost::Subscription)
        .unwrap();
    assert_eq!(store.usage_since(0).unwrap()[0].cost, Cost::Subscription);

    // Deleting a trial that is gone, or a session that is not a trial, does nothing.
    store.delete_trial(&sid("t1")).unwrap();
    store.delete_trial(&sid("s1")).unwrap();
    assert!(store.session(&sid("s1")).unwrap().is_some());
    assert_eq!(store.usage_since(0).unwrap().len(), 2);
}

#[test]
fn reopening_a_file_keeps_data_and_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    {
        let store = Store::open(&path).unwrap();
        store.save_backend(&backend("b1", "Local")).unwrap();
        store.save_session(&session("s1", "b1", 1)).unwrap();
        store
            .append_event(&sid("s1"), Some(3), &text("a"), 1)
            .unwrap();
    }

    let store = Store::open(&path).unwrap();
    assert_eq!(store.backends().unwrap(), vec![backend("b1", "Local")]);
    assert_eq!(
        store.session(&sid("s1")).unwrap(),
        Some(session("s1", "b1", 1))
    );
    assert_eq!(store.last_remote_seq(&sid("s1")).unwrap(), Some(3));
    assert_eq!(
        store.append_event(&sid("s1"), None, &text("b"), 2).unwrap(),
        2
    );
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
    let mode: String = conn
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

#[test]
fn a_newer_database_is_refused_and_left_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE future (x INTEGER)")
            .unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
    }
    let before = std::fs::read(&path).unwrap();

    let result = Store::open(&path);
    assert!(matches!(
        result,
        Err(StoreError::TooNew {
            found: 99,
            known: 15
        })
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert!(!dir.path().join("mosspit.db-wal").exists());
}

#[test]
fn concurrent_appends_get_gap_free_numbers() {
    let store = Arc::new(store_with_sessions());
    let per_thread = 200;
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let store = Arc::clone(&store);
            thread::spawn(move || {
                (0..per_thread)
                    .map(|i| store.append_event(&sid("s1"), None, &text("x"), i).unwrap())
                    .collect::<Vec<u64>>()
            })
        })
        .collect();

    let mut returned: Vec<u64> = handles
        .into_iter()
        .flat_map(|handle| handle.join().unwrap())
        .collect();
    returned.sort_unstable();
    let expected: Vec<u64> = (1..=2 * per_thread as u64).collect();
    assert_eq!(returned, expected);
    assert_eq!(
        seqs(&store.events_after(&sid("s1"), 0, 1000).unwrap()),
        expected
    );
}

#[test]
fn a_poisoned_lock_is_recovered() {
    let store = Arc::new(store_with_sessions());
    let poisoner = Arc::clone(&store);
    let result = thread::spawn(move || {
        let _guard = poisoner.conn();
        panic!("poison the lock");
    })
    .join();
    assert!(result.is_err());
    assert!(store.conn.is_poisoned());

    assert_eq!(
        store.append_event(&sid("s1"), None, &text("a"), 1).unwrap(),
        1
    );
}

/// Builds a version 4 database at `path` with two bots that have events, usage, a request
/// and a draft, and one leftover trial.
fn version_4_database(path: &Path) {
    let conn = Connection::open(path).unwrap();
    for sql in [SCHEMA_V1, SCHEMA_V2, SCHEMA_V3, SCHEMA_V4] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", 4).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.execute_batch(
        r#"INSERT INTO backends (id, kind, label, base_url) VALUES ('b1', 'hermes', 'Local', 'x');
         INSERT INTO sessions (id, backend, remote_id, name, title, model, state, density,
            created_at_ms, updated_at_ms, role, instructions, look, trial)
            VALUES ('s1', 'b1', 'hermes-1', 'Fern', 'Tidy the build', 'gpt-test', 'done',
                'home', 1, 50, 'Reviews code', 'Be brief.', 'moss-7', 0);
         INSERT INTO sessions (id, backend, name, title, state, density, created_at_ms,
            updated_at_ms, look) VALUES ('s2', 'b1', 'Reed', 'Write docs', 'error', 'desk', 2, 60,
                'Reed');
         INSERT INTO sessions (id, backend, name, title, state, density, created_at_ms,
            updated_at_ms, trial) VALUES ('t1', 'b1', 'Draft', '', 'idle', 'desk', 3, 3, 1);
         INSERT INTO events (session, seq, at_ms, event)
            VALUES ('s1', 1, 10, '{"type":"user_message","text":"Tidy the build"}');
         INSERT INTO events (session, seq, at_ms, event)
            VALUES ('s2', 1, 20, '{"type":"user_message","text":"Write docs"}');
         INSERT INTO events (session, seq, at_ms, event)
            VALUES ('s2', 2, 21, '{"type":"text","delta":"On it."}');
         INSERT INTO requests (session, id, kind, summary, asked_at_ms)
            VALUES ('s1', 'r1', 'approval', 'Run the tests', 11);
         INSERT INTO requests (session, id, kind, summary, asked_at_ms)
            VALUES ('s2', 'r2', 'question', 'Which file?', 22);
         INSERT INTO drafts (session, body) VALUES ('s1', 'unsent one');
         INSERT INTO drafts (session, body) VALUES ('s2', 'unsent two');"#,
    )
    .unwrap();
    for (session, input) in [("s1", 10), ("s2", 20)] {
        let record = usage(session, "run-1", 30, input);
        conn.execute(
            "INSERT INTO usage (session, turn, model, usage, cost, at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                session,
                "run-1",
                record.model,
                serde_json::to_string(&record.usage).unwrap(),
                serde_json::to_string(&record.cost).unwrap(),
                30
            ],
        )
        .unwrap();
    }
}

#[test]
fn a_version_4_database_turns_every_bot_into_a_bot_with_its_thread_as_its_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);

    let store = Store::open(&path).unwrap();

    let bots = store.bots().unwrap();
    let ids: Vec<&str> = bots.iter().map(|bot| bot.id.as_str()).collect();
    assert_eq!(ids, ["s2", "s1"]);
    assert_eq!(
        store.bot(&BotId::new("s1")).unwrap(),
        Some(BotRecord {
            id: BotId::new("s1"),
            backend: BackendId::new("b1"),
            name: "Fern".into(),
            model: Some("gpt-test".into()),
            density: Density::Home,
            role: "Reviews code".into(),
            instructions: "Be brief.".into(),
            look: "moss-7".into(),
            current: Some(sid("s1")),
            created_at_ms: 1,
            handle: String::new(),
            folder: String::new(),
            access: "read".into(),
            effort: String::new(),
            options: std::collections::BTreeMap::new(),
            group: None,
        })
    );
    for (id, title, state, events) in [
        ("s1", "Tidy the build", RunState::Done, 1),
        ("s2", "Write docs", RunState::Error, 2),
    ] {
        let bot = BotId::new(id);
        let conversations = store.conversations(&bot).unwrap();
        assert_eq!(conversations.len(), 1);
        let session = &conversations[0];
        assert_eq!(session.id, sid(id));
        assert_eq!(session.bot, Some(bot.clone()));
        assert_eq!((session.title.as_str(), session.state), (title, state));
        assert_eq!(store.events_after(&sid(id), 0, 10).unwrap().len(), events);
        assert_eq!(store.requests(&sid(id)).unwrap().len(), 1);
        assert_eq!(store.usage_for(&sid(id)).unwrap().len(), 1);
        assert_eq!(store.usage_for_bot(&bot).unwrap().len(), 1);
    }
    assert_eq!(
        store
            .session(&sid("s1"))
            .unwrap()
            .unwrap()
            .remote_id
            .as_deref(),
        Some("hermes-1")
    );
    assert_eq!(
        store.draft(&sid("s1")).unwrap().as_deref(),
        Some("unsent one")
    );
    assert_eq!(
        store.draft(&sid("s2")).unwrap().as_deref(),
        Some("unsent two")
    );
    let trial = store.session(&sid("t1")).unwrap().unwrap();
    assert!(trial.trial);
    assert_eq!(trial.bot, None);
    assert_eq!(store.trials().unwrap(), [sid("t1")]);
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
}

#[test]
fn upgrading_a_file_leaves_a_copy_of_it_at_the_old_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    let copy = dir.path().join("mosspit.db.before-v4");
    std::fs::write(&copy, b"an older copy").unwrap();

    let store = Store::open(&path).unwrap();
    assert_eq!(store.bots().unwrap().len(), 2);
    drop(store);

    let conn =
        Connection::open_with_flags(&copy, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    assert_eq!(user_version(&conn).unwrap(), 4);
    let count = |sql: &str| -> i64 { conn.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM sessions"), 3);
    assert_eq!(count("SELECT COUNT(*) FROM events"), 3);
    assert_eq!(count("SELECT COUNT(*) FROM usage"), 2);
    assert_eq!(count("SELECT COUNT(*) FROM requests"), 2);
    assert_eq!(count("SELECT COUNT(*) FROM drafts"), 2);
    assert_eq!(
        count("SELECT COUNT(*) FROM sqlite_master WHERE name = 'bots'"),
        0
    );
    assert!(!dir.path().join("mosspit.db.before-v4.partial").exists());
}

#[test]
fn opening_a_new_or_up_to_date_file_makes_no_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    drop(Store::open(&path).unwrap());
    drop(Store::open(&path).unwrap());

    let names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains("before"))
        .collect();
    assert!(names.is_empty(), "{names:?}");
}

#[test]
fn a_copy_that_cannot_be_written_stops_the_upgrade() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    // A directory where the copy should go makes the rename fail.
    std::fs::create_dir(dir.path().join("mosspit.db.before-v4")).unwrap();
    std::fs::write(dir.path().join("mosspit.db.before-v4").join("x"), b"x").unwrap();

    assert!(matches!(Store::open(&path), Err(StoreError::Backup(_))));
    assert!(!dir.path().join("mosspit.db.before-v4.partial").exists());
    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), 4);
}

/// A store with backend `b1` and bot `m1`, whose first conversation is `c1`.
fn store_with_bot() -> Store {
    let store = Store::open_in_memory().unwrap();
    store.save_backend(&backend("b1", "Local")).unwrap();
    store
        .create_bot(&bot("m1"), &conversation("c1", "m1", 100))
        .unwrap();
    store
}

fn bot(id: &str) -> BotRecord {
    BotRecord {
        id: BotId::new(id),
        backend: BackendId::new("b1"),
        name: "Fern".into(),
        model: Some("gpt-test".into()),
        density: Density::Desk,
        role: "Reviews code".into(),
        instructions: String::new(),
        look: String::new(),
        current: None,
        created_at_ms: 10,
        handle: String::new(),
        folder: String::new(),
        access: "read".into(),
        effort: String::new(),
        options: std::collections::BTreeMap::new(),
        group: None,
    }
}

fn conversation(id: &str, bot: &str, at_ms: i64) -> SessionRecord {
    let mut record = session(id, "b1", at_ms);
    record.bot = Some(BotId::new(bot));
    record
}

#[test]
fn a_new_bot_is_saved_with_its_first_conversation_as_the_current_one() {
    let store = store_with_bot();
    let saved = store.bot(&BotId::new("m1")).unwrap().unwrap();
    assert_eq!(saved.current, Some(sid("c1")));
    assert_eq!(saved.role, "Reviews code");
    assert_eq!(store.bots().unwrap(), [saved]);
    assert_eq!(store.bot(&BotId::new("missing")).unwrap(), None);
}

#[test]
fn saving_a_bot_keeps_its_current_conversation_and_creation_time() {
    let store = store_with_bot();
    let mut changed = bot("m1");
    changed.name = "Moss".into();
    changed.created_at_ms = 999;
    store.save_bot(&changed).unwrap();

    let saved = store.bot(&BotId::new("m1")).unwrap().unwrap();
    assert_eq!(saved.name, "Moss");
    assert_eq!(saved.current, Some(sid("c1")));
    assert_eq!(saved.created_at_ms, 10);
}

#[test]
fn the_current_conversation_must_be_one_of_the_bots_own() {
    let store = store_with_bot();
    store
        .create_bot(&bot("m2"), &conversation("c9", "m2", 50))
        .unwrap();
    store.save_session(&conversation("c2", "m1", 200)).unwrap();

    store.set_current(&BotId::new("m1"), &sid("c2")).unwrap();
    assert_eq!(
        store.bot(&BotId::new("m1")).unwrap().unwrap().current,
        Some(sid("c2"))
    );
    assert!(matches!(
        store.set_current(&BotId::new("m1"), &sid("c9")),
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.set_current(&BotId::new("m1"), &sid("missing")),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn a_bots_conversations_are_listed_most_recently_active_first() {
    let store = store_with_bot();
    store.save_session(&conversation("c2", "m1", 200)).unwrap();
    store.save_session(&conversation("c3", "m1", 150)).unwrap();
    store.save_session(&session("s9", "b1", 300)).unwrap();

    let ids: Vec<SessionId> = store
        .conversations(&BotId::new("m1"))
        .unwrap()
        .into_iter()
        .map(|record| record.id)
        .collect();
    assert_eq!(ids, [sid("c2"), sid("c3"), sid("c1")]);
}

#[test]
fn bots_are_listed_by_their_most_recent_activity() {
    let store = store_with_bot();
    store
        .create_bot(&bot("m2"), &conversation("c2", "m2", 200))
        .unwrap();
    let order = |store: &Store| -> Vec<String> {
        store
            .bots()
            .unwrap()
            .into_iter()
            .map(|bot| bot.id.0)
            .collect()
    };
    assert_eq!(order(&store), ["m2", "m1"]);

    store
        .set_session_state(&sid("c1"), RunState::Done, 300)
        .unwrap();
    assert_eq!(order(&store), ["m1", "m2"]);
}

#[test]
fn a_deleted_conversation_keeps_its_usage_for_its_bot_and_the_spend() {
    let store = store_with_bot();
    store.save_session(&conversation("c2", "m1", 200)).unwrap();
    store
        .append_event(&sid("c2"), None, &text("hi"), 1)
        .unwrap();
    store.record_usage(&usage("c1", "run-1", 400, 10)).unwrap();
    store.record_usage(&usage("c2", "run-2", 500, 20)).unwrap();

    store.delete_conversation(&sid("c2")).unwrap();

    assert_eq!(store.session(&sid("c2")).unwrap(), None);
    assert!(store.events_after(&sid("c2"), 0, 10).unwrap().is_empty());
    assert_eq!(store.usage_since(0).unwrap().len(), 2);
    assert_eq!(
        store.usage_for_bot(&BotId::new("m1")).unwrap(),
        [usage("c1", "run-1", 400, 10), usage("c2", "run-2", 500, 20)]
    );
}

#[test]
fn deleting_a_bot_removes_its_conversations_and_their_usage() {
    let store = store_with_bot();
    store
        .create_bot(&bot("m2"), &conversation("k1", "m2", 50))
        .unwrap();
    store.save_session(&conversation("c2", "m1", 200)).unwrap();
    store.save_session(&conversation("c3", "m1", 300)).unwrap();
    for id in ["c1", "c2", "c3", "k1"] {
        store.append_event(&sid(id), None, &text("hi"), 1).unwrap();
        store.record_usage(&usage(id, "run-1", 400, 10)).unwrap();
    }
    store.delete_conversation(&sid("c3")).unwrap();

    store.delete_bot(&BotId::new("m1")).unwrap();

    assert_eq!(store.bot(&BotId::new("m1")).unwrap(), None);
    for id in ["c1", "c2", "c3"] {
        assert_eq!(store.session(&sid(id)).unwrap(), None);
        assert!(store.events_after(&sid(id), 0, 10).unwrap().is_empty());
    }
    assert!(store.usage_for_bot(&BotId::new("m1")).unwrap().is_empty());
    assert_eq!(
        store.usage_since(0).unwrap(),
        [usage("k1", "run-1", 400, 10)]
    );
    assert!(store.session(&sid("k1")).unwrap().is_some());
}

#[test]
fn delete_backend_is_refused_while_a_bot_uses_it() {
    let store = store_with_bot();
    assert!(matches!(
        store.delete_backend(&BackendId::new("b1")),
        Err(StoreError::InUse(_))
    ));
    store.delete_bot(&BotId::new("m1")).unwrap();
    store.delete_backend(&BackendId::new("b1")).unwrap();
}

fn waiting_texts(store: &Store, session: &str) -> Vec<(String, WaitingStage, bool)> {
    store
        .waiting(&sid(session))
        .unwrap()
        .into_iter()
        .map(|record| (record.text, record.stage, record.after_tool))
        .collect()
}

#[test]
fn waiting_messages_are_kept_in_order_with_their_stage() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    let first = store
        .add_waiting(&s1, "First", WaitingStage::Queued, 10)
        .unwrap();
    let second = store
        .add_waiting(&s1, "Second", WaitingStage::Held, 11)
        .unwrap();
    store
        .add_waiting(&sid("s2"), "Elsewhere", WaitingStage::Held, 12)
        .unwrap();

    store
        .set_waiting_stage(&[first], WaitingStage::Sent)
        .unwrap();
    store.mark_after_tool(&[first]).unwrap();
    assert_eq!(
        store.waiting(&s1).unwrap()[0],
        WaitingRecord {
            id: first,
            session: s1.clone(),
            text: "First".into(),
            attachments: Vec::new(),
            stage: WaitingStage::Sent,
            after_tool: true,
            at_ms: 10,
            from: None,
        }
    );
    assert_eq!(
        waiting_texts(&store, "s1")[1],
        ("Second".to_owned(), WaitingStage::Held, false)
    );

    store.remove_waiting(&[second]).unwrap();
    assert_eq!(waiting_texts(&store, "s1").len(), 1);
    assert_eq!(waiting_texts(&store, "s2").len(), 1);
}

#[test]
fn a_waiting_message_needs_its_session_and_goes_with_it() {
    let store = store_with_sessions();
    assert!(matches!(
        store.add_waiting(&sid("nope"), "x", WaitingStage::Held, 1),
        Err(StoreError::NotFound(_))
    ));
    store
        .add_waiting(&sid("s1"), "x", WaitingStage::Held, 1)
        .unwrap();
    store.delete_session(&sid("s1")).unwrap();
    assert!(store.waiting(&sid("s1")).unwrap().is_empty());
}

#[test]
fn landing_stores_the_event_and_lets_go_of_the_messages() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    store.append_event(&s1, None, &text("a"), 1).unwrap();
    let landed = store
        .add_waiting(&s1, "Also", WaitingStage::Sent, 2)
        .unwrap();
    let kept = store
        .add_waiting(&s1, "Later", WaitingStage::Held, 3)
        .unwrap();
    let event = BackendEvent::Interjected {
        texts: vec!["Also".into()],
        cut: None,
        attachments: Vec::new(),
    };

    assert_eq!(store.append_landing(&s1, &event, 4, &[landed]).unwrap(), 2);
    assert_eq!(store.events_after(&s1, 1, 10).unwrap()[0].event, event);
    let left: Vec<i64> = store.waiting(&s1).unwrap().iter().map(|w| w.id).collect();
    assert_eq!(left, [kept]);
}

#[test]
fn returned_messages_become_the_draft_together() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    let id = store
        .add_waiting(&s1, "Also", WaitingStage::Held, 2)
        .unwrap();
    store
        .return_waiting(&s1, &[id], "Also\n\nhalf typed")
        .unwrap();
    assert!(store.waiting(&s1).unwrap().is_empty());
    assert_eq!(
        store.draft(&s1).unwrap().as_deref(),
        Some("Also\n\nhalf typed")
    );
}

#[test]
fn a_version_5_database_gains_waiting_messages_and_leaves_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA_V5).unwrap();
        conn.pragma_update(None, "user_version", 5).unwrap();
    }

    let store = Store::open(&path).unwrap();
    assert_eq!(store.bots().unwrap().len(), 2);
    assert_eq!(store.events_after(&sid("s2"), 0, 10).unwrap().len(), 2);
    assert_eq!(
        store.draft(&sid("s1")).unwrap().as_deref(),
        Some("unsent one")
    );
    store
        .add_waiting(&sid("s1"), "More", WaitingStage::Held, 1)
        .unwrap();
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
    let copy = Connection::open_with_flags(
        dir.path().join("mosspit.db.before-v5"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(user_version(&copy).unwrap(), 5);
    let count = |sql: &str| -> i64 { copy.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM bots"), 2);
    assert_eq!(
        count("SELECT COUNT(*) FROM sqlite_master WHERE name = 'waiting'"),
        0
    );
}

#[test]
fn a_version_6_database_gains_attachments_and_leaves_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA_V5).unwrap();
        conn.execute_batch(SCHEMA_V6).unwrap();
        conn.execute(
            "INSERT INTO waiting (session, text, stage, at_ms) VALUES ('s2', 'Also', 'held', 5)",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 6).unwrap();
    }

    let store = Store::open(&path).unwrap();
    // Messages stored before attachments existed load with none.
    let events = store.events_after(&sid("s1"), 0, 10).unwrap();
    assert_eq!(
        events[0].event,
        BackendEvent::UserMessage {
            text: "Tidy the build".into(),
            attachments: Vec::new(),
            from: None,
        }
    );
    let waiting = store.waiting(&sid("s2")).unwrap();
    assert_eq!(waiting[0].text, "Also");
    assert!(waiting[0].attachments.is_empty());
    store
        .add_attachment(&sid("s1"), &note("a1"), b"x", AttachmentPlace::Draft, 1)
        .unwrap();
    assert_eq!(store.draft_attachments(&sid("s1")).unwrap(), [note("a1")]);
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
    let copy = Connection::open_with_flags(
        dir.path().join("mosspit.db.before-v6"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(user_version(&copy).unwrap(), 6);
    let count = |sql: &str| -> i64 { copy.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(count("SELECT COUNT(*) FROM waiting"), 1);
    assert_eq!(
        count("SELECT COUNT(*) FROM sqlite_master WHERE name = 'attachments'"),
        0
    );
}

fn note(id: &str) -> Attachment {
    Attachment {
        id: AttachmentId::new(id),
        kind: crate::attachment::AttachmentKind::Text,
        name: format!("{id}.txt"),
        media_type: "text/plain".into(),
        size: 1,
        width: None,
        height: None,
    }
}

#[test]
fn draft_attachments_keep_their_order_and_returned_ones_go_first() {
    let store = store_with_sessions();
    let s1 = sid("s1");
    for id in ["a1", "a2"] {
        store
            .add_attachment(&s1, &note(id), id.as_bytes(), AttachmentPlace::Draft, 1)
            .unwrap();
    }
    store
        .add_attachment(&s1, &note("w1"), b"w", AttachmentPlace::Draft, 2)
        .unwrap();
    let waiting = store
        .add_waiting_with(&s1, "Later", &[note("w1")], WaitingStage::Held, 3)
        .unwrap();
    let names = |store: &Store| -> Vec<String> {
        store
            .draft_attachments(&sid("s1"))
            .unwrap()
            .into_iter()
            .map(|a| a.id.0)
            .collect()
    };
    // Sending it took it out of the draft.
    assert_eq!(names(&store), ["a1", "a2"]);
    assert_eq!(store.waiting(&s1).unwrap()[0].attachments, [note("w1")]);

    store
        .return_waiting_with(&s1, &[waiting], "Later", &[&AttachmentId::new("w1")])
        .unwrap();
    assert_eq!(names(&store), ["w1", "a1", "a2"]);
    assert_eq!(
        store.attachment_bytes(&AttachmentId::new("a2")).unwrap(),
        Some(b"a2".to_vec())
    );
}

#[test]
fn attachments_go_with_their_session_and_loose_ones_can_be_cleared() {
    let store = store_with_sessions();
    store
        .add_attachment(&sid("s1"), &note("a1"), b"x", AttachmentPlace::Kept, 1)
        .unwrap();
    store
        .add_attachment(&sid("s2"), &note("a2"), b"x", AttachmentPlace::Loose, 1)
        .unwrap();
    assert!(matches!(
        store.add_attachment(&sid("nope"), &note("a3"), b"x", AttachmentPlace::Draft, 1),
        Err(StoreError::NotFound(_))
    ));
    let (session, _, place) = store.attachment(&AttachmentId::new("a2")).unwrap().unwrap();
    assert_eq!((session, place), (sid("s2"), AttachmentPlace::Loose));

    store.delete_session(&sid("s1")).unwrap();
    assert_eq!(store.attachment_count(&sid("s1")).unwrap(), 0);
    store.delete_loose_attachments().unwrap();
    assert_eq!(store.attachment_count(&sid("s2")).unwrap(), 0);
}

#[test]
fn a_version_7_database_gains_hermes_bots_and_leaves_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA_V5).unwrap();
        conn.execute_batch(SCHEMA_V6).unwrap();
        conn.execute_batch(SCHEMA_V7).unwrap();
        conn.pragma_update(None, "user_version", 7).unwrap();
    }

    let store = Store::open(&path).unwrap();
    // Bots and conversations from before run on the default agent, outside any section.
    let bot = store.bot(&BotId::new("s1")).unwrap().unwrap();
    assert_eq!(bot.handle, "");
    let session = store.session(&sid("s1")).unwrap().unwrap();
    assert_eq!(
        (
            session.handle.as_str(),
            session.section,
            session.origin.as_str()
        ),
        ("", false, "")
    );
    store
        .add_hermes_bot(&BackendId::new("b1"), "researcher", None, 5)
        .unwrap();
    assert_eq!(
        store.hermes_bots(&BackendId::new("b1")).unwrap(),
        ["researcher"]
    );
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
    let copy = Connection::open_with_flags(
        dir.path().join("mosspit.db.before-v7"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(user_version(&copy).unwrap(), 7);
    let count = |sql: &str| -> i64 { copy.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(
        count("SELECT COUNT(*) FROM sqlite_master WHERE name = 'hermes_bots'"),
        0
    );
    assert_eq!(count("SELECT COUNT(*) FROM sessions"), 3);
}

#[test]
fn hermes_bots_are_kept_per_server_in_the_order_added() {
    let store = Store::open_in_memory().unwrap();
    store.save_backend(&backend("b1", "Home")).unwrap();
    store.save_backend(&backend("b2", "Work")).unwrap();
    let (b1, b2) = (BackendId::new("b1"), BackendId::new("b2"));
    store.add_hermes_bot(&b1, "writer", None, 2).unwrap();
    store.add_hermes_bot(&b1, "researcher", None, 1).unwrap();
    store
        .add_hermes_bot(&b1, "writer", Some("hermes/b1/writer"), 9)
        .unwrap();
    store.add_hermes_bot(&b2, "ops", None, 3).unwrap();
    assert!(matches!(
        store.add_hermes_bot(&BackendId::new("gone"), "x", None, 1),
        Err(StoreError::NotFound(_))
    ));

    assert_eq!(store.hermes_bots(&b1).unwrap(), ["researcher", "writer"]);
    // Adding one again sets its key and keeps its place.
    assert_eq!(
        store.hermes_bot_key(&b1, "writer").unwrap().as_deref(),
        Some("hermes/b1/writer")
    );
    assert_eq!(store.hermes_bot_key(&b1, "researcher").unwrap(), None);
    assert_eq!(store.hermes_bot_key(&b1, "missing").unwrap(), None);
    store.add_hermes_bot(&b1, "writer", None, 10).unwrap();
    assert_eq!(store.hermes_bot_key(&b1, "writer").unwrap(), None);
    store.remove_hermes_bot(&b1, "researcher").unwrap();
    assert_eq!(store.hermes_bots(&b1).unwrap(), ["writer"]);
    store.delete_backend(&b2).unwrap();
    assert!(store.hermes_bots(&b2).unwrap().is_empty());
}

#[test]
fn a_section_conversation_keeps_its_handle_and_origin() {
    let store = store_with_bot();
    let mut record = session("h1", "b1", 50);
    record.handle = "researcher".into();
    record.section = true;
    record.origin = "cli".into();
    record.remote_id = Some("api_1".into());
    store.save_session(&record).unwrap();
    assert_eq!(store.session(&sid("h1")).unwrap(), Some(record));

    let mut bot = bot("m1");
    bot.handle = "writer".into();
    store.save_bot(&bot).unwrap();
    assert_eq!(
        store.bot(&BotId::new("m1")).unwrap().unwrap().handle,
        "writer"
    );
}

#[test]
fn a_version_8_database_gains_schedules_and_leaves_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    {
        let conn = Connection::open(&path).unwrap();
        for sql in [SCHEMA_V5, SCHEMA_V6, SCHEMA_V7, SCHEMA_V8] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 8).unwrap();
    }

    let store = Store::open(&path).unwrap();
    // Every conversation from before is a bot's own.
    let session = store.session(&sid("s1")).unwrap().unwrap();
    assert_eq!(session.schedule, "");
    assert_eq!(store.conversations(&BotId::new("s1")).unwrap().len(), 1);
    assert!(store.schedules().unwrap().is_empty());
    store.save_schedule(&schedule_record("p1", "s1")).unwrap();
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
    let copy = Connection::open_with_flags(
        dir.path().join("mosspit.db.before-v8"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(user_version(&copy).unwrap(), 8);
    let count = |sql: &str| -> i64 { copy.query_row(sql, [], |row| row.get(0)).unwrap() };
    assert_eq!(
        count("SELECT COUNT(*) FROM sqlite_master WHERE name = 'schedules'"),
        0
    );
    assert_eq!(count("SELECT COUNT(*) FROM sessions"), 3);
}

#[test]
fn a_version_9_database_gains_notes_that_follow_the_default_and_leaves_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    {
        let conn = Connection::open(&path).unwrap();
        for sql in [SCHEMA_V5, SCHEMA_V6, SCHEMA_V7, SCHEMA_V8, SCHEMA_V9] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 9).unwrap();
    }

    let store = Store::open(&path).unwrap();
    let backend = store.backends().unwrap().remove(0);
    assert_eq!(backend.id, BackendId::new("b1"));
    assert!(backend.note_on, "a backend from before sends the note");
    assert_eq!(backend.note, None, "and follows the default");
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
    let copy = Connection::open_with_flags(
        dir.path().join("mosspit.db.before-v9"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(user_version(&copy).unwrap(), 9);
    let columns: i64 = copy
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('backends') WHERE name IN ('note', 'note_on')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(columns, 0);
}

#[test]
fn a_version_10_database_gives_its_bots_their_own_folder_and_reading_only_and_leaves_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    {
        let conn = Connection::open(&path).unwrap();
        for sql in [
            SCHEMA_V5, SCHEMA_V6, SCHEMA_V7, SCHEMA_V8, SCHEMA_V9, SCHEMA_V10,
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 10).unwrap();
    }

    let store = Store::open(&path).unwrap();
    let bots = store.bots().unwrap();
    assert!(!bots.is_empty());
    for bot in &bots {
        assert_eq!(bot.folder, "", "a bot from before has its own folder");
        assert_eq!(bot.access, "read", "and may only read");
        assert_eq!(bot.effort, "");
    }
    let mut changed = bots[0].clone();
    changed.folder = "/work/site".into();
    changed.access = "change".into();
    changed.effort = "high".into();
    store.save_bot(&changed).unwrap();
    assert_eq!(store.bot(&changed.id).unwrap(), Some(changed));
    drop(store);

    let copy = Connection::open_with_flags(
        dir.path().join("mosspit.db.before-v10"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(user_version(&copy).unwrap(), 10);
    let columns: i64 = copy
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('bots') WHERE name IN ('folder', 'access', 'effort')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(columns, 0);
}

#[test]
fn a_backends_note_and_its_switch_are_kept_and_survive_saving_the_backend() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let store = Store::open(&path).unwrap();
    let b1 = backend("b1", "Chat server");
    store.save_backend(&b1).unwrap();
    store.save_backend(&backend("b2", "Other")).unwrap();
    let notes = |store: &Store| -> Vec<(bool, Option<String>)> {
        store
            .backends()
            .unwrap()
            .into_iter()
            .map(|b| (b.note_on, b.note))
            .collect()
    };
    assert_eq!(notes(&store), [(true, None), (true, None)]);

    store
        .set_backend_note(&b1.id, false, Some("Mine."))
        .unwrap();
    // Saving the backend again, as an edit does, leaves its note alone.
    store
        .save_backend(&BackendRecord {
            label: "Chat server 2".into(),
            ..b1.clone()
        })
        .unwrap();
    drop(store);

    let store = Store::open(&path).unwrap();
    assert_eq!(
        notes(&store),
        [(false, Some("Mine.".to_owned())), (true, None)]
    );
    store.set_backend_note(&b1.id, true, None).unwrap();
    assert_eq!(notes(&store), [(true, None), (true, None)]);
    assert!(matches!(
        store.set_backend_note(&BackendId::new("nope"), true, None),
        Err(StoreError::NotFound(_))
    ));
}

fn schedule_record(id: &str, bot: &str) -> ScheduleRecord {
    ScheduleRecord {
        id: crate::ids::ScheduleId::new(id),
        bot: BotId::new(bot),
        name: "Morning build check".into(),
        message: "Check the build.".into(),
        repeat: crate::schedule::Repeat::Weekdays {
            at: crate::schedule::TimeOfDay { hour: 9, minute: 0 },
        },
        catch_up: crate::schedule::CatchUp::RunLate,
        paused: false,
        pause_reason: None,
        failures: 0,
        anchor_ms: 10,
        from_ms: 10,
        next_due_ms: Some(1_000),
        done: false,
        created_at_ms: 10,
        updated_at_ms: 10,
    }
}

fn run_at(due_ms: i64, kind: RunKind) -> NewRun {
    NewRun {
        due_ms,
        at_ms: due_ms + 5,
        kind,
        late: false,
        manual: false,
        reason: String::new(),
    }
}

#[test]
fn a_schedule_s_runs_are_recorded_with_its_next_due_time_and_kept_apart_from_the_bot_s_own() {
    let store = store_with_bot();
    let mut schedule = schedule_record("p1", "m1");
    store.save_schedule(&schedule).unwrap();
    assert_eq!(
        store.schedule(&schedule.id).unwrap(),
        Some(schedule.clone())
    );

    // The occurrence and the next due time are saved together.
    schedule.from_ms = 1_005;
    schedule.next_due_ms = Some(2_000);
    let run = store
        .add_run(&schedule, &run_at(1_000, RunKind::Claimed))
        .unwrap();
    assert_eq!(
        store.schedule(&schedule.id).unwrap(),
        Some(schedule.clone())
    );
    assert_eq!(store.claimed_runs().unwrap().len(), 1);

    let mut conversation = conversation("r1", "m1", 1_005);
    conversation.schedule = "p1".into();
    store.start_run(run, &conversation).unwrap();
    assert!(store.claimed_runs().unwrap().is_empty());
    let started = store.run(run).unwrap().unwrap();
    assert_eq!(
        (started.kind, started.session.clone()),
        (RunKind::Ran, Some(sid("r1")))
    );
    // A run never sent its message until its conversation has an event.
    assert_eq!(store.unsent_runs().unwrap(), std::slice::from_ref(&started));
    store
        .append_event(&sid("r1"), None, &text("Check the build."), 1_006)
        .unwrap();
    assert!(store.unsent_runs().unwrap().is_empty());

    // The run's conversation belongs to the bot but is not in its history.
    let ids: Vec<SessionId> = store
        .conversations(&BotId::new("m1"))
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(ids, [sid("c1")]);
    assert!(store.set_current(&BotId::new("m1"), &sid("r1")).is_err());
    assert_eq!(
        store.latest_run_session(&schedule.id).unwrap(),
        Some(sid("r1"))
    );

    let before = store
        .end_run(&sid("r1"), RunOutcome::Stuck, "It broke.")
        .unwrap()
        .unwrap();
    assert_eq!(before.outcome, None);
    let after = store.run_of(&sid("r1")).unwrap().unwrap();
    assert_eq!(
        (after.outcome, after.reason.as_str()),
        (Some(RunOutcome::Stuck), "It broke.")
    );
    store
        .add_run(&schedule, &run_at(2_000, RunKind::Skipped))
        .unwrap();
    let summary = store.run_summaries().unwrap().remove(&schedule.id).unwrap();
    assert_eq!(summary.count, 2);
    assert_eq!(summary.last_ran_ms, Some(1_005));
    assert_eq!(summary.latest_session, Some(sid("r1")));
    assert_eq!(summary.last.unwrap().kind, RunKind::Skipped);
    assert_eq!(
        store
            .runs(&schedule.id, 10)
            .unwrap()
            .iter()
            .map(|r| r.kind)
            .collect::<Vec<_>>(),
        [RunKind::Skipped, RunKind::Ran]
    );
    let mut awake = conversation.clone();
    awake.state = RunState::Error;
    store.save_session(&awake).unwrap();
    assert!(store.awake_runs().unwrap().is_empty());
    awake.state = RunState::Waiting;
    store.save_session(&awake).unwrap();
    assert_eq!(store.awake_runs().unwrap().len(), 1);

    // Deleting the schedule takes its runs and their conversations, and keeps their usage.
    store.record_usage(&usage("r1", "t1", 1_007, 40)).unwrap();
    store.delete_schedule(&schedule.id).unwrap();
    assert_eq!(store.schedule(&schedule.id).unwrap(), None);
    assert_eq!(store.session(&sid("r1")).unwrap(), None);
    assert!(store.runs(&schedule.id, 10).unwrap().is_empty());
    assert_eq!(store.usage_for_bot(&BotId::new("m1")).unwrap().len(), 1);
}

#[test]
fn deleting_a_bot_takes_its_schedules_and_their_runs() {
    let store = store_with_bot();
    let schedule = schedule_record("p1", "m1");
    store.save_schedule(&schedule).unwrap();
    let run = store
        .add_run(&schedule, &run_at(1_000, RunKind::Claimed))
        .unwrap();
    let mut conversation = conversation("r1", "m1", 1_005);
    conversation.schedule = "p1".into();
    store.start_run(run, &conversation).unwrap();
    assert!(matches!(
        store.save_schedule(&schedule_record("p2", "gone")),
        Err(StoreError::NotFound(_))
    ));

    let deleted = store.delete_bot(&BotId::new("m1")).unwrap();
    assert_eq!(deleted.len(), 2);
    assert!(store.schedules().unwrap().is_empty());
    assert_eq!(store.run(run).unwrap(), None);
    assert_eq!(store.session(&sid("r1")).unwrap(), None);
}

#[test]
fn deleting_a_bot_takes_the_runs_of_its_schedules_whichever_bot_made_them() {
    let store = store_with_bot();
    store
        .create_bot(&bot("m2"), &conversation("k1", "m2", 50))
        .unwrap();
    let mut schedule = schedule_record("p1", "m2");
    store.save_schedule(&schedule).unwrap();
    let run = store
        .add_run(&schedule, &run_at(1_000, RunKind::Claimed))
        .unwrap();
    let mut made = conversation("r1", "m2", 1_005);
    made.schedule = "p1".into();
    store.start_run(run, &made).unwrap();
    store.record_usage(&usage("r1", "t1", 1_007, 40)).unwrap();
    schedule.bot = BotId::new("m1");
    store.save_schedule(&schedule).unwrap();

    let deleted = store.delete_bot(&BotId::new("m1")).unwrap();
    let mut ids: Vec<&str> = deleted.iter().map(|session| session.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["c1", "r1"]);
    assert_eq!(store.session(&sid("r1")).unwrap(), None);
    assert!(store.session(&sid("k1")).unwrap().is_some());
    // The other bot still spent what its run cost.
    assert_eq!(
        store.usage_for_bot(&BotId::new("m2")).unwrap(),
        [usage("r1", "t1", 1_007, 40)]
    );
}

#[test]
fn a_schedule_is_changed_and_its_occurrence_recorded_in_one_step() {
    let store = store_with_bot();
    let schedule = schedule_record("p1", "m1");
    store.save_schedule(&schedule).unwrap();
    let id = schedule.id.clone();

    // Left as it was, nothing is written.
    let (kept, run) = store
        .update_schedule(&id, |record| {
            record.name = "Not saved".into();
            Change::Keep
        })
        .unwrap()
        .unwrap();
    assert_eq!((kept.name.as_str(), run), ("Not saved", None));
    assert_eq!(store.schedule(&id).unwrap(), Some(schedule.clone()));

    let (saved, run) = store
        .update_schedule(&id, |record| {
            record.next_due_ms = Some(2_000);
            Change::Record(run_at(1_000, RunKind::Missed))
        })
        .unwrap()
        .unwrap();
    assert_eq!(saved.next_due_ms, Some(2_000));
    assert_eq!(store.schedule(&id).unwrap(), Some(saved));
    let recorded = store.run(run.unwrap()).unwrap().unwrap();
    assert_eq!((recorded.kind, recorded.due_ms), (RunKind::Missed, 1_000));

    assert_eq!(
        store
            .update_schedule(&crate::ids::ScheduleId::new("gone"), |_| Change::Save)
            .unwrap(),
        None
    );
}

#[test]
fn only_one_holder_takes_a_data_folder_s_lock_until_it_lets_go() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db.lock");
    let held = ProfileLock::take(&path).unwrap();
    assert!(held.is_some());
    // A second copy opens the same file afresh and is refused while the first holds it.
    assert!(ProfileLock::take(&path).unwrap().is_none());
    drop(held);
    assert!(ProfileLock::take(&path).unwrap().is_some());
}

#[test]
fn a_version_11_database_keeps_codexs_given_path_as_allowed_and_leaves_a_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    {
        let conn = Connection::open(&path).unwrap();
        for sql in [
            SCHEMA_V5, SCHEMA_V6, SCHEMA_V7, SCHEMA_V8, SCHEMA_V9, SCHEMA_V10, SCHEMA_V11,
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute(
            "INSERT INTO backends (id, kind, label, base_url) VALUES
                ('cx', 'codex', 'ChatGPT', '/opt/codex/bin/codex'),
                ('cy', 'codex', 'Usual', '')",
            [],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 11).unwrap();
    }

    let store = Store::open(&path).unwrap();
    let backends = store.backends().unwrap();
    let given = backends.iter().find(|b| b.id.as_str() == "cx").unwrap();
    let command = given.command.as_ref().unwrap();
    assert_eq!(command.program(), Path::new("/opt/codex/bin/codex"));
    assert_eq!(command.args(), ["app-server"]);
    let usual = backends.iter().find(|b| b.id.as_str() == "cy").unwrap();
    assert_eq!(usual.command, None);
    assert!(backends.iter().all(|b| b.agent.is_empty()));
    let bot = store.bot(&BotId::new("s1")).unwrap().unwrap();
    assert!(bot.options.is_empty());
    drop(store);
    assert!(dir.path().join("mosspit.db.before-v11").exists());
}

#[test]
fn a_version_12_database_is_kept_as_a_copy_before_it_can_hold_a_move() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    {
        let conn = Connection::open(&path).unwrap();
        for sql in [
            SCHEMA_V5, SCHEMA_V6, SCHEMA_V7, SCHEMA_V8, SCHEMA_V9, SCHEMA_V10, SCHEMA_V11,
            SCHEMA_V12,
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 12).unwrap();
    }

    let store = Store::open(&path).unwrap();
    let session = store.sessions().unwrap()[0].id.clone();
    let moved = BackendEvent::Moved {
        to: "Claude Code with Haiku".into(),
        fresh: true,
    };
    store.append_event(&session, None, &moved, 5).unwrap();
    let events = store.events_after(&session, 0, usize::MAX).unwrap();
    assert_eq!(events.last().unwrap().event, moved);
    drop(store);

    let copy = Connection::open_with_flags(
        dir.path().join("mosspit.db.before-v12"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(user_version(&copy).unwrap(), 12);
    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
}

#[test]
fn a_version_13_database_gains_groups_with_every_bot_in_none() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    {
        let conn = Connection::open(&path).unwrap();
        for sql in [
            SCHEMA_V5, SCHEMA_V6, SCHEMA_V7, SCHEMA_V8, SCHEMA_V9, SCHEMA_V10, SCHEMA_V11,
            SCHEMA_V12, SCHEMA_V13,
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 13).unwrap();
    }

    let store = Store::open(&path).unwrap();
    let bots = store.bots().unwrap();
    assert_eq!(bots.len(), 2);
    assert!(bots.iter().all(|bot| bot.group.is_none()));
    assert!(store.groups().unwrap().is_empty());
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), known_version());
    let copy = Connection::open_with_flags(
        dir.path().join("mosspit.db.before-v13"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(user_version(&copy).unwrap(), 13);
}

#[test]
fn a_version_14_database_keeps_its_waiting_messages_and_can_hold_a_passed_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    version_4_database(&path);
    let session = {
        let conn = Connection::open(&path).unwrap();
        for sql in [
            SCHEMA_V5, SCHEMA_V6, SCHEMA_V7, SCHEMA_V8, SCHEMA_V9, SCHEMA_V10, SCHEMA_V11,
            SCHEMA_V12, SCHEMA_V13, SCHEMA_V14,
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 14).unwrap();
        let session: String = conn
            .query_row("SELECT id FROM sessions LIMIT 1", [], |row| row.get(0))
            .unwrap();
        conn.execute(
            "INSERT INTO waiting (session, text, stage, at_ms) VALUES (?1, 'Also', 'held', 3)",
            params![session],
        )
        .unwrap();
        SessionId::new(session)
    };

    let store = Store::open(&path).unwrap();
    let kept = store.waiting(&session).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].from, None);
    let from = Sender {
        bot: BotId::new("reed"),
        name: "Reed".into(),
        look: "Reed".into(),
        passes: 1,
        may_pass_to: vec![BotId::new("wren")],
        passed: Vec::new(),
    };
    store.add_passed(&session, "A poem", &from, 4).unwrap();
    let waiting = store.waiting(&session).unwrap();
    assert_eq!(waiting[1].text, "A poem");
    assert_eq!(waiting[1].stage, WaitingStage::Held);
    assert_eq!(waiting[1].from.as_ref(), Some(&from));
    let passed = BackendEvent::UserMessage {
        text: "A poem".into(),
        attachments: Vec::new(),
        from: Some(from),
    };
    store.append_event(&session, None, &passed, 5).unwrap();
    let events = store.events_after(&session, 0, usize::MAX).unwrap();
    assert_eq!(events.last().unwrap().event, passed);
    drop(store);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), 15);
    let copy = Connection::open_with_flags(
        dir.path().join("mosspit.db.before-v14"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    assert_eq!(user_version(&copy).unwrap(), 14);
}

#[test]
fn foreign_keys_are_on_for_the_connection() {
    let store = Store::open_in_memory().unwrap();
    let on: bool = store
        .conn()
        .pragma_query_value(None, "foreign_keys", |row| row.get(0))
        .unwrap();
    assert!(on);
}

fn group(id: &str, name: &str, at_ms: i64) -> GroupRecord {
    GroupRecord {
        id: GroupId::new(id),
        name: name.into(),
        created_at_ms: at_ms,
    }
}

fn group_ids(store: &Store) -> Vec<String> {
    store
        .groups()
        .unwrap()
        .into_iter()
        .map(|group| group.id.0)
        .collect()
}

#[test]
fn groups_come_back_in_the_order_they_were_made() {
    let store = Store::open_in_memory().unwrap();
    // Later times first, so the order can only come from the position.
    store.create_group(&group("g1", "Garden", 30)).unwrap();
    store.create_group(&group("g2", "Work", 20)).unwrap();
    store.create_group(&group("g3", "Home", 10)).unwrap();

    assert_eq!(group_ids(&store), ["g1", "g2", "g3"]);
    assert_eq!(store.groups().unwrap()[1], group("g2", "Work", 20));
}

#[test]
fn ordering_groups_puts_one_left_out_after_the_listed_ones() {
    let store = Store::open_in_memory().unwrap();
    for (id, at) in [("g1", 1), ("g2", 2), ("g3", 3), ("g4", 4)] {
        store.create_group(&group(id, id, at)).unwrap();
    }

    store
        .order_groups(&[GroupId::new("g3"), GroupId::new("g1"), GroupId::new("g4")])
        .unwrap();
    assert_eq!(group_ids(&store), ["g3", "g1", "g4", "g2"]);

    store
        .order_groups(&[GroupId::new("g2"), GroupId::new("nope"), GroupId::new("g2")])
        .unwrap();
    assert_eq!(group_ids(&store), ["g2", "g3", "g1", "g4"]);

    store.create_group(&group("g5", "g5", 5)).unwrap();
    assert_eq!(group_ids(&store), ["g2", "g3", "g1", "g4", "g5"]);
}

#[test]
fn renaming_or_deleting_a_missing_group_is_not_found() {
    let store = Store::open_in_memory().unwrap();
    let missing = GroupId::new("g1");
    assert!(matches!(
        store.rename_group(&missing, "Garden"),
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.delete_group(&missing),
        Err(StoreError::NotFound(_))
    ));

    store.create_group(&group("g1", "Garden", 1)).unwrap();
    store.rename_group(&missing, "Yard").unwrap();
    assert_eq!(store.groups().unwrap()[0].name, "Yard");
}

#[test]
fn deleting_a_group_keeps_its_bots_in_no_group() {
    let store = store_with_bot();
    store
        .create_bot(&bot("m2"), &conversation("c2", "m2", 100))
        .unwrap();
    store.create_group(&group("g1", "Garden", 1)).unwrap();
    store.create_group(&group("g2", "Work", 2)).unwrap();
    store
        .set_bot_group(&BotId::new("m1"), Some(&GroupId::new("g1")))
        .unwrap();
    store
        .set_bot_group(&BotId::new("m2"), Some(&GroupId::new("g2")))
        .unwrap();

    store.delete_group(&GroupId::new("g1")).unwrap();

    let m1 = store.bot(&BotId::new("m1")).unwrap().unwrap();
    assert_eq!(m1.group, None);
    assert_eq!(m1.current, Some(sid("c1")));
    let m2 = store.bot(&BotId::new("m2")).unwrap().unwrap();
    assert_eq!(m2.group, Some(GroupId::new("g2")));
    assert_eq!(group_ids(&store), ["g2"]);
}

#[test]
fn putting_a_missing_bot_or_in_a_missing_group_is_not_found() {
    let store = store_with_bot();
    store.create_group(&group("g1", "Garden", 1)).unwrap();

    assert!(matches!(
        store.set_bot_group(&BotId::new("nope"), Some(&GroupId::new("g1"))),
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.set_bot_group(&BotId::new("nope"), None),
        Err(StoreError::NotFound(_))
    ));
    assert!(matches!(
        store.set_bot_group(&BotId::new("m1"), Some(&GroupId::new("nope"))),
        Err(StoreError::NotFound(_))
    ));
    assert_eq!(store.bot(&BotId::new("m1")).unwrap().unwrap().group, None);

    store
        .set_bot_group(&BotId::new("m1"), Some(&GroupId::new("g1")))
        .unwrap();
    store.set_bot_group(&BotId::new("m1"), None).unwrap();
    assert_eq!(store.bot(&BotId::new("m1")).unwrap().unwrap().group, None);
}

#[test]
fn saving_a_bot_keeps_its_group() {
    let store = store_with_bot();
    store.create_group(&group("g1", "Garden", 1)).unwrap();
    store
        .set_bot_group(&BotId::new("m1"), Some(&GroupId::new("g1")))
        .unwrap();

    let mut stored = store.bot(&BotId::new("m1")).unwrap().unwrap();
    stored.name = "Moss".into();
    store.save_bot(&stored).unwrap();
    // A record read before the bot moved still leaves it where it is.
    stored.group = None;
    store.save_bot(&stored).unwrap();

    let saved = store.bot(&BotId::new("m1")).unwrap().unwrap();
    assert_eq!(saved.name, "Moss");
    assert_eq!(saved.group, Some(GroupId::new("g1")));
}

#[test]
fn a_new_bot_can_start_in_a_group() {
    let store = Store::open_in_memory().unwrap();
    store.save_backend(&backend("b1", "Local")).unwrap();
    store.create_group(&group("g1", "Garden", 1)).unwrap();
    let mut grouped = bot("m1");
    grouped.group = Some(GroupId::new("g1"));
    store
        .create_bot(&grouped, &conversation("c1", "m1", 100))
        .unwrap();
    assert_eq!(
        store.bot(&BotId::new("m1")).unwrap().unwrap().group,
        Some(GroupId::new("g1"))
    );

    let mut lost = bot("m2");
    lost.group = Some(GroupId::new("nope"));
    assert!(matches!(
        store.create_bot(&lost, &conversation("c2", "m2", 100)),
        Err(StoreError::NotFound(_))
    ));
}

/// The setting every event is written with: 1 is NORMAL and 2 is FULL.
fn sync_levels(store: &Store) -> Vec<(String, i64)> {
    let conn = store.conn();
    let mut stmt = conn
        .prepare("SELECT event, level FROM temp.noted ORDER BY rowid")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn sync_now(store: &Store) -> i64 {
    store
        .conn()
        .pragma_query_value(None, "synchronous", |row| row.get(0))
        .unwrap()
}

#[test]
fn only_streamed_pieces_are_written_without_waiting_for_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("mosspit.db")).unwrap();
    store.save_backend(&backend("b1", "Local")).unwrap();
    store.save_session(&session("s1", "b1", 100)).unwrap();
    store.open_turn(&sid("s1"), &TurnId::new("t1")).unwrap();
    store
        .conn()
        .execute_batch(
            "CREATE TEMP TABLE noted (event TEXT, level INTEGER);
             CREATE TEMP TRIGGER note AFTER INSERT ON main.events BEGIN
                INSERT INTO noted
                    SELECT json_extract(NEW.event, '$.type'), synchronous FROM pragma_synchronous;
             END;",
        )
        .unwrap();
    let progress = BackendEvent::ToolProgress {
        id: ToolCallId::new("call"),
        output: "line".to_owned(),
    };
    let reasoning = BackendEvent::Reasoning {
        delta: "hm".to_owned(),
    };
    let started = BackendEvent::ToolStarted {
        id: ToolCallId::new("call"),
        name: "shell".to_owned(),
        input: "ls".to_owned(),
    };
    let ended = BackendEvent::TurnEnded {
        reason: EndReason::Completed,
    };

    for event in [&text("a"), &reasoning, &progress, &started, &ended] {
        store.append_event(&sid("s1"), None, event, 1).unwrap();
        assert_eq!(sync_now(&store), 2);
    }
    for (cursor, event) in [(1, &text("b")), (2, &started)] {
        store
            .append_turn_event(&sid("s1"), event, 1, cursor)
            .unwrap();
        assert_eq!(sync_now(&store), 2);
    }

    let levels = sync_levels(&store);
    let levels: Vec<(&str, i64)> = levels.iter().map(|(e, l)| (e.as_str(), *l)).collect();
    assert_eq!(
        levels,
        [
            ("text", 1),
            ("reasoning", 1),
            ("tool_progress", 1),
            ("tool_started", 2),
            ("turn_ended", 2),
            ("text", 1),
            ("tool_started", 2),
        ]
    );
}

#[test]
fn a_piece_that_cannot_be_written_leaves_later_writes_waiting_for_the_disk() {
    let store = store_with_sessions();
    let lost = store.append_event(&sid("nope"), None, &text("a"), 1);
    assert!(matches!(lost, Err(StoreError::NotFound(_))));
    assert_eq!(sync_now(&store), 2);
}

#[test]
fn a_piece_that_cannot_be_written_leaves_its_turns_cursor_where_it_was() {
    let store = store_with_sessions();
    store.open_turn(&sid("s1"), &TurnId::new("t1")).unwrap();
    store
        .append_turn_event(&sid("s1"), &text("a"), 1, 4)
        .unwrap();
    store
        .conn()
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE UPDATE ON main.open_turns
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();

    assert!(
        store
            .append_turn_event(&sid("s1"), &text("b"), 1, 5)
            .is_err()
    );

    let open = store.open_turn_of(&sid("s1")).unwrap().unwrap();
    assert_eq!(open.cursor, Some(4));
    assert_eq!(store.events_after(&sid("s1"), 0, 10).unwrap().len(), 1);
    assert_eq!(sync_now(&store), 2);
}
