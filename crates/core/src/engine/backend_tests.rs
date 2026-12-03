//! Changing a backend after it is added: its name, address and key.

use super::tests::{Rig, at, done, reply, rig, stub, text};
use super::*;
use crate::testkit::FakeServer;

impl Rig {
    fn only_backend(&self) -> BackendView {
        self.engine.backends().unwrap().remove(0)
    }

    async fn change(
        &self,
        backend: &BackendId,
        label: &str,
        base_url: &str,
        key: Option<&str>,
        forget_key: bool,
    ) -> Result<BackendView, EngineError> {
        self.engine
            .update_backend(
                backend,
                BackendChange {
                    label: label.into(),
                    base_url: base_url.into(),
                    key: key.map(Secret::new),
                    forget_key,
                },
            )
            .await
    }

    fn stored_key(&self, backend: &BackendId) -> Option<String> {
        self.keys
            .get(&format!("backend/{backend}"))
            .unwrap()
            .map(|key| key.expose().to_owned())
    }

    /// Sends one message and waits for the reply the server was given.
    async fn one_turn(&self, server: &FakeServer, session: &SessionId, words: &str) {
        server.enqueue(reply(words, 1, 1));
        self.engine.send(session, "Go").await.unwrap();
        self.wait_for_text(session, &format!("Bot: {words}")).await;
    }
}

/// The authorisation header of each chat request the server took.
fn keys_sent(server: &FakeServer) -> Vec<Option<String>> {
    server
        .requests()
        .into_iter()
        .filter(|recorded| recorded.path.ends_with("/chat/completions"))
        .map(|recorded| recorded.header("authorization").map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn a_new_name_reaches_the_backend_and_its_bots() {
    let server = FakeServer::start().await;
    let rig = rig();
    rig.chat_bot(&server).await;
    let before = rig.only_backend();

    let changed = rig
        .change(&before.id, "  Moss  ", &before.base_url, None, false)
        .await
        .unwrap();

    assert_eq!(changed.label, "Moss");
    assert_eq!(changed.base_url, before.base_url);
    assert!(changed.has_key);
    assert_eq!(rig.stored_key(&before.id).as_deref(), Some("sk-test-key"));
    assert_eq!(rig.engine.bots().unwrap()[0].backend_label, "Moss");
    let told = lock(&rig.sink.updates).iter().any(
        |update| matches!(update, ViewUpdate::Backends { backends } if backends[0].label == "Moss"),
    );
    assert!(told);
}

#[tokio::test]
async fn an_empty_name_is_refused() {
    let server = FakeServer::start().await;
    let rig = rig();
    rig.chat_bot(&server).await;
    let backend = rig.only_backend();

    let refused = rig
        .change(&backend.id, "   ", &backend.base_url, None, false)
        .await
        .unwrap_err();

    assert_eq!(refused.to_string(), "Give the backend a name.");
    assert_eq!(rig.only_backend().label, "Fake");
}

#[tokio::test]
async fn the_next_turn_goes_to_the_new_address() {
    let old = FakeServer::start().await;
    let new = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&old).await;
    rig.one_turn(&old, &session, "From the old one").await;
    let backend = rig.only_backend();

    let address = format!("{}/v1", new.url());
    let changed = rig
        .change(&backend.id, "Fake", &format!(" {address} "), None, false)
        .await
        .unwrap();
    assert_eq!(changed.base_url, address);
    rig.one_turn(&new, &session, "From the new one").await;

    assert_eq!(keys_sent(&old).len(), 1);
    assert_eq!(keys_sent(&new), [Some("Bearer sk-test-key".to_owned())]);
}

#[tokio::test]
async fn a_new_key_replaces_the_stored_one() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    rig.one_turn(&server, &session, "Before").await;
    let backend = rig.only_backend();

    let changed = rig
        .change(
            &backend.id,
            "Fake",
            &backend.base_url,
            Some("sk-fresh"),
            false,
        )
        .await
        .unwrap();
    rig.one_turn(&server, &session, "After").await;

    assert!(changed.has_key);
    assert_eq!(rig.stored_key(&backend.id).as_deref(), Some("sk-fresh"));
    assert_eq!(
        keys_sent(&server),
        [
            Some("Bearer sk-test-key".to_owned()),
            Some("Bearer sk-fresh".to_owned())
        ]
    );
}

#[tokio::test]
async fn a_key_is_stored_for_a_backend_that_had_none() {
    let server = FakeServer::start().await;
    let rig = rig();
    let backend = rig
        .engine
        .add_backend(NewBackend {
            kind: BackendKind::OpenAi,
            label: "Open".into(),
            base_url: format!("{}/v1", server.url()),
            key: None,
            agent: String::new(),
        })
        .await
        .unwrap();
    assert!(!backend.has_key);

    let changed = rig
        .change(
            &backend.id,
            "Open",
            &backend.base_url,
            Some("sk-first"),
            false,
        )
        .await
        .unwrap();

    assert!(changed.has_key);
    assert_eq!(rig.stored_key(&backend.id).as_deref(), Some("sk-first"));
}

#[tokio::test]
async fn a_forgotten_key_is_deleted_and_no_longer_sent() {
    let server = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&server).await;
    let backend = rig.only_backend();

    let changed = rig
        .change(&backend.id, "Fake", &backend.base_url, None, true)
        .await
        .unwrap();
    rig.one_turn(&server, &session, "Open door").await;

    assert!(!changed.has_key);
    assert_eq!(rig.stored_key(&backend.id), None);
    assert_eq!(keys_sent(&server), [None]);
}

#[tokio::test]
async fn no_key_or_a_blank_one_keeps_the_stored_key() {
    let old = FakeServer::start().await;
    let new = FakeServer::start().await;
    let rig = rig();
    let session = rig.chat_bot(&old).await;
    let backend = rig.only_backend();

    rig.change(
        &backend.id,
        "Fake",
        &format!("{}/v1", new.url()),
        None,
        false,
    )
    .await
    .unwrap();
    let changed = rig
        .change(&backend.id, "Fake", &backend.base_url, Some("   "), false)
        .await
        .unwrap();
    rig.one_turn(&old, &session, "Kept").await;

    assert!(changed.has_key);
    assert_eq!(rig.stored_key(&backend.id).as_deref(), Some("sk-test-key"));
    assert_eq!(keys_sent(&old), [Some("Bearer sk-test-key".to_owned())]);
}

#[tokio::test]
async fn a_new_address_waits_until_the_turn_ends_but_a_new_name_does_not() {
    let (stub, feeds) = stub(1);
    let rig = rig();
    let session = rig.stub_bot(stub);
    rig.engine.send(&session, "Go").await.unwrap();
    feeds[0].send(at(0, text("Working"))).unwrap();
    rig.wait_for_text(&session, "Bot: Working").await;
    let backend = BackendId::new("stub");

    let refused = rig
        .change(&backend, "Stub", "http://elsewhere", None, false)
        .await
        .unwrap_err();
    assert!(matches!(refused, EngineError::Occupied(_)));
    assert_eq!(
        refused.to_string(),
        "Reed is working. Change this backend when it is done."
    );
    let refused = rig
        .change(&backend, "Stub", "http://stub", Some("sk-new"), false)
        .await;
    assert!(refused.is_err());
    assert_eq!(rig.stored_key(&backend), None);

    let renamed = rig
        .change(&backend, "Renamed", "http://elsewhere", None, false)
        .await;
    assert!(renamed.is_err());
    let renamed = rig
        .change(&backend, "Renamed", "http://stub", None, false)
        .await
        .unwrap();
    assert_eq!(renamed.label, "Renamed");
    assert_eq!(renamed.base_url, "http://stub");

    feeds[0].send(at(1, done())).unwrap();
    rig.wait_for(&session, RunState::Done).await;
    let moved = rig
        .change(&backend, "Renamed", "http://elsewhere", None, false)
        .await
        .unwrap();
    assert_eq!(moved.base_url, "http://elsewhere");
}
