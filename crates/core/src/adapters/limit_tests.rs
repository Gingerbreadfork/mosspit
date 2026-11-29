//! A server can't make the app hold an unbounded reply in memory.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::json;

use super::hermes::{HermesBackend, HermesConfig, MAX_TRANSCRIPT_PAGES};
use super::http::{MAX_LINE_BYTES, MAX_REPLY_BYTES, Unread, capped};
use super::openai::{OpenAiBackend, OpenAiConfig};
use crate::backend::{Backend, BackendError, TurnRequest};
use crate::testkit::{FakeServer, Reply, Step};

fn chat(server: &FakeServer) -> OpenAiBackend {
    OpenAiBackend::new(OpenAiConfig {
        base_url: format!("{}/v1", server.url()),
        api_key: None,
        default_model: Some("test-model".into()),
        connect_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(5),
    })
    .unwrap()
}

fn hermes(server: &FakeServer) -> HermesBackend {
    HermesBackend::new(HermesConfig {
        base_url: server.url(),
        api_key: None,
        connect_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(5),
        handle: None,
    })
    .unwrap()
}

/// One line that never ends, sent a megabyte at a time until it passes the limit.
fn endless_line() -> Vec<Step> {
    let mut steps = vec![Step::Send("data: ".to_owned())];
    let chunk = "x".repeat(1_000_000);
    for _ in 0..=MAX_LINE_BYTES / chunk.len() {
        steps.push(Step::Send(chunk.clone()));
    }
    steps.push(Step::Wait(Duration::from_secs(30)));
    steps
}

#[tokio::test]
async fn a_model_list_larger_than_the_limit_is_refused() {
    let server = FakeServer::start().await;
    let padding = " ".repeat(MAX_REPLY_BYTES);
    server.enqueue(Reply::json(200, format!(r#"{{"data":[]{padding}}}"#)));

    let error = chat(&server).probe().await.unwrap_err();
    assert!(matches!(error, BackendError::Protocol(_)), "{error:?}");
}

#[tokio::test]
async fn a_chat_stream_line_that_never_ends_is_cut_off() {
    let server = FakeServer::start().await;
    server.enqueue(Reply::Sse(endless_line()));

    let turn = chat(&server).submit(TurnRequest::new("Hi")).await.unwrap();
    let events: Vec<_> = tokio::time::timeout(Duration::from_secs(10), turn.events.collect())
        .await
        .expect("the stream should end at the limit, not wait on the server");
    let last = events.last().unwrap();
    assert!(matches!(last, Err(BackendError::Protocol(_))), "{last:?}");
}

#[tokio::test]
async fn a_hermes_run_event_that_never_ends_is_cut_off() {
    let server = FakeServer::start().await;
    server.enqueue(Reply::json(
        202,
        json!({ "run_id": "run_big", "status": "started", "replayed": false }).to_string(),
    ));
    server.enqueue(Reply::Sse(endless_line()));

    let turn = hermes(&server)
        .submit(TurnRequest::new("Hi"))
        .await
        .unwrap();
    let events: Vec<_> = tokio::time::timeout(Duration::from_secs(10), turn.events.collect())
        .await
        .expect("the stream should end at the limit, not wait on the server");
    let last = events.last().unwrap();
    assert!(matches!(last, Err(BackendError::Protocol(_))), "{last:?}");
}

#[tokio::test]
async fn a_transcript_whose_pages_never_end_stops_at_the_page_limit() {
    let server = FakeServer::start().await;
    let full_page = json!({ "data": vec![json!({}); 500] }).to_string();
    for _ in 0..=MAX_TRANSCRIPT_PAGES {
        server.enqueue(Reply::json(200, full_page.clone()));
    }

    let error = hermes(&server).transcript("s1").await.unwrap_err();
    assert!(matches!(error, BackendError::Protocol(_)), "{error:?}");
    assert_eq!(server.requests().len(), MAX_TRANSCRIPT_PAGES);
}

/// Feeds chunks through `capped` and returns how many came out and whether it cut them short.
async fn through_cap(chunks: Vec<Vec<u8>>, events: bool) -> (usize, bool) {
    let unread = Arc::new(Unread::default());
    let stream = futures_util::stream::iter(chunks.into_iter().map(Ok::<_, Infallible>));
    let mut stream = Box::pin(capped(stream, unread.clone()));
    let mut passed = 0;
    while stream.next().await.is_some() {
        passed += 1;
        if events {
            unread.event();
        }
    }
    (passed, unread.cut_short())
}

#[tokio::test]
async fn short_lines_pass_however_many_there_are() {
    let chunk = b"data: x\n\n".repeat(MAX_LINE_BYTES / 9);
    let chunks = vec![chunk; MAX_REPLY_BYTES / MAX_LINE_BYTES + 2];
    let count = chunks.len();
    assert_eq!(through_cap(chunks, true).await, (count, false));
}

#[tokio::test]
async fn a_line_is_cut_once_it_passes_its_limit() {
    let half = vec![b'x'; MAX_LINE_BYTES / 2 + 1];
    let chunks = vec![b"data: ".to_vec(), half.clone(), half.clone(), half];
    assert_eq!(through_cap(chunks, true).await, (2, true));
}

#[tokio::test]
async fn an_event_of_short_lines_is_cut_once_it_passes_its_limit() {
    let chunk = b"data: x\n".repeat(MAX_LINE_BYTES / 8);
    let chunks = vec![chunk; MAX_REPLY_BYTES / MAX_LINE_BYTES + 2];
    let (passed, cut) = through_cap(chunks, false).await;
    assert!(cut);
    assert_eq!(passed, MAX_REPLY_BYTES / MAX_LINE_BYTES);
}
