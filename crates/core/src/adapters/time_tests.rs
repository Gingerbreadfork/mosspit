//! A server that takes a call and never finishes answering can't hold it open.

use std::time::{Duration, Instant};

use futures_util::StreamExt;

use super::hermes::{HermesBackend, HermesConfig};
use super::openai::{OpenAiBackend, OpenAiConfig, START_WAIT_FACTOR};
use crate::backend::{Backend, BackendError, TurnRequest};
use crate::testkit::{FakeServer, Reply, Step};

const LIMIT: Duration = Duration::from_millis(300);
/// Long enough for the limit to pass, short enough that a call left waiting fails the test.
const DEADLINE: Duration = Duration::from_secs(3);

fn chat(server: &FakeServer) -> OpenAiBackend {
    OpenAiBackend::new(OpenAiConfig {
        base_url: format!("{}/v1", server.url()),
        api_key: None,
        default_model: Some("test-model".into()),
        connect_timeout: Duration::from_secs(2),
        call_timeout: LIMIT,
        idle_timeout: LIMIT,
    })
    .unwrap()
}

fn hermes(server: &FakeServer) -> HermesBackend {
    HermesBackend::new(HermesConfig {
        base_url: server.url(),
        api_key: None,
        connect_timeout: Duration::from_secs(2),
        call_timeout: LIMIT,
        idle_timeout: LIMIT,
        handle: None,
    })
    .unwrap()
}

/// Runs a call that must give up on its own after `limit`, and returns its error.
async fn gives_up<T>(
    limit: Duration,
    call: impl Future<Output = Result<T, BackendError>>,
) -> BackendError {
    let started = Instant::now();
    let result = tokio::time::timeout(DEADLINE, call)
        .await
        .expect("the call should end at its limit, not wait on the server");
    assert!(started.elapsed() >= limit, "ended before its limit");
    match result {
        Ok(_) => panic!("the call should fail"),
        Err(error) => error,
    }
}

#[tokio::test]
async fn a_chat_model_list_that_never_comes_times_out() {
    let server = FakeServer::start().await;
    server.enqueue(Reply::Hang);
    let error = gives_up(LIMIT, chat(&server).probe()).await;
    assert_eq!(error, BackendError::TimedOut);
}

#[tokio::test]
/// A reply may take several idle timeouts to start, while a local model loads.
async fn a_chat_reply_that_never_starts_times_out_after_its_longer_wait() {
    let server = FakeServer::start().await;
    server.enqueue(Reply::Hang);
    let wait = LIMIT * START_WAIT_FACTOR;
    let error = gives_up(wait, chat(&server).submit(TurnRequest::new("Hi"))).await;
    assert_eq!(error, BackendError::TimedOut);
}

#[tokio::test]
async fn a_hermes_session_list_that_never_comes_times_out() {
    let server = FakeServer::start().await;
    server.enqueue(Reply::Hang);
    let error = gives_up(LIMIT, hermes(&server).list_sessions(0, 50)).await;
    assert_eq!(error, BackendError::TimedOut);
}

#[tokio::test]
async fn a_closed_port_is_still_unreachable() {
    let port = FakeServer::closed_port().await;
    let backend = OpenAiBackend::new(OpenAiConfig {
        base_url: format!("http://127.0.0.1:{port}/v1"),
        api_key: None,
        default_model: None,
        connect_timeout: Duration::from_secs(2),
        call_timeout: LIMIT,
        idle_timeout: LIMIT,
    })
    .unwrap();
    let error = backend.probe().await.unwrap_err();
    assert_eq!(
        error,
        BackendError::Unreachable(format!("127.0.0.1:{port}"))
    );
}

#[tokio::test]
async fn a_hermes_list_that_stops_halfway_is_dropped() {
    let server = FakeServer::start().await;
    server.enqueue(Reply::Sse(vec![
        Step::Send(r#"{"data":["#.to_owned()),
        Step::Wait(Duration::from_secs(30)),
    ]));
    let error = gives_up(LIMIT, hermes(&server).list_sessions(0, 50)).await;
    assert_eq!(error, BackendError::Dropped);
}

/// The run exists by then, so the turn is handed back and ends as dropped, which can be resumed.
#[tokio::test]
async fn a_hermes_run_whose_events_never_start_is_dropped() {
    let server = FakeServer::start().await;
    server.enqueue(Reply::json(
        202,
        r#"{"run_id":"run_quiet","status":"started","replayed":false}"#,
    ));
    server.enqueue(Reply::Hang);
    let started = Instant::now();
    let turn = hermes(&server)
        .submit(TurnRequest::new("Hi"))
        .await
        .unwrap();
    let events: Vec<_> = tokio::time::timeout(DEADLINE, turn.events.collect())
        .await
        .expect("the events should end at their limit, not wait on the server");
    assert!(started.elapsed() >= LIMIT, "ended before its limit");
    assert_eq!(events.last().unwrap(), &Err(BackendError::Dropped));
}
