//! Changing a backend after it is added: its name, address and key.

use std::collections::BTreeSet;

use super::tests::{Rig, at, done, reply, rig, rig_keyed, stub, text};
use super::*;
use crate::keys::MemoryKeys;
use crate::testkit::{FakeServer, Reply};

/// A key store that does something of the test's choosing in the middle of a call.
struct SlowKeys {
    keys: Arc<MemoryKeys>,
    /// Run once, inside the next call that reads or saves a key.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    names: Mutex<BTreeSet<String>>,
    keeps_deleted: AtomicBool,
}

impl SlowKeys {
    fn meanwhile(&self, act: impl FnOnce() + Send + 'static) {
        *lock(&self.meanwhile) = Some(Box::new(act));
    }

    fn act(&self) {
        let act = lock(&self.meanwhile).take();
        if let Some(act) = act {
            act();
        }
    }

    /// The names of every key held.
    fn names(&self) -> Vec<String> {
        lock(&self.names).iter().cloned().collect()
    }
}

impl KeyStore for SlowKeys {
    fn get(&self, name: &str) -> Result<Option<Secret>, KeyError> {
        self.act();
        self.keys.get(name)
    }

    fn set(&self, name: &str, key: &Secret) -> Result<(), KeyError> {
        self.act();
        lock(&self.names).insert(name.to_owned());
        self.keys.set(name, key)
    }

    fn delete(&self, name: &str) -> Result<(), KeyError> {
        if self.keeps_deleted.load(Ordering::SeqCst) {
            return Err(KeyError::Failed("locked".into()));
        }
        lock(&self.names).remove(name);
        self.keys.delete(name)
    }
}

fn no_sessions() -> Reply {
    Reply::json(200, r#"{"object":"list","data":[],"has_more":false}"#)
}

/// A rig whose key store is a `SlowKeys`.
fn slow_rig(store: Store) -> (Rig, Arc<SlowKeys>) {
    let keys = Arc::new(MemoryKeys::new());
    let slow = Arc::new(SlowKeys {
        keys: keys.clone(),
        meanwhile: Mutex::default(),
        names: Mutex::default(),
        keeps_deleted: AtomicBool::new(false),
    });
    let rig = rig_keyed(
        store,
        Duration::from_secs(2),
        Duration::from_millis(40),
        keys,
        slow.clone(),
    );
    (rig, slow)
}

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

    /// Adds a Hermes server with one bot of its own on its list, called researcher.
    async fn hermes_with_researcher(&self, server: &FakeServer) -> BackendId {
        let backend = self
            .engine
            .add_backend(NewBackend {
                kind: BackendKind::Hermes,
                label: "Moss".into(),
                base_url: server.url(),
                key: Some(Secret::new("sk-test-key")),
                agent: String::new(),
            })
            .await
            .unwrap()
            .id;
        self.engine
            .inner
            .store
            .add_hermes_bot(&backend, "researcher", None, 0)
            .unwrap();
        backend
    }

    /// The key the backend's record names.
    fn stored_key(&self, backend: &BackendId) -> Option<String> {
        let name = self.engine.backend_record(backend).unwrap().key_ref?;
        let key = self.keys.get(&name).unwrap();
        key.map(|key| key.expose().to_owned())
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

#[tokio::test]
async fn a_replaced_key_leaves_nothing_of_the_old_one() {
    let server = FakeServer::start().await;
    let (rig, keys) = slow_rig(Store::open_in_memory().unwrap());
    rig.chat_bot(&server).await;
    let backend = rig.only_backend();
    let before = keys.names();

    for key in ["sk-second", "sk-third"] {
        rig.change(&backend.id, "Fake", &backend.base_url, Some(key), false)
            .await
            .unwrap();
        assert_eq!(rig.stored_key(&backend.id).as_deref(), Some(key));
        assert_eq!(keys.names().len(), 1);
        assert_ne!(keys.names(), before);
    }

    // The change was made, so an old key that can't be deleted doesn't undo it.
    keys.keeps_deleted.store(true, Ordering::SeqCst);
    rig.change(
        &backend.id,
        "Fake",
        &backend.base_url,
        Some("sk-fourth"),
        false,
    )
    .await
    .unwrap();
    assert_eq!(rig.stored_key(&backend.id).as_deref(), Some("sk-fourth"));

    keys.keeps_deleted.store(false, Ordering::SeqCst);
    let bot = rig.engine.bots().unwrap().remove(0);
    rig.engine.delete_bot(&bot.id).await.unwrap();
    let last = rig.engine.backend_record(&backend.id).unwrap().key_ref;
    rig.engine.remove_backend(&backend.id).await.unwrap();
    assert!(!keys.names().contains(&last.unwrap()));
}

#[tokio::test]
async fn a_change_refused_after_its_key_was_saved_keeps_the_old_key() {
    let server = FakeServer::start().await;
    let (rig, keys) = slow_rig(Store::open_in_memory().unwrap());
    let session = rig.chat_bot(&server).await;
    let backend = rig.only_backend();
    let before = keys.names();
    // A turn starts while the key store is busy with the new key.
    server.enqueue(Reply::Hang);
    let engine = rig.engine.clone();
    let sent = session.clone();
    keys.meanwhile(move || {
        tokio::runtime::Handle::current()
            .block_on(engine.send(&sent, "Go"))
            .unwrap();
    });

    let refused = rig
        .change(
            &backend.id,
            "Fake",
            "http://elsewhere",
            Some("sk-new"),
            false,
        )
        .await
        .unwrap_err();

    assert!(matches!(refused, EngineError::Occupied(_)));
    assert_eq!(rig.only_backend().base_url, backend.base_url);
    assert_eq!(rig.stored_key(&backend.id).as_deref(), Some("sk-test-key"));
    assert_eq!(keys.names(), before);
}

#[tokio::test]
async fn a_change_that_cannot_be_stored_keeps_the_old_key() {
    let server = FakeServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mosspit.db");
    let (rig, keys) = slow_rig(Store::open(&path).unwrap());
    let session = rig.chat_bot(&server).await;
    let backend = rig.only_backend();
    let before = keys.names();
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE UPDATE ON backends
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .unwrap();

    let failed = rig
        .change(
            &backend.id,
            "Fake",
            "http://elsewhere",
            Some("sk-new"),
            false,
        )
        .await;

    assert!(matches!(failed, Err(EngineError::Store(_))));
    assert_eq!(rig.stored_key(&backend.id).as_deref(), Some("sk-test-key"));
    assert_eq!(keys.names(), before);
    rig.one_turn(&server, &session, "Still here").await;
}

#[tokio::test]
async fn two_changes_at_once_never_lose_the_key() {
    let server = FakeServer::start().await;
    let (rig, keys) = slow_rig(Store::open_in_memory().unwrap());
    rig.chat_bot(&server).await;
    let backend = rig.only_backend();
    let address = "http://elsewhere";
    // The key is replaced while a change of address alone reads the one there was.
    let engine = rig.engine.clone();
    let id = backend.id.clone();
    let (tell, told) = tokio::sync::oneshot::channel();
    keys.meanwhile(move || {
        tokio::runtime::Handle::current().spawn(async move {
            let change = BackendChange {
                label: "Fake".into(),
                base_url: address.into(),
                key: Some(Secret::new("sk-new")),
                forget_key: false,
            };
            let _ = tell.send(engine.update_backend(&id, change).await);
        });
        std::thread::sleep(Duration::from_millis(200));
    });

    rig.change(&backend.id, "Fake", address, None, false)
        .await
        .unwrap();
    told.await.unwrap().unwrap();

    assert_eq!(rig.only_backend().base_url, address);
    assert_eq!(rig.stored_key(&backend.id).as_deref(), Some("sk-new"));
    assert_eq!(keys.names().len(), 1);
}

#[tokio::test]
async fn an_adapter_built_while_the_address_changed_is_not_kept() {
    let old = FakeServer::start().await;
    let new = FakeServer::start().await;
    let (rig, keys) = slow_rig(Store::open_in_memory().unwrap());
    let backend = rig.hermes_with_researcher(&old).await;
    // The address changes while the key for the bot's adapter is being read.
    let engine = rig.engine.clone();
    let (id, address) = (backend.clone(), new.url());
    keys.meanwhile(move || {
        let change = BackendChange {
            label: "Moss".into(),
            base_url: address,
            key: None,
            forget_key: false,
        };
        tokio::runtime::Handle::current()
            .block_on(engine.update_backend(&id, change))
            .unwrap();
    });
    for server in [&old, &new] {
        server.enqueue(no_sessions());
        server.enqueue(no_sessions());
    }

    for _ in 0..2 {
        rig.engine
            .hermes_list(&backend, "researcher")
            .await
            .unwrap();
    }

    assert_eq!(new.requests().len(), 2);
    assert!(old.requests().is_empty());
}

#[tokio::test]
async fn an_adapter_built_while_a_hermes_bots_key_changed_is_not_kept() {
    let server = FakeServer::start().await;
    let (rig, keys) = slow_rig(Store::open_in_memory().unwrap());
    let backend = rig.hermes_with_researcher(&server).await;
    server.enqueue(Reply::json(200, r#"{"status":"ok"}"#));
    for _ in 0..3 {
        server.enqueue(no_sessions());
    }
    // The bot is given a key of its own while the server's is being read for its adapter.
    let engine = rig.engine.clone();
    let id = backend.clone();
    keys.meanwhile(move || {
        let key = Some(Secret::new("sk-own"));
        tokio::runtime::Handle::current()
            .block_on(engine.hermes_add_bot(&id, "researcher", key))
            .unwrap();
    });

    for _ in 0..2 {
        rig.engine
            .hermes_list(&backend, "researcher")
            .await
            .unwrap();
    }

    let keys_sent: Vec<_> = server
        .requests()
        .iter()
        .filter(|request| request.path.contains("/api/sessions"))
        .map(|request| request.header("authorization").map(str::to_owned))
        .collect();
    assert_eq!(keys_sent, vec![Some("Bearer sk-own".to_owned()); 3]);
}

#[tokio::test]
async fn a_stop_pressed_while_the_key_is_read_does_not_wait_for_an_answer() {
    let server = FakeServer::start().await;
    let (rig, keys) = slow_rig(Store::open_in_memory().unwrap());
    let session = rig.chat_bot(&server).await;
    lock(&rig.engine.inner.backends).clear();
    server.enqueue(Reply::Hang);
    // The key arrives well after the stop has gone unconfirmed.
    keys.meanwhile(|| std::thread::sleep(Duration::from_millis(600)));

    let engine = rig.engine.clone();
    let sent = session.clone();
    let sending = tokio::spawn(async move { engine.send(&sent, "Go").await });
    rig.wait_for(&session, RunState::Thinking).await;
    rig.engine.stop(&session).await.unwrap();
    rig.wait_for(&session, RunState::StopUnconfirmed).await;
    sending.await.unwrap().unwrap();

    rig.wait_for(&session, RunState::Idle).await;
    assert_eq!(rig.texts(&session)[0], "You: Go");
}
