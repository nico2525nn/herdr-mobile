//! Rex backend: Rex sessions, windows and blocks served as the daemon's
//! `/v1` workspaces, tabs and panes.
//!
//! One hub connection (`session.attach_all`, scope `all`) feeds a status
//! cache and the `/v1/events` sequence. The hub is the single sequencer for
//! this backend: allocation, cursor and broadcast happen under one mutex, as
//! `EventBus` does for Herdr. Structure is never patched: any structural
//! event becomes one coalesced `snapshot.required`, and `/v1/snapshot` reads
//! the live view from Rex (a local socket, sub-millisecond per call).
//!
//! Read-ack never moves Rex focus. A `done` record the phone acknowledged is
//! presented as idle until a newer record (new `updated_at`) arrives.

pub mod conn;
pub mod data;
pub mod terminal;

use crate::sync::MutexExt;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, bail, Result};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};
use tracing::{info, warn};
#[allow(unused_imports)]
use tracing::debug;

use crate::model::{AgentStatus, Pane, SemanticEvent, SessionSnapshot, Tab, Workspace};
use conn::{unwrap_event, Envelope, RexConn, RexEvent};

pub const SHELL_FLAVOR: &str = "com.superlogical.terminal.shell";

/// Shells are not agents: a bare prompt never names the pane.
const SHELLS: &[&str] = &["bash", "zsh", "fish", "sh", "dash", "nu", "ksh", "tcsh", "csh", "login", "elvish", "xonsh", "pwsh"];

/// What the hub knows about one block between snapshots.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BlockFacts {
    /// The OSC 7501 record that decides the status (root, else the most urgent).
    pub record: Option<Value>,
    /// Foreground process name, from `process_changed`.
    pub foreground: Option<String>,
    pub title: Option<String>,
    /// The shell's directory from OSC 7 (`pwd_changed`), when it reports one.
    pub pwd: Option<String>,
    /// The foreground process's directory, from `process_changed`.
    pub process_cwd: Option<String>,
}

impl BlockFacts {
    /// Where the pane works: the shell's own report first, then the process's.
    pub fn cwd(&self) -> Option<&str> {
        self.pwd.as_deref().or(self.process_cwd.as_deref())
    }
}

/// The path of an OSC 7 `file://host/path` URL (percent-decoded), or the
/// value itself when it is already a path.
pub fn path_of_pwd(pwd: &str) -> Option<String> {
    let rest = match pwd.strip_prefix("file://") {
        Some(rest) => &rest[rest.find('/')?..],
        None if pwd.starts_with('/') => pwd,
        None => return None,
    };
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        // Hex digits by byte: slicing the &str at i + 1 panicked inside a
        // multi-byte character (`%aé`), which killed the hub task.
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((high * 16 + low) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

#[derive(Default)]
struct HubState {
    seq: i64,
    connected: bool,
    error: Option<String>,
    facts: HashMap<String, BlockFacts>,
    /// block → (session, window): event routing only; refreshed with views.
    locations: HashMap<String, (String, String)>,
    /// block → `updated_at` of the done record the user has seen.
    read: HashMap<String, String>,
    /// block → last status published, so a repeated report is not an event.
    published: HashMap<String, AgentStatus>,
}

#[derive(Clone)]
pub struct RexBackend {
    socket: PathBuf,
    hub: Arc<Mutex<HubState>>,
    events: broadcast::Sender<SemanticEvent>,
    conn: Arc<tokio::sync::RwLock<Option<RexConn>>>,
    structure: mpsc::UnboundedSender<()>,
    started: Arc<std::sync::atomic::AtomicBool>,
}

impl RexBackend {
    pub fn new(socket: impl Into<PathBuf>) -> RexBackend {
        let (events, _) = broadcast::channel(4096);
        let (structure, structure_rx) = mpsc::unbounded_channel();
        let backend = RexBackend {
            socket: socket.into(),
            hub: Arc::new(Mutex::new(HubState::default())),
            events,
            conn: Arc::new(tokio::sync::RwLock::new(None)),
            structure,
            started: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        backend.spawn_coalescer(structure_rx);
        backend
    }

    pub fn socket(&self) -> &std::path::Path {
        &self.socket
    }

    /// Runs the hub connection forever, reconnecting with backoff.
    /// Starts the hub once. Called at startup when Rex is configured or its
    /// socket exists, and on the first Rex request, so a Rex server started
    /// after the daemon is still picked up.
    pub fn ensure_started(&self) {
        if self.started.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let backend = self.clone();
        tokio::spawn(async move {
            let mut backoff = Duration::from_millis(250);
            loop {
                let result = backend.run_hub_once().await;
                // Still marked connected: this run had a live link that ended.
                let lost = backend.hub.lock_or_recover().connected;
                match result {
                    Ok(()) => backoff = Duration::from_millis(250),
                    Err(error) => {
                        let message = format!("{error:#}");
                        {
                            let mut hub = backend.hub.lock_or_recover();
                            if hub.error.as_deref() != Some(message.as_str()) {
                                warn!("rex hub: {message}");
                            }
                            hub.connected = false;
                            hub.error = Some(message);
                        }
                    }
                }
                *backend.conn.write().await = None;
                // One refetch per lost link, not one per retry while down.
                {
                    let mut hub = backend.hub.lock_or_recover();
                    hub.connected = false;
                }
                if lost {
                    backend.publish_required();
                }
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(5));
            }
        });
    }

    async fn run_hub_once(&self) -> Result<()> {
        let (tx, mut rx) = mpsc::unbounded_channel::<RexEvent>();
        let conn = RexConn::connect(&self.socket, "herdr-mobile", tx).await?;
        conn.call("session.attach_all", json!({"event_scope": "all"})).await?;
        *self.conn.write().await = Some(conn.clone());
        {
            let mut hub = self.hub.lock_or_recover();
            hub.connected = true;
            hub.error = None;
            hub.facts.clear();
            hub.published.clear();
        }
        info!("rex hub connected to {}", self.socket.display());
        // Prime facts and locations so the first snapshot has statuses.
        if let Err(error) = self.refresh_locations(&conn, true).await {
            warn!("rex hub prime failed: {error:#}");
        }
        self.publish_required();
        while let Some(event) = rx.recv().await {
            self.apply_event(&conn, event).await;
        }
        bail!("rex hub connection closed")
    }

    async fn apply_event(&self, conn: &RexConn, event: RexEvent) {
        let envelope = unwrap_event(&event.payload);
        tracing::debug!(seq = event.seq, ?envelope, "rex event");
        match envelope {
            Envelope::Block { session_id, block_id, kind, payload } => match kind.as_str() {
                "program_status_changed" | "program_status_removed" => {
                    // Re-read the full record list: removal reasons and
                    // child records make incremental folding fragile. The
                    // event names its session, so this never waits on the
                    // location map (a session created a moment ago may not
                    // be in it yet).
                    self.locate(conn, &block_id).await;
                    match conn
                        .block_call("com.superlogical.terminal.program_status", &session_id, &block_id, json!({}))
                        .await
                    {
                        Ok(result) => self.set_record(&block_id, pick_record(&result)),
                        Err(error) => warn!("rex program_status {block_id}: {error:#}"),
                    }
                }
                "process_changed" => {
                    let name = payload.pointer("/foreground/name").and_then(Value::as_str).map(str::to_owned);
                    let cwd = payload.pointer("/foreground/cwd").and_then(Value::as_str).map(str::to_owned);
                    let moved = {
                        let mut hub = self.hub.lock_or_recover();
                        let facts = hub.facts.entry(block_id).or_default();
                        facts.foreground = name;
                        let before = facts.cwd().map(str::to_owned);
                        facts.process_cwd = cwd;
                        before.as_deref() != facts.cwd()
                    };
                    // Tab names show the directory: refetch when it changes.
                    if moved {
                        self.publish_required();
                    }
                }
                "pwd_changed" => {
                    let pwd = payload.get("pwd").and_then(Value::as_str).and_then(path_of_pwd);
                    let moved = {
                        let mut hub = self.hub.lock_or_recover();
                        let facts = hub.facts.entry(block_id).or_default();
                        let before = facts.cwd().map(str::to_owned);
                        facts.pwd = pwd;
                        before.as_deref() != facts.cwd()
                    };
                    if moved {
                        self.publish_required();
                    }
                }
                "title_changed" => {
                    let title = payload.get("title").and_then(Value::as_str).map(str::to_owned);
                    let location = self.locate(conn, &block_id).await;
                    {
                        let mut hub = self.hub.lock_or_recover();
                        hub.facts.entry(block_id.clone()).or_default().title = title.clone();
                    }
                    if let Some((session_id, window_id)) = location {
                        self.publish(SemanticEvent {
                            seq: 0,
                            kind: "pane.title_changed".into(),
                            at: crate::cache::now_rfc3339(),
                            workspace_id: Some(session_id),
                            tab_id: Some(window_id),
                            pane_id: Some(block_id),
                            status: None,
                            label: title,
                            message: None,
                            revision: None,
                            detail: None,
                        });
                    }
                }
                "child_exited" => self.publish_required(),
                _ => {}
            },
            Envelope::Session { kind, .. } => {
                if is_structural(&kind) {
                    if let Err(error) = self.refresh_locations(conn, false).await {
                        warn!("rex block locations refresh failed: {error:#}");
                    }
                    self.publish_required();
                }
            }
            Envelope::Server { kind, .. } => {
                if matches!(kind.as_str(), "session_created" | "session_destroyed" | "session_moved") {
                    if let Err(error) = self.refresh_locations(conn, false).await {
                        warn!("rex block locations refresh failed: {error:#}");
                    }
                    self.publish_required();
                }
            }
        }
    }

    fn location(&self, block_id: &str) -> Option<(String, String)> {
        self.hub.lock_or_recover().locations.get(block_id).cloned()
    }

    /// The block's (session, window), re-reading the views once on a miss.
    async fn locate(&self, conn: &RexConn, block_id: &str) -> Option<(String, String)> {
        if let Some(found) = self.location(block_id) {
            return Some(found);
        }
        if let Err(error) = self.refresh_locations(conn, false).await {
            warn!("rex block locations refresh failed: {error:#}");
        }
        self.location(block_id)
    }

    /// Re-reads every session's view for block locations; with `prime`, also
    /// reads each block's status records and foreground process.
    async fn refresh_locations(&self, conn: &RexConn, prime: bool) -> Result<()> {
        let views = read_views(conn).await?;
        let mut locations = HashMap::new();
        for (session, view) in &views {
            let session_id = session.get("session_id").and_then(Value::as_str).unwrap_or("").to_owned();
            for window in view.get("windows").and_then(Value::as_array).into_iter().flatten() {
                let window_id = window.get("window_id").and_then(Value::as_str).unwrap_or("").to_owned();
                for block in window_blocks(window) {
                    locations.insert(block, (session_id.clone(), window_id.clone()));
                }
            }
        }
        if prime {
            for (block_id, (session_id, _)) in &locations {
                if let Ok(result) = conn
                    .block_call("com.superlogical.terminal.program_status", session_id, block_id, json!({}))
                    .await
                {
                    let record = pick_record(&result);
                    {
                        let mut hub = self.hub.lock_or_recover();
                        let status = status_of(record.as_ref(), hub.read.get(block_id));
                        hub.facts.entry(block_id.clone()).or_default().record = record;
                        hub.published.insert(block_id.clone(), status);
                    }
                }
                if let Ok(process) = conn
                    .block_call("com.superlogical.terminal.process", session_id, block_id, json!({}))
                    .await
                {
                    let name = process.pointer("/foreground/name").and_then(Value::as_str).map(str::to_owned);
                    let cwd = process.pointer("/foreground/cwd").and_then(Value::as_str).map(str::to_owned);
                    {
                        let mut hub = self.hub.lock_or_recover();
                        let facts = hub.facts.entry(block_id.clone()).or_default();
                        facts.foreground = name;
                        facts.process_cwd = cwd;
                    }
                }
            }
        }
        {
            let mut hub = self.hub.lock_or_recover();
            hub.facts.retain(|block, _| locations.contains_key(block));
            hub.published.retain(|block, _| locations.contains_key(block));
            hub.locations = locations;
        }
        Ok(())
    }

    fn set_record(&self, block_id: &str, record: Option<Value>) {
        let (event, location) = {
            let mut hub = self.hub.lock_or_recover();
            let read = hub.read.get(block_id).cloned();
            let status = status_of(record.as_ref(), read.as_ref());
            hub.facts.entry(block_id.to_owned()).or_default().record = record.clone();
            let previous = hub.published.insert(block_id.to_owned(), status);
            (previous != Some(status), hub.locations.get(block_id).cloned().map(|l| (l, status)))
        };
        if let (true, Some(((session_id, window_id), status))) = (event, location) {
            self.publish(SemanticEvent {
                seq: 0,
                kind: "pane.status_changed".into(),
                at: crate::cache::now_rfc3339(),
                workspace_id: Some(session_id),
                tab_id: Some(window_id),
                pane_id: Some(block_id.to_owned()),
                status: Some(status),
                label: None,
                message: record.as_ref().and_then(|r| r.get("msg")).and_then(Value::as_str).map(str::to_owned),
                revision: None,
                detail: record,
            });
        }
    }

    /// Allocates the next seq and broadcasts, under the hub lock.
    fn publish(&self, mut event: SemanticEvent) {
        let mut hub = self.hub.lock_or_recover();
        hub.seq += 1;
        event.seq = hub.seq;
        event.revision = Some(hub.seq);
        let _ = self.events.send(event);
    }

    fn publish_required(&self) {
        let _ = self.structure.send(());
    }

    /// Bursts of structural events (a split is four of them) become one
    /// refetch on the phone.
    fn spawn_coalescer(&self, mut rx: mpsc::UnboundedReceiver<()>) {
        let backend = self.clone();
        tokio::spawn(async move {
            while rx.recv().await.is_some() {
                tokio::time::sleep(Duration::from_millis(80)).await;
                while rx.try_recv().is_ok() {}
                backend.publish(SemanticEvent {
                    seq: 0,
                    kind: "snapshot.required".into(),
                    at: crate::cache::now_rfc3339(),
                    workspace_id: None,
                    tab_id: None,
                    pane_id: None,
                    status: None,
                    label: None,
                    message: None,
                    revision: None,
                    detail: None,
                });
            }
        });
    }

    pub fn subscribe_with_cursor(&self) -> (i64, broadcast::Receiver<SemanticEvent>) {
        // Under the hub lock, which `publish` holds while it allocates and
        // sends: the cursor and the first received event are contiguous.
        let hub = self.hub.lock_or_recover();
        let rx = self.events.subscribe();
        (hub.seq, rx)
    }

    pub fn health(&self) -> (bool, Option<String>) {
        let hub = self.hub.lock_or_recover();
        (hub.connected, hub.error.clone())
    }

    pub async fn conn(&self) -> Result<RexConn> {
        match self.conn.read().await.as_ref() {
            Some(conn) if !conn.is_closed() => Ok(conn.clone()),
            _ => Err(anyhow!("rex is not connected (daemon_unavailable)")),
        }
    }

    /// The `/v1/snapshot` for this backend.
    pub async fn snapshot(&self) -> Result<SessionSnapshot> {
        let conn = self.conn().await?;
        // Cursor first: events after it are re-applied on top, and status
        // events are idempotent.
        let seq = self.hub.lock_or_recover().seq;
        let views = read_views(&conn).await?;
        let (facts, read) = {
            let hub = self.hub.lock_or_recover();
            (hub.facts.clone(), hub.read.clone())
        };
        Ok(build_snapshot(seq, &views, &facts, &read))
    }

    /// Read-ack: remembers the done record the user saw. Never moves focus.
    pub fn mark_read(&self, block_id: &str) -> bool {
        let changed = {
            let mut hub = self.hub.lock_or_recover();
            let Some(record) = hub.facts.get(block_id).and_then(|f| f.record.clone()) else { return false };
            if record.get("state").and_then(Value::as_str) != Some("done") {
                return false;
            }
            let Some(at) = record.get("updated_at").and_then(Value::as_str).map(str::to_owned) else { return false };
            hub.read.insert(block_id.to_owned(), at).is_none()
        };
        if changed {
            let record = self.hub.lock_or_recover().facts.get(block_id).and_then(|f| f.record.clone());
            self.set_record(block_id, record);
        }
        true
    }

    /// Which session holds `block_id` (for block calls).
    pub async fn session_of_block(&self, conn: &RexConn, block_id: &str) -> Result<String> {
        if let Some((session, _)) = self.location(block_id) {
            return Ok(session);
        }
        self.refresh_locations(conn, false).await?;
        self.location(block_id)
            .map(|(session, _)| session)
            .ok_or_else(|| anyhow!("pane {block_id} not_found"))
    }

    pub async fn session_of_window(&self, conn: &RexConn, window_id: &str) -> Result<String> {
        let views = read_views(conn).await?;
        for (session, view) in &views {
            if view.get("windows").and_then(Value::as_array).into_iter().flatten().any(|w| w.get("window_id").and_then(Value::as_str) == Some(window_id)) {
                return Ok(session.get("session_id").and_then(Value::as_str).unwrap_or("").to_owned());
            }
        }
        Err(anyhow!("tab {window_id} not_found"))
    }

    // ---- commands -------------------------------------------------------

    pub async fn write(&self, block_id: &str, data: &str) -> Result<()> {
        let conn = self.conn().await?;
        let session = self.session_of_block(&conn, block_id).await?;
        conn.block_call("com.superlogical.terminal.write", &session, block_id, json!({"data": data})).await?;
        Ok(())
    }

    pub async fn resize(&self, block_id: &str, cols: u32, rows: u32) -> Result<()> {
        let conn = self.conn().await?;
        let session = self.session_of_block(&conn, block_id).await?;
        conn.block_call("com.superlogical.terminal.resize", &session, block_id, json!({"columns": cols, "rows": rows})).await?;
        Ok(())
    }

    pub async fn create_workspace(&self, label: Option<&str>, cwd: Option<&str>) -> Result<String> {
        let conn = self.conn().await?;
        let mut block = json!({"flavor": SHELL_FLAVOR});
        if let Some(cwd) = cwd {
            block["options"] = json!({"cwd": cwd});
        }
        let mut payload = json!({"initial_windows": [{"layout": {"block": block}}]});
        if let Some(label) = label {
            payload["label"] = json!(label);
        }
        let result = conn.call("session.create", payload).await?;
        result.get("session_id").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| anyhow!("rex session.create returned no session_id"))
    }

    pub async fn create_tab(&self, session_id: &str, label: Option<&str>, focus: bool) -> Result<String> {
        let conn = self.conn().await?;
        let mut payload = json!({"session_id": session_id, "layout": {"block": {"flavor": SHELL_FLAVOR}}, "focus": focus});
        if let Some(label) = label {
            payload["window_label"] = json!(label);
        }
        let result = conn.call("session.new_window", payload).await?;
        result.get("window_id").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| anyhow!("rex session.new_window returned no window_id"))
    }

    pub async fn call(&self, method: &str, payload: Value) -> Result<Value> {
        self.conn().await?.call(method, payload).await
    }

    /// Moves a window so it ends up at `insert_index` among its siblings.
    pub async fn move_window(&self, window_id: &str, insert_index: i64) -> Result<()> {
        let conn = self.conn().await?;
        let session = self.session_of_window(&conn, window_id).await?;
        let view = conn.call("session.view", json!({"session_id": session})).await?;
        let ids: Vec<String> = view.get("windows").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|w| w.get("window_id").and_then(Value::as_str).map(str::to_owned)).collect();
        let before = before_after_move(&ids, window_id, insert_index);
        let mut payload = json!({"session_id": session, "window_id": window_id});
        if let Some(before) = before {
            payload["before_window_id"] = json!(before);
        }
        conn.call("session.move_window", payload).await?;
        Ok(())
    }

    pub async fn move_session(&self, session_id: &str, insert_index: i64) -> Result<()> {
        let conn = self.conn().await?;
        let list = conn.call("session.list", json!({})).await?;
        let ids: Vec<String> = list.get("sessions").and_then(Value::as_array).into_iter().flatten()
            .filter_map(|s| s.get("session_id").and_then(Value::as_str).map(str::to_owned)).collect();
        let before = before_after_move(&ids, session_id, insert_index);
        let mut payload = json!({"session_id": session_id});
        if let Some(before) = before {
            payload["before_session_id"] = json!(before);
        }
        conn.call("session.move", payload).await?;
        Ok(())
    }
}

/// The id to insert before so `id` lands at `insert_index` once removed from
/// its current slot; `None` means "at the end".
pub fn before_after_move(ids: &[String], id: &str, insert_index: i64) -> Option<String> {
    let rest: Vec<&String> = ids.iter().filter(|other| other.as_str() != id).collect();
    let index = insert_index.clamp(0, rest.len() as i64) as usize;
    rest.get(index).map(|s| (*s).clone())
}

fn is_structural(kind: &str) -> bool {
    matches!(
        kind,
        "session_view_changed"
            | "block_created"
            | "block_closed"
            | "window_created"
            | "window_closed"
            | "active_window_changed"
            | "session_label_changed"
            | "window_label_changed"
            | "block_label_changed"
            | "session_created"
            | "session_destroyed"
            | "session_moved"
    )
}

async fn read_views(conn: &RexConn) -> Result<Vec<(Value, Value)>> {
    let list = conn.call("session.list", json!({})).await?;
    let mut out = Vec::new();
    for session in list.get("sessions").and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = session.get("session_id").and_then(Value::as_str) else { continue };
        match conn.call("session.view", json!({"session_id": id})).await {
            Ok(view) => out.push((session.clone(), view)),
            // A session destroyed between list and view: skip; its
            // destroyed event triggers another refetch.
            Err(error) if format!("{error:#}").contains("not_found") => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(out)
}

/// Blocks of a window in reading order: the tiled layout tree depth-first
/// (each split's before side first), then floating layers' blocks.
pub fn window_blocks(window: &Value) -> Vec<String> {
    fn walk(node: &Value, out: &mut Vec<String>) {
        if let Some(block) = node.get("block_id").and_then(Value::as_str) {
            out.push(block.to_owned());
        }
        if let Some(split) = node.get("split") {
            if let Some(before) = split.get("before") {
                walk(before, out);
            }
            if let Some(after) = split.get("after") {
                walk(after, out);
            }
        }
    }
    let mut out = Vec::new();
    for layer in window.get("layers").and_then(Value::as_array).into_iter().flatten() {
        if let Some(layout) = layer.get("layout") {
            walk(layout, &mut out);
        }
        for block in layer.get("blocks").and_then(Value::as_array).into_iter().flatten() {
            if let Some(id) = block.get("block_id").and_then(Value::as_str) {
                if !out.iter().any(|existing| existing == id) {
                    out.push(id.to_owned());
                }
            }
        }
    }
    out
}

/// The record that decides a block's status: the root record when it has
/// one, else the most urgent child.
pub fn pick_record(result: &Value) -> Option<Value> {
    let records: Vec<&Value> = result.get("records").and_then(Value::as_array).into_iter().flatten().collect();
    if let Some(root) = records.iter().find(|r| r.get("id").and_then(Value::as_str).unwrap_or("").is_empty()) {
        return Some((*root).clone());
    }
    records
        .into_iter()
        .max_by_key(|r| status_of(Some(r), None).priority())
        .cloned()
}

/// OSC 7501 state → `/v1` status; a seen `done` reads as idle.
pub fn status_of(record: Option<&Value>, read_at: Option<&String>) -> AgentStatus {
    let Some(record) = record else { return AgentStatus::Unknown };
    match record.get("state").and_then(Value::as_str).unwrap_or("idle") {
        "working" => AgentStatus::Working,
        "blocked" => AgentStatus::Blocked,
        "error" => AgentStatus::Failed,
        "done" => {
            let at = record.get("updated_at").and_then(Value::as_str);
            if at.is_some() && at == read_at.map(String::as_str) {
                AgentStatus::Idle
            } else {
                AgentStatus::Done
            }
        }
        _ => AgentStatus::Idle,
    }
}

fn agent_name(facts: Option<&BlockFacts>) -> Option<String> {
    let facts = facts?;
    let from_record = facts
        .record
        .as_ref()
        .and_then(|r| r.get("effective_app").or_else(|| r.get("app")))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    if let Some(app) = from_record {
        return Some(app.to_owned());
    }
    facts
        .foreground
        .as_deref()
        .filter(|name| !SHELLS.contains(name))
        .map(str::to_owned)
}

/// A window label the user chose, or empty for Rex's own default
/// ("Window " and the id's last eight characters): the phone then shows the
/// tab number and its agent ("#2 · omp") instead of an id.
fn tab_label(window_id: &str, label: &str) -> String {
    let tail = window_id.get(window_id.len().saturating_sub(8)..).unwrap_or("");
    if label == format!("Window {tail}") {
        String::new()
    } else {
        label.to_owned()
    }
}

pub fn build_snapshot(
    seq: i64,
    views: &[(Value, Value)],
    facts: &HashMap<String, BlockFacts>,
    read: &HashMap<String, String>,
) -> SessionSnapshot {
    let mut workspaces = Vec::new();
    for (number, (session, view)) in views.iter().enumerate() {
        let session_id = session.get("session_id").and_then(Value::as_str).unwrap_or("").to_owned();
        let label = view
            .get("label")
            .or_else(|| session.get("label"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let active_window = view.get("active_window_id").and_then(Value::as_str).map(str::to_owned);
        let mut tabs = Vec::new();
        for (tab_number, window) in view.get("windows").and_then(Value::as_array).into_iter().flatten().enumerate() {
            let window_id = window.get("window_id").and_then(Value::as_str).unwrap_or("").to_owned();
            let focused_block = window.get("focused_block_id").and_then(Value::as_str);
            let labels: HashMap<String, String> = window
                .get("layers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .flat_map(|layer| layer.get("blocks").and_then(Value::as_array).into_iter().flatten())
                .filter_map(|b| Some((b.get("block_id")?.as_str()?.to_owned(), b.get("label").and_then(Value::as_str).unwrap_or("").to_owned())))
                .collect();
            let mut panes = Vec::new();
            for block_id in window_blocks(window) {
                let block_facts = facts.get(&block_id);
                let status = status_of(block_facts.and_then(|f| f.record.as_ref()), read.get(&block_id));
                panes.push(Pane {
                    id: block_id.clone(),
                    tab_id: window_id.clone(),
                    workspace_id: session_id.clone(),
                    label: labels.get(&block_id).filter(|l| !l.is_empty()).cloned(),
                    title: block_facts.and_then(|f| f.title.clone()),
                    agent: agent_name(block_facts),
                    status,
                    cwd: block_facts.and_then(|f| f.cwd().map(str::to_owned)),
                    terminal_id: Some(block_id.clone()),
                    focused: focused_block == Some(block_id.as_str()),
                    revision: 0,
                    tokens: Default::default(),
                    scroll: None,
                    wheel_rows_per_event: None,
                });
            }
            let status = AgentStatus::roll_up(panes.iter().map(|p| p.status)).unwrap_or_default();
            tabs.push(Tab {
                id: window_id.clone(),
                workspace_id: session_id.clone(),
                label: tab_label(&window_id, window.get("label").and_then(Value::as_str).unwrap_or("")),
                number: tab_number as i64 + 1,
                status,
                focused: active_window.as_deref() == Some(window_id.as_str()),
                panes,
            });
        }
        let status = AgentStatus::roll_up(tabs.iter().map(|t| t.status)).unwrap_or_default();
        workspaces.push(Workspace {
            id: session_id,
            label,
            path: None,
            // The phone names tabs by directory and shows this as `~`.
            home: std::env::var("HOME").ok().filter(|home| !home.is_empty()),
            number: number as i64 + 1,
            status,
            // Rex has no server-wide focused session; the phone keeps its own.
            focused: false,
            active_tab_id: active_window,
            tabs,
            tokens: Default::default(),
        });
    }
    SessionSnapshot::rex(seq, workspaces)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc7_urls_become_paths() {
        assert_eq!(path_of_pwd("file:///tmp").as_deref(), Some("/tmp"));
        assert_eq!(path_of_pwd("file://nico/home/nico/dev/my%20app").as_deref(), Some("/home/nico/dev/my app"));
        assert_eq!(path_of_pwd("/srv").as_deref(), Some("/srv"));
        assert_eq!(path_of_pwd("relative"), None);
        assert_eq!(path_of_pwd("file://h/%aé").as_deref(), Some("/%aé"), "a broken escape is kept, not a panic");
        assert_eq!(path_of_pwd("file://h/x%").as_deref(), Some("/x%"));
        let facts = BlockFacts { pwd: Some("/a".into()), process_cwd: Some("/b".into()), ..Default::default() };
        assert_eq!(facts.cwd(), Some("/a"), "the shell's own report wins");
    }

    #[test]
    fn rex_default_window_labels_become_numbered_tabs() {
        assert_eq!(tab_label("window:01a268e6-26fb-7fd7-9e78-84ba15ced758", "Window 15ced758"), "");
        assert_eq!(tab_label("window:01a268e6-26fb-7fd7-9e78-84ba15ced758", "build"), "build");
        assert_eq!(tab_label("window:01a268e6-26fb-7fd7-9e78-84ba15ced758", "Window 1"), "Window 1");
        assert_eq!(tab_label("w", "Window w"), "");
    }

    fn view() -> Value {
        json!({
            "revision": 12, "session_id": "session:s", "label": "probe", "active_window_id": "window:w",
            "windows": [{
                "window_id": "window:w", "label": "Window w", "focused_block_id": "block:b",
                "layers": [{"layer_id": "layer:l", "kind": "tiled", "bounds": [0,0,1,1],
                    "layout": {"rect": [0,0,1,1], "split": {"split_id": "split:x", "direction": "horizontal", "ratio": 0.5,
                        "before": {"rect": [0,0,0.5,1], "block_id": "block:a"},
                        "after": {"rect": [0.5,0,0.5,1], "block_id": "block:b"}}},
                    "blocks": [{"block_id": "block:a", "label": "shell"}, {"block_id": "block:b", "label": "agent"}]}]
            }]
        })
    }

    #[test]
    fn blocks_follow_layout_order() {
        let window = &view()["windows"][0];
        assert_eq!(window_blocks(window), vec!["block:a", "block:b"]);
    }

    #[test]
    fn status_mapping_and_read_marks() {
        let done = json!({"state": "done", "updated_at": "2026-12-11T00:00:00Z"});
        assert_eq!(status_of(Some(&done), None), AgentStatus::Done);
        assert_eq!(status_of(Some(&done), Some(&"2026-12-11T00:00:00Z".to_owned())), AgentStatus::Idle);
        // A newer completion surfaces even though an older one was read.
        assert_eq!(status_of(Some(&done), Some(&"2026-12-10T00:00:00Z".to_owned())), AgentStatus::Done);
        assert_eq!(status_of(Some(&json!({"state":"blocked"})), None), AgentStatus::Blocked);
        assert_eq!(status_of(Some(&json!({"state":"error"})), None), AgentStatus::Failed);
        assert_eq!(status_of(Some(&json!({"state":"mystery"})), None), AgentStatus::Idle);
        assert_eq!(status_of(None, None), AgentStatus::Unknown);
    }

    #[test]
    fn root_record_wins_else_most_urgent_child() {
        let with_root = json!({"records": [{"state": "working"}, {"id": "build", "state": "blocked"}]});
        assert_eq!(pick_record(&with_root).unwrap()["state"], "working");
        let children = json!({"records": [{"id": "a", "state": "done"}, {"id": "b", "state": "blocked"}]});
        assert_eq!(pick_record(&children).unwrap()["state"], "blocked");
        assert!(pick_record(&json!({"records": []})).is_none());
    }

    #[test]
    fn snapshot_maps_sessions_windows_blocks() {
        let mut facts = HashMap::new();
        facts.insert("block:b".to_owned(), BlockFacts {
            record: Some(json!({"state": "working", "app": "claude-code"})),
            foreground: Some("node".into()),
            title: Some("t".into()),
            ..Default::default()
        });
        facts.insert("block:a".to_owned(), BlockFacts { foreground: Some("bash".into()), process_cwd: Some("/tmp".into()), ..Default::default() });
        let snapshot = build_snapshot(7, &[(json!({"session_id": "session:s", "label": "probe"}), view())], &facts, &HashMap::new());
        assert_eq!(snapshot.seq, 7);
        let ws = &snapshot.workspaces[0];
        assert_eq!(ws.id, "session:s");
        assert_eq!(ws.status, AgentStatus::Working);
        let tab = &ws.tabs[0];
        assert!(tab.focused);
        assert_eq!(tab.panes.len(), 2);
        assert_eq!(tab.panes[0].agent, None, "a shell is not an agent");
        assert_eq!(tab.panes[1].agent.as_deref(), Some("claude-code"));
        assert!(tab.panes[1].focused);
        assert_eq!(tab.panes[1].label.as_deref(), Some("agent"));
    }

    #[test]
    fn move_targets() {
        let ids: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        assert_eq!(before_after_move(&ids, "a", 0), Some("b".into()));
        assert_eq!(before_after_move(&ids, "a", 2), Some("d".into()));
        assert_eq!(before_after_move(&ids, "a", 3), None);
        assert_eq!(before_after_move(&ids, "d", 0), Some("a".into()));
        assert_eq!(before_after_move(&ids, "c", 1), Some("b".into()));
    }
}
