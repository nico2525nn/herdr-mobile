//! The controller side of one attached Herdr pane: a single task owns the
//! `herdr` child, applies commands in order, and tears it down.

use std::future::Future;
use std::time::Duration;

use tokio::time::{timeout, timeout_at, Instant};

use super::*;

/// Finish an in-flight stdin record before a release, or discard the pipe.
const INPUT_WRITE_TIMEOUT: Duration = Duration::from_secs(1);
/// Herdr RPCs behind a scroll: a wedged Herdr must not pin the session.
const SCROLL_RPC_TIMEOUT: Duration = Duration::from_secs(2);
/// At most one resize reaches the child per interval.
const RESIZE_INTERVAL: Duration = Duration::from_millis(120);

/// Bound every write into the terminal child. A wedged child that stops
/// reading stdin must not pin the shutdown select (or the daemon) forever.
async fn terminal_io<F, T>(future: F) -> anyhow::Result<T>
where
    F: std::future::Future<Output = anyhow::Result<T>>,
{
    tokio::time::timeout(std::time::Duration::from_secs(2), future)
        .await
        .map_err(|_| anyhow::anyhow!("terminal write timed out"))?
}

/// Why the session's main loop ended.
struct Stop {
    reason: String,
    /// A timed-out NDJSON input write may have left a partial line. Never feed
    /// another record into that pipe; teardown kills the child instead.
    input_broken: bool,
}

impl Stop {
    fn new(reason: impl Into<String>) -> Self {
        Stop { reason: reason.into(), input_broken: false }
    }

    fn released() -> Self {
        Stop::new("released")
    }

    /// The child no longer takes writes.
    fn detached() -> Self {
        Stop::new("detached")
    }
}

/// Races a potentially long terminal/Herdr wait against shutdown, so a
/// multi-step scroll cannot consume the whole shutdown budget before it
/// notices.
async fn or_shutdown<T>(session: &TerminalSession, work: impl Future<Output = T>) -> Result<T, Stop> {
    tokio::select! {
        _ = session.shutdown.notified() => Err(Stop::released()),
        value = work => Ok(value),
    }
}

pub(super) async fn run_session(
    registry: &TerminalRegistry,
    session: Arc<TerminalSession>,
    takeover: bool,
    (cols, rows): (u32, u32),
    mut input_rx: mpsc::Receiver<SessionCommand>,
    restore_rx: mpsc::Receiver<RestoreViewport>,
) {
    let pane_id = session.pane_id.clone();
    let Some((child, first_frame)) = attach_child(&registry.herdr, &pane_id, takeover, cols, rows).await else {
        // Mark closing BEFORE announcing failure: a concurrent attach() in the
        // insert→remove window must not reuse this doomed session, and a late
        // joiner must not miss the already-sent attach_failed on a broadcast
        // channel that replays nothing.
        session.bridges.lock_or_recover().closing = true;
        announce_closed(registry, &session, "attach_failed".to_string()).await;
        return;
    };
    info!("attached terminal session for pane {pane_id} ({cols}x{rows})");
    let mut controller = Controller {
        registry,
        session: &session,
        child,
        last_resize: Instant::now(),
        pending_resize: None,
        shell_probe: None,
    };
    controller.announce_size(cols, rows);
    if let Some(bytes) = first_frame {
        let _ = session.frames_tx.send(SessionFrame::Bytes(bytes));
    }
    let stop = loop {
        if let Err(stop) = controller.step(&mut input_rx).await {
            break stop;
        }
    };
    controller.teardown(stop.input_broken, input_rx, restore_rx).await;
    info!("terminal session for pane {pane_id} ended ({})", stop.reason);
    announce_closed(registry, &session, stop.reason).await;
}

async fn announce_closed(registry: &TerminalRegistry, session: &Arc<TerminalSession>, reason: String) {
    *session.last_close_reason.lock_or_recover() = Some(reason.clone());
    let _ = session.closed_tx.send(reason);
    registry.remove(&session.pane_id, session).await;
}

/// Spawns the controller and waits until it is really attached. Returns it
/// with its first frame, or `None` when the attach failed.
async fn attach_child(herdr: &HerdrClient, pane_id: &str, takeover: bool, cols: u32, rows: u32) -> Option<(TerminalChild, Option<Vec<u8>>)> {
    let mut child = match TerminalChild::spawn(herdr, pane_id, takeover, cols, rows).await {
        Ok(child) => child,
        Err(e) => {
            warn!("cannot attach to pane {pane_id}: {e:#}");
            return None;
        }
    };
    // Android acks DONE on the first Ready frame, so wait for the controller's
    // first record (successful screen bytes) instead of trusting process life
    // alone. A controller can report busy well after 600 ms (measured 766 ms)
    // and must not look attached. A genuinely quiet pane times out once here
    // and is accepted.
    match timeout(Duration::from_millis(1500), child.next_record()).await {
        Ok(Ok(Some(ChildRecord::Frame(bytes)))) => Some((child, Some(bytes))),
        Ok(Ok(Some(ChildRecord::Closed(reason)))) => {
            warn!("terminal controller for {pane_id} closed during attach: {reason}");
            None
        }
        Ok(Ok(None)) => {
            warn!("terminal controller for {pane_id} exited during attach");
            None
        }
        Ok(Err(e)) => {
            warn!("terminal controller for {pane_id} failed during attach: {e:#}");
            None
        }
        Err(_) if !child.is_alive() => {
            warn!("terminal controller for {pane_id} died during attach");
            None
        }
        Err(_) => Some((child, None)),
    }
}

/// A resize waiting for the rate limit. The deadline is set once, when the
/// first pending resize lands: a fresh sleep per arriving command would starve
/// under a sustained resize stream.
#[derive(Clone, Copy)]
struct PendingResize {
    cols: u32,
    rows: u32,
    at: Instant,
}

struct Controller<'a> {
    registry: &'a TerminalRegistry,
    session: &'a TerminalSession,
    child: TerminalChild,
    last_resize: Instant,
    pending_resize: Option<PendingResize>,
    /// Is the foreground process a shell, and when we asked. It changes when a
    /// shell launches less/vim; a one-second cache avoids an RPC per scroll
    /// frame without pinning a stale classification.
    shell_probe: Option<(bool, Instant)>,
}

impl Controller<'_> {
    fn pane_id(&self) -> &str {
        &self.session.pane_id
    }

    fn announce_size(&self, cols: u32, rows: u32) {
        let _ = self.session.frames_tx.send(SessionFrame::Ready { cols, rows, resumed: false });
    }

    async fn step(&mut self, commands: &mut mpsc::Receiver<SessionCommand>) -> Result<(), Stop> {
        let pending = self.pending_resize;
        tokio::select! {
            _ = self.session.shutdown.notified() => Err(Stop::released()),
            command = commands.recv() => self.command(command.ok_or_else(Stop::released)?).await,
            record = self.child.next_record() => self.record(record),
            _ = async {
                match pending {
                    Some(resize) => tokio::time::sleep_until(resize.at).await,
                    None => std::future::pending().await,
                }
            } => match self.pending_resize.take() {
                Some(PendingResize { cols, rows, .. }) => self.resize_now(cols, rows).await,
                None => Ok(()),
            },
        }
    }

    fn record(&mut self, record: Result<Option<ChildRecord>>) -> Result<(), Stop> {
        match record {
            Ok(Some(ChildRecord::Frame(bytes))) => {
                // Nobody is watching: keep the child alive but skip the copy.
                if self.session.frames_tx.receiver_count() > 0 {
                    self.session.frames_tx.send(SessionFrame::Bytes(bytes)).map_err(|_| Stop::detached())?;
                }
                Ok(())
            }
            Ok(Some(ChildRecord::Closed(reason))) => Err(Stop::new(reason)),
            Ok(None) => Err(Stop::new("child exited")),
            Err(e) => {
                warn!("terminal child for {} errored: {e:#}", self.pane_id());
                Err(Stop::new("child error"))
            }
        }
    }

    async fn command(&mut self, command: SessionCommand) -> Result<(), Stop> {
        match command {
            SessionCommand::Input(bytes) => finish_input(self.child.send_input_bytes(&bytes)).await,
            SessionCommand::Text(text) => finish_input(self.child.send_input_text(&text)).await,
            SessionCommand::Resize(cols, rows) => self.resize(cols, rows).await,
            SessionCommand::Scroll(action) => self.scroll(action).await,
            SessionCommand::HostScroll(offset) => self.host_scroll_to(offset).await,
            SessionCommand::Mouse(action, button, column, row) => {
                let write = terminal_io(self.child.send_mouse(&action, &button, column, row));
                or_shutdown(self.session, write).await?.map_err(|_| Stop::detached())
            }
        }
    }

    /// Coalesces resizes to at most one per [`RESIZE_INTERVAL`].
    async fn resize(&mut self, cols: u32, rows: u32) -> Result<(), Stop> {
        if self.last_resize.elapsed() >= RESIZE_INTERVAL {
            // A newer immediate resize supersedes any pending deferred one;
            // leaving it queued would replay the older geometry after this.
            self.pending_resize = None;
            return self.resize_now(cols, rows).await;
        }
        let at = self.pending_resize.map_or(self.last_resize + RESIZE_INTERVAL, |pending| pending.at);
        self.pending_resize = Some(PendingResize { cols, rows, at });
        Ok(())
    }

    async fn resize_now(&mut self, cols: u32, rows: u32) -> Result<(), Stop> {
        or_shutdown(self.session, terminal_io(self.child.send_resize(cols, rows))).await?.map_err(|_| Stop::detached())?;
        self.last_resize = Instant::now();
        self.announce_size(cols, rows);
        Ok(())
    }

    async fn scroll(&mut self, action: ScrollAction) -> Result<(), Stop> {
        // Wheel routing is the app's own viewport, never the host scrollback.
        if let ScrollAction::PageKey { up, rows } = action {
            let scroll = timeout(SCROLL_RPC_TIMEOUT, self.registry.host_scroll(self.pane_id(), up, rows));
            let handled = or_shutdown(self.session, scroll).await?.unwrap_or(false);
            // Never type PgUp/PgDn into a shell.
            if handled || self.foreground_is_shell().await? {
                return Ok(());
            }
        }
        or_shutdown(self.session, terminal_io(self.child.send_scroll(action))).await?.map_err(|_| Stop::detached())
    }

    async fn foreground_is_shell(&mut self) -> Result<bool, Stop> {
        if let Some((is_shell, at)) = self.shell_probe {
            if at.elapsed() < Duration::from_secs(1) {
                return Ok(is_shell);
            }
        }
        let probe = timeout(SCROLL_RPC_TIMEOUT, self.registry.herdr.pane_foreground_is_shell(self.pane_id()));
        // Unknown (RPC error): stay safe and treat it as a shell.
        let is_shell = or_shutdown(self.session, probe).await?.ok().and_then(Result::ok).unwrap_or(true);
        self.shell_probe = Some((is_shell, Instant::now()));
        Ok(is_shell)
    }

    async fn host_scroll_to(&mut self, offset: u64) -> Result<(), Stop> {
        let pane_id = self.pane_id();
        let scroll = timeout(SCROLL_RPC_TIMEOUT, self.registry.herdr.pane_scroll(pane_id, offset));
        match or_shutdown(self.session, scroll).await? {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => warn!("pane.scroll absolute {offset} failed for {pane_id}: {error:#}"),
            Err(_) => warn!("pane.scroll absolute {offset} timed out for {pane_id}"),
        }
        Ok(())
    }

    /// Runs on every exit path (shutdown, child death, send failure).
    async fn teardown(
        &mut self,
        mut input_broken: bool,
        mut input_rx: mpsc::Receiver<SessionCommand>,
        mut restore_rx: mpsc::Receiver<RestoreViewport>,
    ) {
        // The client sends `release` on the same socket AFTER its input
        // frames, so every prior keystroke is already in this queue. A
        // shutdown can stop the loop while a scroll RPC is in flight; forward
        // the accepted input before any pending resize, restore, or kill, or
        // the last keystrokes vanish. After a timed-out write the pipe holds a
        // partial line: more input would concatenate two NDJSON records.
        if !input_broken {
            input_broken = !flush_pending_input(&mut self.child, &mut input_rx).await;
        }
        if !input_broken {
            if let Some(PendingResize { cols, rows, .. }) = self.pending_resize {
                let _ = terminal_io(self.child.send_resize(cols, rows)).await;
            }
        }
        // Flip closing first so a racing attach() never reuses us while the
        // restore/kill below is still in flight.
        self.session.bridges.lock_or_recover().closing = true;
        // Hand the viewport back before we go: the last restore request wins,
        // so the pane does not keep the phone's narrow grid after we detach —
        // also when Herdr itself ended the controller, because the pane keeps
        // the last grid either way.
        restore_rx.close();
        let mut restore: Option<RestoreViewport> = None;
        while let Some(req) = restore_rx.recv().await {
            restore = Some(req);
        }
        if input_broken {
            // Never append a resize or release to a broken pipe: kill the
            // controller, then restore through a fresh connection.
            self.child.kill_now().await;
            if let Some(req) = restore {
                restore_through_fresh_controller(&self.registry.herdr, self.pane_id(), req).await;
            }
            return;
        }
        if let Some(req) = restore {
            if self.child.is_alive() && terminal_io(self.child.send_resize(req.cols, req.rows)).await.is_err() {
                warn!("cannot restore viewport for {} to {}x{}", self.pane_id(), req.cols, req.rows);
            } else {
                // Give Herdr a beat to apply the geometry before release closes the controller.
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
        self.child.kill().await;
    }
}

/// Input writes are NOT cancelled by shutdown: a half-written NDJSON line
/// followed by the next record would corrupt both. Finish within a bound, or
/// mark the pipe unusable so the child is discarded.
async fn finish_input(write: impl Future<Output = Result<()>>) -> Result<(), Stop> {
    match timeout(INPUT_WRITE_TIMEOUT, write).await {
        Ok(sent) => sent.map_err(|_| Stop::detached()),
        Err(_) => Err(Stop { reason: "input write timed out".to_string(), input_broken: true }),
    }
}

/// Same short-lived controller contract as `/v1/pane/{id}/resize`: attach at
/// the target grid, wait for the first frame, release.
async fn restore_through_fresh_controller(herdr: &HerdrClient, pane_id: &str, RestoreViewport { cols, rows }: RestoreViewport) {
    let mut fresh = match TerminalChild::spawn(herdr, pane_id, false, cols, rows).await {
        Ok(fresh) => fresh,
        Err(e) => {
            warn!("cannot restore viewport for {pane_id} to {cols}x{rows} through a fresh controller: {e:#}");
            return;
        }
    };
    let landed = timeout(Duration::from_secs(5), fresh.next_record()).await;
    let _ = fresh.send_release().await;
    fresh.kill().await;
    match landed {
        Ok(Ok(Some(ChildRecord::Frame(_)))) => {}
        Ok(Ok(Some(ChildRecord::Closed(reason)))) => warn!("viewport restore attach closed for {pane_id}: {reason}"),
        Ok(Ok(None)) => warn!("viewport restore attach ended without a frame for {pane_id}"),
        Ok(Err(e)) => warn!("viewport restore attach failed for {pane_id}: {e:#}"),
        Err(_) => warn!("viewport restore for {pane_id} timed out"),
    }
}

/// Take the accepted user input out of the command queue, preserving order.
/// Viewport commands (resize/scroll/mouse) are not input and are dropped on
/// teardown; their only consumer is the session that is already leaving.
fn take_pending_input(rx: &mut mpsc::Receiver<SessionCommand>) -> Vec<SessionCommand> {
    let mut input = Vec::new();
    while let Ok(cmd) = rx.try_recv() {
        match cmd {
            SessionCommand::Input(_) | SessionCommand::Text(_) => input.push(cmd),
            _ => {}
        }
    }
    input
}

/// Forward input accepted before a release, bounded so a wedged child cannot
/// pin teardown. The client's release path waits seconds for this; the pipe
/// write normally completes immediately.
async fn flush_pending_input(child: &mut TerminalChild, rx: &mut mpsc::Receiver<SessionCommand>) -> bool {
    let deadline = Instant::now() + Duration::from_secs(1);
    for cmd in take_pending_input(rx) {
        let sent = match cmd {
            SessionCommand::Input(bytes) => {
                timeout_at(deadline, child.send_input_bytes(&bytes)).await
            }
            SessionCommand::Text(text) => {
                timeout_at(deadline, child.send_input_text(&text)).await
            }
            _ => Ok(Ok(())),
        };
        if !matches!(sent, Ok(Ok(()))) {
            // The pipe may end in a partial line. The caller must kill it and
            // restore the grid through a fresh controller.
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn release_flush_keeps_input_order_and_drops_viewport_ops() {
        let (tx, mut rx) = mpsc::channel(8);
        tx.send(SessionCommand::Text("A".to_string())).await.unwrap();
        tx.send(SessionCommand::Resize(80, 24)).await.unwrap();
        tx.send(SessionCommand::Input(b"B".to_vec())).await.unwrap();
        let pending = take_pending_input(&mut rx);
        assert_eq!(pending.len(), 2);
        match &pending[0] {
            SessionCommand::Text(text) => assert_eq!(text, "A"),
            other => panic!("unexpected first command: {other:?}"),
        }
        match &pending[1] {
            SessionCommand::Input(bytes) => assert_eq!(bytes, b"B"),
            other => panic!("unexpected second command: {other:?}"),
        }
    }
}
