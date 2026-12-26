use crate::sync::MutexExt;
use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::extract::ws::{Message, WebSocket};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{broadcast, mpsc, Mutex};
use tracing::{debug, info, warn};

use crate::cache::SessionCache;
use crate::herdr::terminal::{ChildRecord, TerminalChild};
use crate::herdr::HerdrClient;
use crate::model::ScrollInfo;
use crate::scroll_policy::{self, ScrollAction, ScrollBackend, ScrollRequest};

mod bridge;
mod session;

pub use bridge::pong_for;

use bridge::run_bridge;
use session::run_session;

/// Live terminal attachments, keyed by pane id. Attaching twice reuses the session; every
/// attached bridge receives every frame.
pub struct TerminalRegistry {
    herdr: HerdrClient,
    /// Snapshot cache: fallback source for a pane's host-scroll position when
    /// the live `pane.get` fails.
    cache: Arc<SessionCache>,
    sessions: Mutex<HashMap<String, Arc<TerminalSession>>>,
    /// Set under the sessions lock before draining. New attaches reject, and
    /// an attach that already passed the check is included in the drain.
    shutting_down: std::sync::atomic::AtomicBool,
}

pub struct TerminalSession {
    pub pane_id: String,
    input_tx: mpsc::Sender<SessionCommand>,
    frames_tx: broadcast::Sender<SessionFrame>,
    closed_tx: broadcast::Sender<String>,
    /// Last close reason, replayable: run_session can fail between attach()
    /// returning and bridge() subscribing to the no-replay broadcast.
    last_close_reason: std::sync::Mutex<Option<String>>,
    /// Viewport to restore on the Herdr side when the last bridge goes away, so the pane
    /// does not keep the phone's narrow grid after we detach.
    restore_tx: mpsc::Sender<RestoreViewport>,
    /// Bridges currently watching this session, plus whether teardown started.
    /// Only the last bridge leaving flips `closing` and wakes run_session; once
    /// `closing` is set, attach() never reuses the session — a re-attach racing
    /// with teardown gets a fresh session instead of a dying one.
    bridges: std::sync::Mutex<BridgeState>,
    /// Fired by the last bridge leaving. Wakes run_session even when the 64-deep
    /// command queue is full of resizes — teardown correctness must never depend
    /// on queue capacity.
    shutdown: tokio::sync::Notify,
}

/// Watcher count + teardown flag. See `TerminalSession.bridges`.
struct BridgeState {
    count: usize,
    closing: bool,
}

/// Geometry to hand back to Herdr on detach.
#[derive(Clone, Copy, Debug)]
struct RestoreViewport {
    cols: u32,
    rows: u32,
}

#[derive(Clone, Debug)]
enum SessionFrame {
    Bytes(Vec<u8>),
    Ready { cols: u32, rows: u32, resumed: bool },
}

#[derive(Debug)]
enum SessionCommand {
    /// Raw client bytes → child stdin.
    Input(Vec<u8>),
    /// UTF-8 text → child stdin as `terminal.input` text.
    Text(String),
    Resize(u32, u32),
    /// Remote scroll for an alt-screen TUI, in ROWS. `run_session` prefers
    /// Herdr's absolute `pane.scroll` offset (one row = one row) and only
    /// falls back to the shared policy's `terminal.scroll` page keys / wheel
    /// routing when the pane has no host scrollback. Shells never reach here
    /// (they scroll local prelude history instantly, no RTT).
    Scroll(ScrollAction),
    Mouse(String, String, u32, u32),
    /// Absolute host-scroll offset (scrollbar drag), in rows from live.
    HostScroll(u64),
}

impl TerminalRegistry {
    pub fn new(herdr: HerdrClient, cache: Arc<SessionCache>) -> TerminalRegistry {
        TerminalRegistry {
            herdr,
            cache,
            sessions: Mutex::new(HashMap::new()),
            shutting_down: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn herdr(&self) -> &HerdrClient {
        &self.herdr
    }

    pub async fn shutdown(&self) {
        use std::sync::atomic::Ordering;
        // Keep the map entries until run_session removes them: draining here
        // let a concurrent attach insert a new controller after the drain,
        // which the shutdown then never released. The flag and the drain are
        // under the same lock, so an attach either lands in the drain or sees
        // the flag and is rejected.
        let sessions: Vec<Arc<TerminalSession>> = {
            let guard = self.sessions.lock().await;
            self.shutting_down.store(true, Ordering::SeqCst);
            guard.values().cloned().collect()
        };
        let mut closed = Vec::with_capacity(sessions.len());
        for session in &sessions {
            // Already torn down: its close reason was set before we subscribed,
            // and broadcast has no replay.
            if session
                .last_close_reason
                .lock_or_recover()
                .is_some()
            {
                continue;
            }
            // Notify, not the bounded input queue: a full queue (child write
            // stalled) would block shutdown before its 5s wait even starts.
            let rx = session.closed_tx.subscribe();
            session.shutdown.notify_one();
            closed.push(rx);
        }
        // One shared deadline, not 5s per session: two stuck panes must not
        // turn shutdown into a 10s wait.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        for mut rx in closed {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            let _ = tokio::time::timeout(deadline - now, rx.recv()).await;
        }
    }

    /// Attach (or reuse) and bridge the child to `socket`. Returns when either side closes.
    ///
    /// `restore` is the viewport to hand back to Herdr when this bridge goes away, so the
    /// pane does not keep the phone's grid after we detach. `None` means: read the
    /// pane's tab-layout rect now (before the phone's resize lands) and hand that back.
    /// NOTE: per Herdr #4437 this is the tab-layout rect, not any one desktop client's
    /// live PTY grid — with multiple clients there is no single "desktop geometry".
    /// It is still the best available estimate of the pre-attach size, and strictly
    /// better than a hardcoded fallback. An explicit value overrides it;
    /// `Some((0, _))` disables the restore.
    pub async fn bridge(
        self: &Arc<Self>,
        mut socket: WebSocket,
        pane_id: String,
        takeover: bool,
        cols: u32,
        rows: u32,
        restore: Option<(u32, u32)>,
    ) -> Result<()> {
        let session = self.attach(pane_id.clone(), takeover, cols, rows).await?;
        // Subscribe BEFORE the restore RPC below: run_session can fail fast
        // (spawn failure -> attach_failed on closed_tx, a broadcast with no
        // replay). Any await between attach and subscribe — RPC included —
        // lets the failure slip through with zero receivers, hanging the
        // bridge on a blank terminal.
        let frames_rx = session.frames_tx.subscribe();
        let closed_rx = session.closed_tx.subscribe();
        let close_reason = session
            .last_close_reason
            .lock_or_recover()
            .clone();
        if let Some(reason) = close_reason {
            let closed = serde_json::json!({"type": "closed", "reason": reason});
            let _ = socket.send(Message::Text(closed.to_string().into())).await;
            return Ok(());
        }
        let restore: Option<RestoreViewport> = match restore {
            // Explicit client value (or disable) wins.
            Some((0, _)) => None,
            Some((c, r)) => Some(RestoreViewport { cols: c, rows: r }),
            // No client opinion: snapshot the tab-layout rect now (best available
            // pre-attach estimate) and hand exactly that back on detach.
            None => self.herdr.pane_layout_size(&pane_id).await.ok().map(|(c, r)| {
                tracing::debug!("learned tab-layout rect for {pane_id}: {c}x{r}");
                RestoreViewport { cols: c, rows: r }
            }),
        };
        if let Some(req) = restore {
            // try_send, not await: restore_tx drains only at teardown, so an
            // awaiting send would deadlock joiners once the cap fills. On Full
            // the newest geometry is dropped in favor of an equally-fresh older
            // one — teardown takes last-drained-wins either way, and every
            // joiner passes the same attach-time snapshot, so loss is benign.
            let _ = session.restore_tx.try_send(req);
        }
        run_bridge(
            session,
            socket,
            self.clone(),
            pane_id,
            frames_rx,
            closed_rx,
            rows,
        )
        .await
    }

    /// Scroll a Herdr TUI pane by ROWS through the ABSOLUTE `pane.scroll` RPC.
    ///
    /// `terminal.scroll` is relative and its page-key fallback moves a whole
    /// screen per press, so a 3-row swipe used to jump three screens. Herdr's
    /// absolute host offset moves exactly the rows asked for.
    ///
    /// Returns `false` when the caller must fall back to `terminal.scroll`:
    /// the pane has no host scrollback, Herdr reports no scroll state for it,
    /// or the RPC failed.
    async fn host_scroll(
        &self,
        pane_id: &str,
        up: bool,
        rows: u32,
    ) -> bool {
        // Always re-read the live offset before applying a RELATIVE gesture.
        // A cached offset from before a desktop scrollbar/wheel move made the
        // next phone drag jump to the wrong absolute position.
        let Some(base) = self.pane_scroll_state(pane_id).await else {
            return false;
        };
        if !base.has_scrollback() {
            // Main-screen TUIs keep no host scrollback: page keys are the only
            // lever Herdr has for them.
            return false;
        }
        let Some(target) = scroll_policy::host_scroll_target(
            base.offset_from_bottom,
            base.max_offset_from_bottom,
            up,
            rows,
        ) else {
            // Already at the clamp boundary: skip the RPC (never re-assert the
            // same offset). Scrolling up against a max that may have grown
            // since the last report is re-resolved next gesture; down at the
            // live bottom is stable and keeps its state.
            return true;
        };
        match self.herdr.pane_scroll(pane_id, target).await {
            Ok(_) => true,
            Err(error) => {
                warn!("pane.scroll failed for {pane_id} (target {target}): {error:#}; using page keys");
                false
            }
        }
    }

    /// Live scroll state for a pane: `pane.get` first (offset_from_bottom is
    /// view state the event stream never carries, so a cached copy can be
    /// badly stale), then the snapshot cache as a fallback.
    async fn pane_scroll_state(&self, pane_id: &str) -> Option<ScrollInfo> {
        match self.herdr.pane_scroll_info(pane_id).await {
            Ok(info) => Some(info),
            Err(error) => {
                debug!("pane.get has no scroll state for {pane_id}: {error:#}");
                self.cache.pane_scroll(pane_id)
            }
        }
    }

    async fn attach(
        self: &Arc<Self>,
        pane_id: String,
        takeover: bool,
        cols: u32,
        rows: u32,
    ) -> Result<Arc<TerminalSession>> {
        // A closing session still owns the Herdr controller (restore resize +
        // beat + child.kill). Keep its map entry until teardown finishes so a
        // second attacher waits on the same session instead of spawning a new
        // controller underneath it. The entry is removed here only after the
        // close reason is set; run_session removes it too (idempotent).
        loop {
            enum Existing {
                Reuse(Arc<TerminalSession>),
                Closing(Arc<TerminalSession>, broadcast::Receiver<String>),
            }
            let existing = {
                let guard = self.sessions.lock().await;
                if self
                    .shutting_down
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    anyhow::bail!("daemon is shutting down");
                }
                match guard.get(&pane_id).cloned() {
                    Some(session) => {
                        let closing = {
                            let mut st = session.bridges.lock_or_recover();
                            if st.closing {
                                true
                            } else {
                                st.count += 1;
                                false
                            }
                        };
                        if closing {
                            let rx = session.closed_tx.subscribe();
                            Some(Existing::Closing(session, rx))
                        } else {
                            Some(Existing::Reuse(session))
                        }
                    }
                    None => None,
                }
            };
            match existing {
                Some(Existing::Reuse(session)) => {
                    // Newest geometry wins; the session task coalesces it.
                    let _ = session
                        .input_tx
                        .send(SessionCommand::Resize(cols, rows))
                        .await;
                    return Ok(session);
                }
                Some(Existing::Closing(session, mut closed_rx)) => {
                    if session
                        .last_close_reason
                        .lock_or_recover()
                        .is_none()
                    {
                        let _ = tokio::time::timeout(
                            std::time::Duration::from_secs(5),
                            closed_rx.recv(),
                        )
                        .await;
                    }
                    if session
                        .last_close_reason
                        .lock_or_recover()
                        .is_none()
                    {
                        anyhow::bail!("terminal {pane_id} is still closing; retry");
                    }
                    let mut guard = self.sessions.lock().await;
                    if let Some(current) = guard.get(&pane_id) {
                        if Arc::ptr_eq(current, &session) {
                            guard.remove(&pane_id);
                        }
                    }
                    continue;
                }
                None => {}
            }

            let mut guard = self.sessions.lock().await;
            if self
                .shutting_down
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                anyhow::bail!("daemon is shutting down");
            }
            if guard.get(&pane_id).is_some() {
                drop(guard);
                tokio::task::yield_now().await;
                continue;
            }
            let (input_tx, input_rx) = mpsc::channel::<SessionCommand>(64);
            let (frames_tx, _) = broadcast::channel::<SessionFrame>(256);
            let (closed_tx, _) = broadcast::channel::<String>(4);
            let (restore_tx, restore_rx) = mpsc::channel::<RestoreViewport>(4);
            let session = Arc::new(TerminalSession {
                pane_id: pane_id.clone(),
                input_tx,
                frames_tx,
                closed_tx,
                last_close_reason: std::sync::Mutex::new(None),
                restore_tx,
                bridges: std::sync::Mutex::new(BridgeState { count: 1, closing: false }),
                shutdown: tokio::sync::Notify::new(),
            });
            let runner_session = session.clone();
            let registry = Arc::clone(self);
            tokio::spawn(async move {
                run_session(&registry, runner_session, takeover, (cols, rows), input_rx, restore_rx).await;
            });
            guard.insert(pane_id, session.clone());
            return Ok(session);
        }
    }

    async fn remove(&self, pane_id: &str, session: &Arc<TerminalSession>) {
        let mut guard = self.sessions.lock().await;
        if let Some(current) = guard.get(pane_id) {
            if Arc::ptr_eq(current, session) {
                guard.remove(pane_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn attach_is_rejected_after_shutdown_started() {
        let registry = Arc::new(TerminalRegistry::new(
            HerdrClient::new("/nonexistent.sock".into(), "herdr".into()),
            Arc::new(SessionCache::new(HerdrClient::new(
                "/nonexistent.sock".into(),
                "herdr".into(),
            ))),
        ));
        registry.shutdown().await;
        let error = match registry.attach("w1:pX".to_string(), false, 80, 24).await {
            Ok(_) => panic!("a new controller must not start during shutdown"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("shutting down"));
    }
}
