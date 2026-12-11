//! One `rex.control.v1` connection over the Rex server's Unix socket.
//!
//! An actor task owns the WebSocket. Requests carry a oneshot for their
//! response; events are delivered in arrival order on an unbounded channel
//! owned by the caller, because Rex's `seq` is gapless and a dropped event
//! would be a silent hole. When the socket ends, pending requests fail and
//! the event channel closes, which callers treat as "resync".

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

/// The control API revision this daemon speaks. Rex servers accept older
/// revisions and translate, so the pin stays valid as the server moves on.
pub const API_REVISION: i64 = 41;
/// Per-request timeout for nonstreaming calls on a local socket.
const CALL_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug)]
struct Pending {
    reply: oneshot::Sender<Result<Value>>,
}

enum Command {
    Call { method: String, payload: Value, reply: oneshot::Sender<Result<Value>> },
}

/// What the welcome said about this connection.
#[derive(Clone, Debug, Default)]
pub struct Welcome {
    pub client_id: Option<String>,
    pub api_revision: i64,
}

/// A live control connection. Cloning shares it.
#[derive(Clone)]
pub struct RexConn {
    commands: mpsc::Sender<Command>,
    pub welcome: Welcome,
}

/// A raw Rex event envelope: `{"type":"event","seq":N,"payload":{...}}`.
#[derive(Clone, Debug)]
pub struct RexEvent {
    pub seq: i64,
    pub payload: Value,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Opens `ws://localhost/<path>` on the Unix socket with a subprotocol.
pub(crate) async fn open_ws(
    socket: &Path,
    path: &str,
    subprotocol: &str,
) -> Result<tokio_tungstenite::WebSocketStream<UnixStream>> {
    let stream = UnixStream::connect(socket)
        .await
        .with_context(|| format!("cannot connect to rex socket {}", socket.display()))?;
    let mut request = format!("ws://localhost{path}")
        .into_client_request()
        .context("bad rex websocket url")?;
    request
        .headers_mut()
        .insert("Sec-WebSocket-Protocol", subprotocol.parse().context("bad subprotocol")?);
    let config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(64 << 20))
        .max_frame_size(Some(64 << 20));
    let (ws, _) = tokio_tungstenite::client_async_with_config(request, stream, Some(config))
        .await
        .context("rex websocket handshake failed")?;
    Ok(ws)
}

impl RexConn {
    /// Connects, says hello, and starts the actor. Events go to `events`.
    pub async fn connect(socket: &Path, label: &str, events: mpsc::UnboundedSender<RexEvent>) -> Result<RexConn> {
        let mut ws = open_ws(socket, "/api/control", "rex.control.v1").await?;
        let hello = json!({
            "type": "hello",
            "api_revision": API_REVISION,
            "client": {
                "kind": "other",
                "platform": "linux",
                "name": "herdr-mobile-daemon",
                "version": env!("CARGO_PKG_VERSION"),
                "label": label,
            },
        });
        ws.send(Message::Text(hello.to_string().into())).await.context("cannot send rex hello")?;
        let welcome = tokio::time::timeout(CALL_TIMEOUT, ws.next())
            .await
            .context("rex welcome timed out")?
            .ok_or_else(|| anyhow!("rex closed before welcome"))?
            .context("rex welcome read failed")?;
        let welcome: Value = match welcome {
            Message::Text(text) => serde_json::from_str(&text).context("rex welcome is not JSON")?,
            other => bail!("unexpected rex welcome frame: {other:?}"),
        };
        if welcome.get("type").and_then(Value::as_str) != Some("welcome")
            || welcome.get("protocol").and_then(Value::as_str) != Some("rex.control.v1")
        {
            bail!("rex did not welcome this client: {welcome}");
        }
        let info = Welcome {
            client_id: welcome.pointer("/client/id").and_then(Value::as_str).map(str::to_owned),
            api_revision: welcome.get("api_revision").and_then(Value::as_i64).unwrap_or(0),
        };
        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(actor(ws, rx, events));
        Ok(RexConn { commands: tx, welcome: info })
    }

    /// Calls a method and returns its `payload` (or an error for `error`).
    pub async fn call(&self, method: &str, payload: Value) -> Result<Value> {
        let (reply, response) = oneshot::channel();
        self.commands
            .send(Command::Call { method: method.to_owned(), payload, reply })
            .await
            .map_err(|_| anyhow!("rex connection closed (daemon_unavailable)"))?;
        match tokio::time::timeout(CALL_TIMEOUT, response).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(anyhow!("rex connection closed during {method} (daemon_unavailable)")),
            Err(_) => Err(anyhow!("rex {method} timed out")),
        }
    }

    /// A block method such as `com.superlogical.terminal.write`.
    pub async fn block_call(&self, method: &str, session_id: &str, block_id: &str, args: Value) -> Result<Value> {
        self.call(method, json!({"session_id": session_id, "block_id": block_id, "args": args})).await
    }

    pub fn is_closed(&self) -> bool {
        self.commands.is_closed()
    }
}

async fn actor(
    ws: tokio_tungstenite::WebSocketStream<UnixStream>,
    mut commands: mpsc::Receiver<Command>,
    events: mpsc::UnboundedSender<RexEvent>,
) {
    let (mut sink, mut stream) = ws.split();
    let mut pending: HashMap<String, Pending> = HashMap::new();
    loop {
        tokio::select! {
            command = commands.recv() => {
                let Some(Command::Call { method, payload, reply }) = command else { break };
                let id = NEXT_ID.fetch_add(1, Ordering::Relaxed).to_string();
                let request = json!({"type": "request", "id": id, "method": method, "payload": payload});
                if sink.send(Message::Text(request.to_string().into())).await.is_err() {
                    let _ = reply.send(Err(anyhow!("rex connection closed (daemon_unavailable)")));
                    break;
                }
                pending.insert(id, Pending { reply });
            }
            message = stream.next() => {
                let text = match message {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) | Some(Ok(Message::Binary(_))) | Some(Ok(Message::Frame(_))) => continue,
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                };
                let Ok(value) = serde_json::from_str::<Value>(&text) else { continue };
                match value.get("type").and_then(Value::as_str) {
                    Some("response") => {
                        let Some(id) = value.get("id").and_then(Value::as_str) else { continue };
                        if let Some(waiter) = pending.remove(id) {
                            let result = match value.get("error") {
                                Some(error) if !error.is_null() => Err(anyhow!(
                                    "rex {}: {}",
                                    error.get("code").and_then(Value::as_str).unwrap_or("error"),
                                    error.get("message").and_then(Value::as_str).unwrap_or(""),
                                )),
                                _ => Ok(value.get("payload").cloned().unwrap_or(Value::Null)),
                            };
                            let _ = waiter.reply.send(result);
                        }
                    }
                    Some("event") => {
                        let seq = value.get("seq").and_then(Value::as_i64).unwrap_or(0);
                        let payload = value.get("payload").cloned().unwrap_or(Value::Null);
                        if events.send(RexEvent { seq, payload }).is_err() {
                            // Nobody listens any more; keep serving calls.
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    for (_, waiter) in pending.drain() {
        let _ = waiter.reply.send(Err(anyhow!("rex connection closed (daemon_unavailable)")));
    }
}

/// The default socket of the user's personal Rex server.
pub fn default_socket() -> String {
    if let Ok(dir) = std::env::var("REX_RUNTIME_DIR") {
        if !dir.is_empty() {
            return format!("{dir}/server.sock");
        }
    }
    if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !dir.is_empty() {
            return format!("{dir}/rex/server.sock");
        }
    }
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc_getuid() };
    format!("/run/user/{uid}/rex/server.sock")
}

extern "C" {
    #[link_name = "getuid"]
    fn libc_getuid() -> u32;
}

/// Unwraps `session_event` → `{session_id, event: {type, payload}}`, and
/// `block_event` inside it → `{block_id, creator_name, name, payload}`.
#[derive(Clone, Debug, PartialEq)]
pub enum Envelope {
    Session { session_id: String, kind: String, payload: Value },
    Block { session_id: String, block_id: String, kind: String, payload: Value },
    Server { kind: String, payload: Value },
}

pub fn unwrap_event(payload: &Value) -> Envelope {
    let outer = payload.get("type").and_then(Value::as_str).unwrap_or("").to_owned();
    let body = payload.get("payload").cloned().unwrap_or(Value::Null);
    if outer != "session_event" {
        return Envelope::Server { kind: outer, payload: body };
    }
    let session_id = body.get("session_id").and_then(Value::as_str).unwrap_or("").to_owned();
    let event = body.get("event").cloned().unwrap_or(Value::Null);
    let kind = event.get("type").and_then(Value::as_str).unwrap_or("").to_owned();
    let inner = event.get("payload").cloned().unwrap_or(Value::Null);
    if kind == "block_event" {
        // `{block_id, creator_name, name, payload}`: `name` is the event type
        // and `payload` its body (measured on Rex 1.0.2, API revision 41).
        let block_id = inner.get("block_id").and_then(Value::as_str).unwrap_or("").to_owned();
        let block_kind = inner.get("name").and_then(Value::as_str).unwrap_or("").to_owned();
        let block_body = inner.get("payload").cloned().unwrap_or(Value::Null);
        return Envelope::Block { session_id, block_id, kind: block_kind, payload: block_body };
    }
    Envelope::Session { session_id, kind, payload: inner }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unwraps_session_block_and_server_events() {
        let created = json!({"type":"session_event","payload":{"session_id":"session:a","event":{"type":"block_created","payload":{"block_id":"block:b"}}}});
        assert_eq!(
            unwrap_event(&created),
            Envelope::Session { session_id: "session:a".into(), kind: "block_created".into(), payload: json!({"block_id":"block:b"}) }
        );
        let status = json!({"type":"session_event","payload":{"session_id":"session:a","event":{"type":"block_event","payload":{"block_id":"block:b","creator_name":"com.superlogical.terminal","name":"program_status_changed","payload":{"id":"","record":{"state":"done"}}}}}});
        match unwrap_event(&status) {
            Envelope::Block { block_id, kind, payload, .. } => {
                assert_eq!(block_id, "block:b");
                assert_eq!(kind, "program_status_changed");
                assert_eq!(payload.pointer("/record/state").and_then(Value::as_str), Some("done"));
            }
            other => panic!("{other:?}"),
        }
        let server = json!({"type":"session_created","payload":{"session":{"session_id":"session:c"}}});
        assert!(matches!(unwrap_event(&server), Envelope::Server { .. }));
    }

    /// Every event recorded from a live Rex 1.0.2 server unwraps to a known
    /// envelope with a non-empty kind (tests/fixtures/rex, 17 scenarios).
    #[test]
    fn recorded_events_unwrap_with_a_kind() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rex");
        let mut block_kinds = std::collections::BTreeSet::new();
        let mut count = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            for line in std::fs::read_to_string(&path).unwrap().lines() {
                let Ok(message) = serde_json::from_str::<Value>(line) else { continue };
                if message.get("type").and_then(Value::as_str) != Some("event") {
                    continue;
                }
                count += 1;
                match unwrap_event(message.get("payload").unwrap()) {
                    Envelope::Block { block_id, kind, .. } => {
                        assert!(block_id.starts_with("block:"), "{path:?}");
                        assert!(!kind.is_empty(), "{path:?}: {line}");
                        block_kinds.insert(kind);
                    }
                    Envelope::Session { session_id, kind, .. } => {
                        assert!(session_id.starts_with("session:") && !kind.is_empty(), "{path:?}: {line}");
                    }
                    Envelope::Server { kind, .. } => assert!(!kind.is_empty()),
                }
            }
        }
        assert!(count > 200, "only {count} events");
        for expected in ["process_changed", "program_status_changed", "program_status_removed", "title_changed", "bell", "child_exited"] {
            assert!(block_kinds.contains(expected), "missing {expected}: {block_kinds:?}");
        }
    }
}
