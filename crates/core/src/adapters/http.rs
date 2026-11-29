//! HTTP helpers shared by the adapters.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::{Stream, StreamExt};
use reqwest::header::{CONTENT_TYPE, RETRY_AFTER};
use serde_json::Value;

use crate::backend::{BackendError, Secret};

/// Sends a request and turns a failed or non-2xx reply into an error.
pub(super) async fn send(
    builder: reqwest::RequestBuilder,
    key: Option<&Secret>,
) -> Result<reqwest::Response, BackendError> {
    let response = builder.send().await.map_err(|e| send_error(&e))?;
    let status = response.status();
    if status.is_success() {
        if is_web_page(&response) {
            return Err(BackendError::NotABackend);
        }
        return Ok(response);
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(BackendError::Unauthorized);
    }
    let retry_after = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map(Duration::from_secs);
    let body = read_body(response, MAX_ERROR_BYTES)
        .await
        .map(|body| String::from_utf8_lossy(&body).into_owned())
        .unwrap_or_default();
    Err(BackendError::Status {
        code: status.as_u16(),
        message: redact(key, status_message(&body)),
        retry_after,
    })
}

/// The most of one reply that is read, and of one event in a streamed reply.
pub(super) const MAX_REPLY_BYTES: usize = 32_000_000;
/// The most of one line in a streamed reply.
pub(super) const MAX_LINE_BYTES: usize = 4_000_000;
/// The most of an error reply that is read for its message.
const MAX_ERROR_BYTES: usize = 64_000;

pub(super) fn reply_too_large() -> BackendError {
    BackendError::Protocol("the reply is larger than Mosspit reads".to_owned())
}

/// Reads a reply's body, failing once it passes `limit` bytes.
pub(super) async fn read_body(
    mut response: reqwest::Response,
    limit: usize,
) -> Result<Vec<u8>, BackendError> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| BackendError::Dropped)? {
        if body.len() + chunk.len() > limit {
            return Err(reply_too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// What a streamed reply has sent since its last whole event, and whether it was cut short.
#[derive(Debug, Default)]
pub(super) struct Unread {
    bytes: AtomicUsize,
    cut: AtomicBool,
}

impl Unread {
    /// The reader calls this at each whole event.
    pub(super) fn event(&self) {
        self.bytes.store(0, Ordering::Relaxed);
    }

    pub(super) fn cut_short(&self) -> bool {
        self.cut.load(Ordering::Relaxed)
    }
}

/// Ends a streamed reply once one line passes `MAX_LINE_BYTES` or one event passes
/// `MAX_REPLY_BYTES`. The stream parser holds both in memory and reads a line again with
/// every chunk until it ends.
pub(super) fn capped<S, B, E>(stream: S, unread: Arc<Unread>) -> impl Stream<Item = Result<B, E>>
where
    S: Stream<Item = Result<B, E>>,
    B: AsRef<[u8]>,
{
    let mut line = 0;
    stream.take_while(move |item| {
        let bytes = item.as_ref().map_or(&[][..], AsRef::as_ref);
        line = match bytes.iter().rposition(|&b| b == b'\n' || b == b'\r') {
            Some(end) => bytes.len() - end - 1,
            None => line + bytes.len(),
        };
        let event = unread.bytes.fetch_add(bytes.len(), Ordering::Relaxed) + bytes.len();
        let fits = line <= MAX_LINE_BYTES && event <= MAX_REPLY_BYTES;
        if !fits {
            unread.cut.store(true, Ordering::Relaxed);
        }
        std::future::ready(fits)
    })
}

/// Sends a request whose reply is a stream, failing as timed out when the reply hasn't
/// started within `wait`. The stream itself has no time limit.
pub(super) async fn open_stream(
    builder: reqwest::RequestBuilder,
    key: Option<&Secret>,
    wait: Duration,
) -> Result<reqwest::Response, BackendError> {
    let (client, request) = builder.build_split();
    let request = request
        .map_err(|_| BackendError::InvalidRequest("The request couldn't be written.".to_owned()))?;
    let builder = reqwest::RequestBuilder::from_parts(client, request);
    tokio::time::timeout(wait, send(builder, key))
        .await
        .unwrap_or(Err(BackendError::TimedOut))
}

/// A request that never got a reply: unreachable if it never connected, timed out if it
/// connected and waited too long, dropped otherwise.
fn send_error(error: &reqwest::Error) -> BackendError {
    if error.is_connect() {
        BackendError::Unreachable(address(error.url()))
    } else if error.is_timeout() {
        BackendError::TimedOut
    } else {
        BackendError::Dropped
    }
}

/// Only the host and port, so credentials in the URL never reach a message.
fn address(url: Option<&reqwest::Url>) -> String {
    url.and_then(|url| {
        let host = url.host_str()?;
        Some(match url.port_or_known_default() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        })
    })
    .unwrap_or_else(|| "its address".to_owned())
}

/// A captive portal or a web server on the wrong port answers with HTML.
fn is_web_page(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .trim_start()
                .to_ascii_lowercase()
                .starts_with("text/html")
        })
}

/// The message of an `error` value, which servers send as an object or a bare string.
pub(super) fn error_message(error: &Value) -> String {
    error
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| error.as_str())
        .unwrap_or_default()
        .to_owned()
}

/// The `error.message` of a JSON body. Other bodies, such as HTML error pages, give nothing.
pub(super) fn status_message(body: &str) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok();
    match parsed.as_ref().and_then(|value| value.get("error")) {
        Some(error) => error_message(error).chars().take(200).collect(),
        None => String::new(),
    }
}

/// Removes the key from text that came from the server or the network.
pub(super) fn redact(key: Option<&Secret>, text: String) -> String {
    match key {
        Some(key) if !key.expose().is_empty() => text.replace(key.expose(), "[key]"),
        _ => text,
    }
}

/// Locks a mutex, carrying on if another thread panicked while holding it.
pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
