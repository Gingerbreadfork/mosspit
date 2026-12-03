//! Checks the JSON the UI receives against the names and tags in the generated TypeScript types.

use mosspit_core::attachment::{Attachment, AttachmentKind};
use mosspit_core::backend::Answer;
use mosspit_core::event::RequestKind;
use mosspit_core::ids::{AttachmentId, BackendId, BotId, GroupId, RequestId, SessionId};
use mosspit_core::run_state::RunState;
use mosspit_core::store::Density;
use mosspit_core::thread::{
    Author, LastTurn, RequestView, SenderView, ThreadItem, ThreadPatch, WaitingState, WaitingView,
};
use mosspit_core::view::{BotView, ConversationView, GroupView, PendingView, ViewUpdate};

#[test]
fn thread_update_uses_the_type_kind_and_op_tags() {
    let update = ViewUpdate::Thread {
        session: SessionId::new("s1"),
        seq: 3,
        patches: vec![
            ThreadPatch::Push {
                item: ThreadItem::Message {
                    id: "3".into(),
                    author: Author::Bot,
                    at_ms: 1_700_000_000_000,
                    text: "Hello".into(),
                    reasoning: String::new(),
                    attachments: Vec::new(),
                    from: None,
                },
            },
            ThreadPatch::AppendText {
                id: "3".into(),
                delta: " there".into(),
            },
            ThreadPatch::Request {
                request: Some(RequestView {
                    id: RequestId::new("r1"),
                    kind: RequestKind::Approval,
                    summary: "Run a command".into(),
                    command: None,
                    choices: Vec::new(),
                    at_ms: 1_700_000_000_500,
                    flagged: true,
                }),
            },
        ],
    };
    let json = serde_json::to_value(&update).unwrap();

    assert_eq!(json["type"], "thread");
    assert_eq!(json["session"], "s1");
    let patches = &json["patches"];
    assert_eq!(patches[0]["op"], "push");
    assert_eq!(patches[0]["item"]["kind"], "message");
    assert_eq!(patches[0]["item"]["author"], "bot");
    assert!(patches[0]["item"]["at_ms"].is_i64());
    assert_eq!(patches[1]["op"], "append_text");
    assert_eq!(patches[1]["delta"], " there");
    assert_eq!(patches[2]["op"], "request");
    assert_eq!(patches[2]["request"]["kind"], "approval");
    assert_eq!(patches[2]["request"]["flagged"], true);
    assert!(patches[2]["request"]["command"].is_null());
}

#[test]
fn taking_back_and_the_last_turn_use_their_op_tags() {
    let patches = vec![
        ThreadPatch::Truncate { id: "4".into() },
        ThreadPatch::LastTurn {
            last_turn: LastTurn {
                try_again: true,
                edit: false,
                tools: 2,
                start: Some(4),
            },
        },
    ];
    let json = serde_json::to_value(&patches).unwrap();

    assert_eq!(json[0], serde_json::json!({ "op": "truncate", "id": "4" }));
    assert_eq!(
        json[1],
        serde_json::json!({
            "op": "last_turn",
            "last_turn": { "try_again": true, "edit": false, "tools": 2, "start": 4 },
        })
    );
}

#[test]
fn bot_view_uses_snake_case_fields_and_values() {
    let bot = BotView {
        id: BotId::new("bot1"),
        conversation: SessionId::new("s1"),
        conversations: 3,
        name: "Fern".into(),
        title: String::new(),
        state: RunState::StopUnconfirmed,
        state_since_ms: 42,
        detail: None,
        stopping: true,
        density: Density::Desk,
        backend: BackendId::new("b1"),
        backend_label: "Devbox".into(),
        model: Some("qwen3".into()),
        role: "Reviews code".into(),
        group: Some(GroupId::new("group-1")),
        look: "Fern".into(),
        steers: true,
        strained: false,
        worked: 0,
        codex: None,
        handle: "researcher".into(),
        agent: None,
        effort: String::new(),
        unmovable: None,
    };
    let json = serde_json::to_value(&bot).unwrap();

    assert_eq!(json["id"], "bot1");
    assert_eq!(json["conversation"], "s1");
    assert_eq!(json["conversations"], 3);
    assert_eq!(json["state"], "stop_unconfirmed");
    assert_eq!(json["state_since_ms"], 42);
    assert_eq!(json["density"], "desk");
    assert_eq!(json["backend"], "b1");
    assert_eq!(json["handle"], "researcher");
    assert_eq!(json["backend_label"], "Devbox");
    assert!(json["detail"].is_null());
    assert_eq!(json["role"], "Reviews code");
    assert_eq!(json["look"], "Fern");
    assert_eq!(json["steers"], true);
    assert_eq!(json["group"], "group-1");

    let ungrouped = BotView { group: None, ..bot };
    assert!(serde_json::to_value(&ungrouped).unwrap()["group"].is_null());
}

#[test]
fn groups_update_uses_its_type_tag() {
    let update = ViewUpdate::Groups {
        groups: vec![GroupView {
            id: GroupId::new("group-1"),
            name: "Garden".into(),
        }],
    };
    let json = serde_json::to_value(&update).unwrap();
    assert_eq!(json["type"], "groups");
    assert_eq!(json["groups"][0]["id"], "group-1");
    assert_eq!(json["groups"][0]["name"], "Garden");
}

#[test]
fn waiting_messages_and_returned_text_use_their_tags() {
    let waiting = vec![WaitingView {
        id: "7".into(),
        text: "Also check the tests".into(),
        attachments: Vec::new(),
        at_ms: 5,
        state: WaitingState::Held,
        from: None,
    }];
    let update = ViewUpdate::Waiting {
        session: SessionId::new("s1"),
        waiting: waiting.clone(),
        rev: 3,
    };
    let json = serde_json::to_value(&update).unwrap();
    assert_eq!(json["type"], "waiting");
    assert_eq!(json["rev"], 3);
    assert_eq!(json["waiting"][0]["state"], "held");
    assert_eq!(json["waiting"][0]["id"], "7");

    let patch = serde_json::to_value(ThreadPatch::Waiting { waiting, rev: 4 }).unwrap();
    assert_eq!(patch["op"], "waiting");
    assert_eq!(patch["waiting"][0]["text"], "Also check the tests");
    assert!(patch["waiting"][0]["from"].is_null());

    let returned = ViewUpdate::Returned {
        session: SessionId::new("s1"),
        text: "Also check the tests".into(),
        attachments: Vec::new(),
    };
    let json = serde_json::to_value(&returned).unwrap();
    assert_eq!(json["type"], "returned");
    assert_eq!(json["text"], "Also check the tests");
}

#[test]
fn attachments_use_snake_case_fields_and_kinds() {
    let attachment = Attachment {
        id: AttachmentId::new("a1"),
        kind: AttachmentKind::Image,
        name: "shot.png".into(),
        media_type: "image/png".into(),
        size: 1234,
        width: Some(800),
        height: Some(600),
    };
    let json = serde_json::to_value(&attachment).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "id": "a1",
            "kind": "image",
            "name": "shot.png",
            "media_type": "image/png",
            "size": 1234,
            "width": 800,
            "height": 600,
        })
    );
    let text = Attachment {
        kind: AttachmentKind::Text,
        width: None,
        height: None,
        ..attachment
    };
    let json = serde_json::to_value(&text).unwrap();
    assert_eq!(json["kind"], "text");
    assert!(json["width"].is_null());
}

#[test]
fn conversation_view_uses_snake_case_fields_and_values() {
    let conversation = ConversationView {
        id: SessionId::new("s2"),
        title: "Review the parser".into(),
        created_at_ms: 10,
        updated_at_ms: 20,
        state: RunState::Waiting,
        current: true,
    };
    let json = serde_json::to_value(&conversation).unwrap();

    assert_eq!(
        json,
        serde_json::json!({
            "id": "s2",
            "title": "Review the parser",
            "created_at_ms": 10,
            "updated_at_ms": 20,
            "state": "waiting",
            "current": true,
        })
    );
}

#[test]
fn pending_view_names_the_conversation_and_the_bot() {
    let pending = PendingView {
        session: SessionId::new("s2"),
        bot: BotId::new("bot1"),
        bot_name: "Fern".into(),
        request: RequestView {
            id: RequestId::new("r1"),
            kind: RequestKind::Question,
            summary: "Which branch?".into(),
            command: None,
            choices: vec!["main".into()],
            at_ms: 5,
            flagged: false,
        },
    };
    let json = serde_json::to_value(&ViewUpdate::Pending {
        requests: vec![pending],
    })
    .unwrap();

    assert_eq!(json["type"], "pending");
    let entry = &json["requests"][0];
    assert_eq!(entry["session"], "s2");
    assert_eq!(entry["bot"], "bot1");
    assert_eq!(entry["bot_name"], "Fern");
    assert_eq!(entry["request"]["kind"], "question");
}

#[test]
fn answer_uses_a_type_tag() {
    let json = serde_json::to_value(Answer::AllowOnce).unwrap();
    assert_eq!(json, serde_json::json!({ "type": "allow_once" }));
}

fn reed() -> SenderView {
    SenderView {
        bot: BotId::new("reed"),
        name: "Reed".into(),
        look: "reed-face".into(),
    }
}

#[test]
fn a_message_from_another_bot_and_a_pass_use_their_fields_and_kinds() {
    let items = vec![
        ThreadItem::Message {
            id: "1".into(),
            author: Author::You,
            at_ms: 5,
            text: "A poem".into(),
            reasoning: String::new(),
            attachments: Vec::new(),
            from: Some(reed()),
        },
        ThreadItem::Passed {
            id: "4".into(),
            at_ms: 9,
            to: reed(),
            held: true,
        },
    ];
    let json = serde_json::to_value(&items).unwrap();

    assert_eq!(json[0]["kind"], "message");
    assert_eq!(json[0]["author"], "you");
    assert_eq!(
        json[0]["from"],
        serde_json::json!({ "bot": "reed", "name": "Reed", "look": "reed-face" })
    );
    assert_eq!(
        json[1],
        serde_json::json!({
            "kind": "passed",
            "id": "4",
            "at_ms": 9,
            "to": { "bot": "reed", "name": "Reed", "look": "reed-face" },
            "held": true,
        })
    );
}

#[test]
fn a_waiting_message_from_another_bot_names_it() {
    let waiting = WaitingView {
        id: "8".into(),
        text: "A poem".into(),
        attachments: Vec::new(),
        at_ms: 6,
        state: WaitingState::Held,
        from: Some(reed()),
    };
    let json = serde_json::to_value(&waiting).unwrap();
    assert_eq!(json["from"]["name"], "Reed");
    assert_eq!(json["from"]["bot"], "reed");
    assert_eq!(json["from"]["look"], "reed-face");
    assert_eq!(json["state"], "held");
}
