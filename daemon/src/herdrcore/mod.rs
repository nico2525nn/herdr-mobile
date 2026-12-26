use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::net::UnixStream;
use tokio::time::{timeout, Duration};

mod wire;
mod layout;
mod translate;

pub use wire::{CoreAttachment, CoreSubscription};
pub(crate) use translate::tab_id_of;
pub use translate::{translate_snapshot, locations, translate_event};
use wire::{JSON_CHANNEL, FRAME_DATA, FRAME_FACTS, FRAME_CLOSE, write_json_line, read_json_line, rpc_result, write_frame, read_frame};
use layout::{SPACE_ORDER_LABEL, TAB_ORDER_LABEL, order_label};
use translate::{field_string, split_where, workspace_id_of};

pub mod terminal;

#[derive(Clone, Debug)]
pub struct CoreClient {
    socket_path: PathBuf,
    /// Serializes label read/update/compensation. Cloned clients share it, so
    /// two HTTP reorder requests cannot restore over each other's success.
    reorder_lock: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreFocus {
    pub workspace_id: String,
    pub tab_id: String,
    pub pane_id: String,
}

impl CoreFocus {
    pub fn from_terminal(terminal: &Value) -> Option<Self> {
        Some(Self {
            workspace_id: workspace_id_of(terminal)?,
            tab_id: tab_id_of(terminal)?,
            pane_id: field_string(terminal, "address")?.to_owned(),
        })
    }
}

/// Which completion has been read, not merely which pane.
///
/// Core's `done` is an unseen completion and has no focus/seen RPC, so the
/// daemon presents it as idle after a read-ack. A pane-id set hid the NEXT
/// completion when it arrived while no event subscriber was connected. Store
/// the completion identity available on the terminal and only suppress a
/// `done` whose identity still matches; a new completion (new seq/turn)
/// surfaces immediately, with no dependence on subscriber ordering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreReadMark {
    state_change_seq: Option<i64>,
    completion_seq: Option<i64>,
    turn: Option<i64>,
    /// Core's state-change timestamp. `turn` only increments when leaving
    /// `working`, so an idle -> done completion in the same turn is only
    /// distinguishable by this field.
    status_ms: Option<i64>,
}

impl CoreReadMark {
    fn identity(terminal: &Value) -> Self {
        fn number(value: &Value) -> Option<i64> {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        }
        let seq = |key: &str| {
            terminal
                .get(key)
                .and_then(number)
                .or_else(|| terminal.pointer(&format!("/status/{key}")).and_then(number))
        };
        Self {
            state_change_seq: seq("state_change_seq"),
            completion_seq: seq("completion_seq"),
            turn: seq("turn"),
            status_ms: seq("status_ms"),
        }
    }

    /// A mark is only meaningful for a pane that is currently done; focusing a
    /// working pane must not pre-acknowledge its future completion.
    pub fn for_terminal(terminal: &Value) -> Option<Self> {
        let state = terminal.pointer("/status/state").and_then(Value::as_str)?;
        (state == "done").then(|| Self::identity(terminal))
    }

    pub fn matches(&self, terminal: &Value) -> bool {
        *self == Self::identity(terminal)
    }
}

#[derive(Clone, Debug)]
pub struct CoreSnapshot {
    pub seq: i64,
    pub terminals: Vec<Value>,
    pub version: Option<String>,
}

/// A private cursor for one `events.subscribe` client; never shared globally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreEventCursor {
    seq: i64,
}

impl CoreEventCursor {
    pub fn new(seq: i64) -> Self {
        Self { seq }
    }

    pub fn seq(self) -> i64 {
        self.seq
    }

    /// Ignore duplicates/late records without moving this connection backwards.
    pub fn observe(&mut self, seq: i64) -> bool {
        if seq <= self.seq {
            return false;
        }
        self.seq = seq;
        true
    }

    /// A `missed` notification is authoritative and resets only this cursor.
    pub fn resync(&mut self, seq: i64) {
        self.seq = seq;
    }
}

const CORE_RPC_TIMEOUT: Duration = Duration::from_secs(15);

impl CoreClient {
    pub fn new(socket_path: impl Into<PathBuf>) -> Self {
        Self {
            socket_path: socket_path.into(),
            reorder_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub fn socket_path(&self) -> &PathBuf {
        &self.socket_path
    }

    async fn plain_connection(&self) -> Result<BufReader<UnixStream>> {
        let stream = UnixStream::connect(&self.socket_path)
            .await
            .with_context(|| format!("cannot connect to herdr-core socket {}", self.socket_path.display()))?;
        let mut reader = BufReader::new(stream);
        write_json_line(
            reader.get_mut(),
            &json!({"jsonrpc":"2.0","id":0,"method":"hello","params":{"generation":1,"framed":false}}),
        )
        .await?;
        let hello = timeout(CORE_RPC_TIMEOUT, read_json_line(&mut reader))
            .await
            .context("herdr-core hello timed out")??;
        let result = rpc_result(hello, 0)?;
        let generation = result.get("generation").and_then(Value::as_u64).unwrap_or(0);
        if generation != 1 {
            bail!("unsupported herdr-core generation {generation}");
        }
        Ok(reader)
    }

    async fn framed_connection(&self) -> Result<UnixStream> {
        let stream = UnixStream::connect(&self.socket_path)
            .await
            .with_context(|| format!("cannot connect to herdr-core socket {}", self.socket_path.display()))?;
        let mut reader = BufReader::new(stream);
        write_json_line(
            reader.get_mut(),
            &json!({"jsonrpc":"2.0","id":0,"method":"hello","params":{"generation":1,"framed":true}}),
        )
        .await?;
        let hello = timeout(CORE_RPC_TIMEOUT, read_json_line(&mut reader))
            .await
            .context("herdr-core hello timed out")??;
        let result = rpc_result(hello, 0)?;
        let generation = result.get("generation").and_then(Value::as_u64).unwrap_or(0);
        if generation != 1 || result.get("framed").and_then(Value::as_bool) != Some(true) {
            bail!("herdr-core did not negotiate framed generation 1");
        }
        Ok(reader.into_inner())
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let mut reader = self.plain_connection().await?;
        write_json_line(
            reader.get_mut(),
            &json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
        )
        .await?;
        let response = timeout(CORE_RPC_TIMEOUT, read_json_line(&mut reader))
            .await
            .context("herdr-core RPC timed out")??;
        rpc_result(response, 1)
    }

    pub async fn snapshot(&self) -> Result<CoreSnapshot> {
        let subscription = self.subscribe().await?;
        Ok(subscription.initial.clone())
    }

    pub async fn subscribe(&self) -> Result<CoreSubscription> {
        let mut reader = self.plain_connection().await?;
        write_json_line(
            reader.get_mut(),
            &json!({"jsonrpc":"2.0","id":1,"method":"events.subscribe","params":{}}),
        )
        .await?;
        let response = timeout(CORE_RPC_TIMEOUT, read_json_line(&mut reader))
            .await
            .context("herdr-core events.subscribe timed out")??;
        let initial = rpc_result(response, 1)?;
        let seq = initial.get("seq").and_then(Value::as_i64).unwrap_or(0);
        let terminals = initial
            .get("terminals")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // read_json_line may have read past the response line. Move any
        // already-buffered bytes into our cancellation-safe line buffer.
        let buffered = reader.buffer().to_vec();
        reader.consume(buffered.len());
        Ok(CoreSubscription {
            reader,
            read_buf: buffered,
            scan_from: 0,
            initial: CoreSnapshot { seq, terminals, version: None },
        })
    }

    pub async fn list(&self, all: bool) -> Result<Vec<Value>> {
        let result = self.call("terminal.list", json!({"all":all})).await?;
        Ok(result.get("terminals").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    pub async fn terminal(&self, address: &str) -> Result<Value> {
        self.call("terminal.get", json!({"terminal":address})).await
    }

    pub async fn attach(&self, address: &str, cols: u32, rows: u32, history: u32, observe: bool) -> Result<CoreAttachment> {
        let mut stream = self.framed_connection().await?;
        write_frame(
            &mut stream,
            JSON_CHANNEL,
            FRAME_DATA,
            &serde_json::to_vec(&json!({
                "jsonrpc":"2.0",
                "id":1,
                "method":"terminal.attach",
                "params":{
                    "terminal":address,
                    "cols":cols,
                    "rows":rows,
                    "history":history,
                    "observe":observe,
                },
            }))?,
        )
        .await?;
        let response = loop {
            let frame = timeout(CORE_RPC_TIMEOUT, read_frame(&mut stream))
                .await
                .context("herdr-core attach timed out")??;
            if frame.channel == JSON_CHANNEL && frame.kind == FRAME_DATA {
                let message: Value = serde_json::from_slice(&frame.payload).context("invalid herdr-core attach response")?;
                if message.get("id").and_then(Value::as_i64) == Some(1) {
                    break rpc_result(message, 1)?;
                }
            }
        };
        let channel = response
            .get("channel")
            .and_then(Value::as_u64)
            .and_then(|channel| u32::try_from(channel).ok())
            .ok_or_else(|| anyhow!("herdr-core attach response has no channel"))?;
        let terminal = response.get("terminal").cloned().unwrap_or(Value::Null);
        let history_rows = response
            .get("historyRows")
            .or_else(|| response.get("history"))
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
        Ok(CoreAttachment {
            stream,
            read_buf: Vec::new(),
            channel,
            terminal,
            history_rows,
        })
    }

    pub async fn send_input(&self, address: &str, bytes: &[u8]) -> Result<()> {
        let terminal = self.terminal(address).await?;
        let cols = terminal.get("cols").and_then(Value::as_u64).unwrap_or(80) as u32;
        let rows = terminal.get("rows").and_then(Value::as_u64).unwrap_or(24) as u32;
        let mut attachment = self.attach(address, cols.max(1), rows.max(1), 0, false).await?;
        attachment.send_data(bytes).await?;
        attachment.close().await
    }

    pub async fn resize(&self, address: &str, cols: u16, rows: u16) -> Result<()> {
        let terminal = self.terminal(address).await?;
        let current_cols = terminal.get("cols").and_then(Value::as_u64).unwrap_or(80).min(u16::MAX as u64) as u16;
        let current_rows = terminal.get("rows").and_then(Value::as_u64).unwrap_or(24).min(u16::MAX as u64) as u16;
        let mut attachment = self
            .attach(
                address,
                current_cols.max(1) as u32,
                current_rows.max(1) as u32,
                0,
                false,
            )
            .await?;
        attachment.resize(cols, rows).await?;
        attachment.close().await
    }

    pub async fn key(&self, address: &str, keys: &[&str]) -> Result<Value> {
        self.call("terminal.keys", json!({"terminal":address,"keys":keys})).await
    }

    pub async fn label(&self, address: &str, labels: Value) -> Result<Value> {
        self.call("terminal.label", json!({"terminal":address,"labels":labels})).await
    }

    pub async fn run_shell(&self, cwd: Option<&str>, labels: Value) -> Result<Value> {
        let mut params = json!({"argv":[],"no_parent":true,"no_notify":true,"outlive_parent":true,"labels":labels});
        if let Some(cwd) = cwd {
            params["cwd"] = Value::String(cwd.to_owned());
        }
        self.call("terminal.run", params).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_event_cursors_are_monotonic_and_per_connection() {
        // Regression for bug class #5: reconnects and missed-event recovery must
        // not share a global cursor or make one subscriber drive another's seq.
        let mut first = CoreEventCursor::new(10);
        let second = CoreEventCursor::new(10);
        assert!(first.observe(12));
        assert!(!first.observe(11));
        assert_eq!(first.seq(), 12);
        assert_eq!(second.seq(), 10);
        first.resync(15);
        assert_eq!(first.seq(), 15);
        assert!(!first.observe(14));
        assert!(first.observe(16));
        assert_eq!(second.seq(), 10);
    }
}
