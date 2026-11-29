//! Turn ids that never repeat, so usage kept by them is never replaced.

use std::time::Duration;

use super::openai::{OpenAiBackend, OpenAiConfig};
use crate::backend::{Backend, TurnRequest};
use crate::testkit::{FakeServer, Reply, Step};

fn chat(server: &FakeServer) -> OpenAiBackend {
    OpenAiBackend::new(OpenAiConfig {
        base_url: format!("{}/v1", server.url()),
        api_key: None,
        default_model: Some("test-model".into()),
        connect_timeout: Duration::from_secs(2),
        call_timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_secs(2),
    })
    .unwrap()
}

fn answer() -> Reply {
    Reply::Sse(vec![
        Step::data(r#"{"choices":[{"delta":{"content":"Hi"},"finish_reason":"stop"}]}"#),
        Step::done(),
    ])
}

#[tokio::test]
async fn two_chat_adapters_made_one_after_the_other_never_share_a_turn_id() {
    let server = FakeServer::start().await;
    server.enqueue(answer());
    server.enqueue(answer());
    let first = chat(&server)
        .submit(TurnRequest::new("Hello"))
        .await
        .unwrap();
    let second = chat(&server)
        .submit(TurnRequest::new("Hello"))
        .await
        .unwrap();
    assert_ne!(first.id, second.id);
    // Nothing in an id counts up from the start of the process, so a later launch can't
    // hand it out again.
    for id in [&first.id, &second.id] {
        let tail = id.as_str().trim_start_matches("openai-turn-");
        assert_eq!(tail.len(), 32, "{id}");
        assert!(tail.chars().all(|c| c.is_ascii_hexdigit()), "{id}");
    }
}
