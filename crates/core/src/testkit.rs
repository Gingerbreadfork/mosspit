//! Test helpers, including a scripted fake backend server.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

/// A local HTTP/1.1 server that answers each request with the next queued reply.
///
/// It handles one request per connection and stops when dropped.
pub struct FakeServer {
    port: u16,
    state: Arc<Mutex<State>>,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct State {
    replies: VecDeque<Reply>,
    /// Replies kept for one path, taken ahead of the queue by a request for that path.
    routed: Vec<(String, Reply)>,
    requests: Vec<Recorded>,
    /// Requests left unanswered whose client then closed the connection.
    hung_up: usize,
}

/// A scripted reply.
#[derive(Clone, Debug)]
pub enum Reply {
    /// Sent as `application/json` unless the headers name another content type.
    Json {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    },
    /// A 200 `text/event-stream` reply sent with chunked transfer encoding.
    Sse(Vec<Step>),
    /// Reads the request and never answers. A client that closes the connection is counted.
    Hang,
    /// Reads the request and closes the connection without answering.
    Close,
    /// Waits, then sends the reply.
    Later(Duration, Box<Reply>),
}

impl Reply {
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self::Json {
            status,
            headers: Vec::new(),
            body: body.into(),
        }
    }
}

/// One step of a streamed reply.
#[derive(Clone, Debug)]
pub enum Step {
    /// Writes the text as one chunk.
    Send(String),
    Wait(Duration),
    /// Closes the socket without the final chunk.
    Drop,
}

impl Step {
    /// An SSE event with one `data:` line.
    pub fn data(json: impl AsRef<str>) -> Self {
        Self::Send(format!("data: {}\n\n", json.as_ref()))
    }

    /// The `data: [DONE]` marker that ends an OpenAI-style stream.
    pub fn done() -> Self {
        Self::data("[DONE]")
    }
}

/// A request the server received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    /// Names are lower-cased.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Recorded {
    /// The first value of a header, looked up by its lower-case name.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

/// Ports handed out so far in this process. None is handed out twice, so a test that
/// frees a port and comes back to it does not find another test's server there.
static HANDED_OUT: Mutex<BTreeSet<u16>> = Mutex::new(BTreeSet::new());

fn port_of(listener: &TcpListener) -> u16 {
    listener
        .local_addr()
        .expect("read the bound address")
        .port()
}

/// A listener on a local port that no fake server has had before.
async fn fresh_listener() -> TcpListener {
    // Ports seen before stay bound until a new one turns up, so they aren't offered again.
    let mut seen_before = Vec::new();
    loop {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a local port");
        let fresh = HANDED_OUT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(port_of(&listener));
        if fresh {
            return listener;
        }
        seen_before.push(listener);
    }
}

impl FakeServer {
    /// Binds to a free local port and starts serving.
    ///
    /// # Panics
    ///
    /// Panics if no local port can be bound.
    pub async fn start() -> Self {
        Self::serve_on(fresh_listener().await)
    }

    /// A local port with nothing listening on it. No fake server started later takes it.
    ///
    /// # Panics
    ///
    /// Panics if no local port can be bound.
    pub async fn closed_port() -> u16 {
        port_of(&fresh_listener().await)
    }

    /// Binds to the given local port, waiting up to a second for an earlier server to let go of it.
    ///
    /// # Panics
    ///
    /// Panics if the port stays taken.
    pub async fn start_on(port: u16) -> Self {
        for _ in 0..100 {
            if let Ok(listener) = TcpListener::bind(("127.0.0.1", port)).await {
                return Self::serve_on(listener);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("port {port} stayed taken");
    }

    fn serve_on(listener: TcpListener) -> Self {
        let port = port_of(&listener);
        let state = Arc::new(Mutex::new(State::default()));
        let task = tokio::spawn(accept_loop(listener, state.clone()));
        Self { port, state, task }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn enqueue(&self, reply: Reply) {
        lock(&self.state).replies.push_back(reply);
    }

    /// Queues a reply for the next request to exactly this path, whenever it arrives. Requests
    /// sent together arrive in any order, so this tells them apart.
    pub fn enqueue_for(&self, path: &str, reply: Reply) {
        lock(&self.state).routed.push((path.to_owned(), reply));
    }

    pub fn requests(&self) -> Vec<Recorded> {
        lock(&self.state).requests.clone()
    }

    /// How many requests left hanging the client gave up on by closing the connection.
    pub fn hung_up(&self) -> usize {
        lock(&self.state).hung_up
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        // Dropping the accept loop drops its JoinSet, which aborts every connection.
        self.task.abort();
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

async fn accept_loop(listener: TcpListener, state: Arc<Mutex<State>>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                if let Ok((socket, _)) = accepted {
                    connections.spawn(serve(socket, state.clone()));
                }
            }
            // Reaps finished connections so the set doesn't grow.
            Some(_) = connections.join_next() => {}
        }
    }
}

async fn serve(mut socket: TcpStream, state: Arc<Mutex<State>>) {
    let Some(request) = read_request(&mut socket).await else {
        return;
    };
    let reply = {
        let mut state = lock(&state);
        let routed = state
            .routed
            .iter()
            .position(|(path, _)| *path == request.path);
        state.requests.push(request);
        match routed {
            Some(at) => Some(state.routed.remove(at).1),
            None => state.replies.pop_front(),
        }
    };
    let reply = reply.unwrap_or_else(|| Reply::json(500, r#"{"error":"no reply queued"}"#));
    if matches!(reply, Reply::Hang) {
        // Nothing more is read than the request, so the read ends only when the client leaves.
        let mut rest = [0; 64];
        while socket.read(&mut rest).await.is_ok_and(|read| read > 0) {}
        lock(&state).hung_up += 1;
        return;
    }
    // A write fails when the client has gone away, which is fine here.
    let _ = write_reply(&mut socket, reply).await;
}

async fn read_request(socket: &mut TcpStream) -> Option<Recorded> {
    let mut reader = BufReader::new(socket);

    let mut line = String::new();
    reader.read_line(&mut line).await.ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();

    let mut headers = Vec::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':')?;
        headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
    }

    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.ok()?;

    Some(Recorded {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

async fn write_reply(socket: &mut TcpStream, mut reply: Reply) -> std::io::Result<()> {
    while let Reply::Later(wait, later) = reply {
        tokio::time::sleep(wait).await;
        reply = *later;
    }
    match reply {
        Reply::Json {
            status,
            headers,
            body,
        } => {
            let mut head = format!(
                "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                reason(status),
                body.len()
            );
            if !headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            {
                head.push_str("Content-Type: application/json\r\n");
            }
            for (name, value) in headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            socket.write_all(head.as_bytes()).await?;
            socket.write_all(body.as_bytes()).await?;
        }
        Reply::Hang => std::future::pending().await,
        Reply::Later(..) => unreachable!("waited for above"),
        Reply::Close => return Ok(()),
        Reply::Sse(steps) => {
            socket
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                )
                .await?;
            socket.flush().await?;
            for step in steps {
                match step {
                    Step::Send(text) => {
                        if text.is_empty() {
                            // An empty chunk would end the body.
                            continue;
                        }
                        let chunk = format!("{:x}\r\n{text}\r\n", text.len());
                        socket.write_all(chunk.as_bytes()).await?;
                        socket.flush().await?;
                    }
                    Step::Wait(duration) => tokio::time::sleep(duration).await,
                    Step::Drop => return Ok(()),
                }
            }
            socket.write_all(b"0\r\n\r\n").await?;
        }
    }
    socket.flush().await?;
    socket.shutdown().await
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Unknown",
    }
}
