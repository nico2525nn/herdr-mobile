use crate::sync::RwLockExt;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, RwLock};

use anyhow::Result;
use chrono::Utc;
use tracing::{debug, info, warn};

use crate::events::EventBus;
use crate::herdr::{HerdrClient, HerdrEvent};
use crate::model::{AgentStatus, Focus, HerdrInfo, HerdrPane, HerdrSnapshot, HerdrWorkspace, Pane, ScrollInfo, SemanticEvent, SessionSnapshot, Tab, Workspace};

mod fold;
mod diff;
mod resync;
mod translate;

pub use resync::{run_resync_loop};
pub use translate::{build_snapshot};
use diff::{diff_statuses, diff_closed};
pub(crate) use translate::status_hash_of;

#[derive(Clone, Debug)]
pub struct CacheSummary {
    pub revision: i64,
    pub seq: i64,
    pub workspaces: usize,
}

#[derive(Debug, Default)]
struct Inner {
    snapshot: Option<SessionSnapshot>,
    herdr_connected: bool,
    herdr_error: Option<String>,
    herdr_version: Option<String>,
    herdr_protocol: Option<i64>,
}

/// Cached Herdr state. Herdr stays the source of truth: every reconnect and every structural
/// event rebuilds from `session.snapshot`; incremental patches only ever touch agent status
/// and labels.
pub struct SessionCache {
    herdr: HerdrClient,
    inner: RwLock<Inner>,
    revision: AtomicI64,
    seq: AtomicI64,
}

impl SessionCache {
    pub fn new(herdr: HerdrClient) -> SessionCache {
        SessionCache {
            herdr,
            inner: RwLock::new(Inner::default()),
            revision: AtomicI64::new(0),
            seq: AtomicI64::new(0),
        }
    }

    pub fn revision(&self) -> i64 {
        self.revision.load(Ordering::SeqCst)
    }

    pub fn seq(&self) -> i64 {
        self.seq.load(Ordering::SeqCst)
    }

    pub fn herdr_client(&self) -> &HerdrClient {
        &self.herdr
    }

    pub fn snapshot(&self) -> Option<SessionSnapshot> {
        self.inner.read_or_recover().snapshot.clone()
    }

    /// Cheap health check: do not deep-clone the workspace tree just to ask
    /// whether one exists (health is polled far more often than snapshots are read).
    pub fn has_snapshot(&self) -> bool {
        self.inner.read_or_recover().snapshot.is_some()
    }

    /// Herdr's last-reported host-scroll state for `pane_id`, if the cached
    /// snapshot carries it. Snapshot-time data: the cache does not subscribe to
    /// `pane.updated`/scroll events, so treat this as a cheap hint and refresh
    /// over RPC when accuracy matters.
    pub fn pane_scroll(&self, pane_id: &str) -> Option<ScrollInfo> {
        self.inner
            .read_or_recover()
            .snapshot
            .as_ref()?
            .workspaces
            .iter()
            .flat_map(|w| w.tabs.iter())
            .flat_map(|t| t.panes.iter())
            .find(|p| p.id == pane_id)?
            .scroll
    }

    /// Every pane id in the current cache, for per-pane subscriptions.
    pub fn pane_ids(&self) -> Vec<String> {
        self.inner
            .read_or_recover()
            .snapshot
            .as_ref()
            .map(|s| {
                s.workspaces
                    .iter()
                    .flat_map(|w| w.tabs.iter())
                    .flat_map(|t| t.panes.iter())
                    .map(|p| p.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn health_parts(&self) -> (bool, Option<String>, Option<String>, Option<i64>) {
        let inner = self.inner.read_or_recover();
        (
            inner.herdr_connected,
            inner.herdr_error.clone(),
            inner.herdr_version.clone(),
            inner.herdr_protocol,
        )
    }

    /// Store the latest verified update check into the snapshot. Pure metadata:
    /// never bumps seq (no event); the update worker decides when to announce.
    pub async fn set_update(&self, manifest: crate::model::HerdrManifest, error: Option<String>) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let latest = manifest.version.clone();
        let notes = manifest.notes.clone();
        let _ = self.mutate(|snapshot| {
            snapshot.update.latest_version = latest;
            snapshot.update.error = error;
            snapshot.update.last_checked_at = now;
            snapshot.update.notes = notes;
        });
    }

    fn home_dir() -> Option<String> {
        std::env::var("HOME").ok()
    }

    /// Rebuild the whole cache from Herdr. Returns the new summary.
    pub async fn refresh_from_herdr(&self) -> Result<CacheSummary> {
        // Snapshot the cache seq before the request. An event folded while the
        // HTTP GET is in flight makes this payload older than the cache; do not
        // stamp it with the newer seq afterwards.
        let seq_before = self.seq.load(Ordering::SeqCst);
        let revision_before = self.revision.load(Ordering::SeqCst);
        // Independent requests: overlap them instead of paying both RTTs on
        // every refresh. Ping is best-effort version metadata.
        let ping = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            self.herdr.ping(),
        );
        let (raw, info) = tokio::join!(self.herdr.snapshot(), ping);
        let raw = raw?;
        let info = info.ok().and_then(Result::ok);
        if self.seq.load(Ordering::SeqCst) != seq_before {
            // A subscriber already folded a newer event. Do not report this
            // as a successful rebuild; the structural resubscribe path would
            // skip the refetch that includes the new pane.
            return Err(anyhow::anyhow!("cache moved during refresh; retry"));
        }
        let update = self
            .inner
            .read_or_recover()
            .snapshot
            .as_ref()
            .map(|s| s.update.clone())
            .unwrap_or_default();
        let snapshot = build_snapshot(
            raw,
            revision_before + 1,
            seq_before,
            Some(self.herdr.herdr_bin.clone()),
            Self::home_dir(),
            update,
        )?;
        let workspaces = snapshot.workspaces.len();
        {
            let mut inner = self.inner.write_or_recover();
            if self.revision.load(Ordering::SeqCst) != revision_before ||
                self.seq.load(Ordering::SeqCst) != seq_before
            {
                // A folded event won the race while the HTTP response was in
                // flight. Keep its newer payload and make the caller retry.
                return Err(anyhow::anyhow!("cache moved during refresh; retry"));
            }
            // Advance the generation while holding the same lock that installs
            // the payload; two concurrent refreshes can no longer both pass
            // the stale check.
            self.revision.store(revision_before + 1, Ordering::SeqCst);
            inner.snapshot = Some(snapshot);
            inner.herdr_connected = true;
            inner.herdr_error = None;
            if let Some(info) = info {
                inner.herdr_version = info.version;
                inner.herdr_protocol = info.protocol;
            }
        }
        Ok(CacheSummary {
            revision: revision_before + 1,
            seq: self.seq.load(Ordering::SeqCst),
            workspaces,
        })
    }

    fn mark_herdr_down(&self, error: String) {
        let mut inner = self.inner.write_or_recover();
        inner.herdr_connected = false;
        inner.herdr_error = Some(error);
    }

    /// Allocate a unique sequence number. EventBus::publish is the only
    /// intended caller; holding its publish lock makes allocation+send atomic.
    pub(crate) fn allocate_seq(&self) -> i64 {
        self.seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Reserve a unique sequence number for a synthetic broadcast
    /// (`snapshot.required`, update availability). The old "at least" loop
    /// returned the current number when another producer had already reached
    /// it, so two events could share a seq; the client then dropped one.
    pub fn next_seq_for_broadcast(&self, at_least: i64) -> i64 {
        loop {
            let current = self.seq.load(Ordering::SeqCst);
            let target = at_least.max(current + 1);
            if self
                .seq
                .compare_exchange(current, target, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                return target;
            }
        }
    }

    fn mutate<R>(&self, f: impl FnOnce(&mut SessionSnapshot) -> R) -> Option<(i64, R)> {
        let mut inner = self.inner.write_or_recover();
        let snapshot = inner.snapshot.as_mut()?;
        let result = f(snapshot);
        let revision = self.revision.fetch_add(1, Ordering::SeqCst) + 1;
        snapshot.revision = revision;
        Some((revision, result))
    }

    /// Bring the stored snapshot's seq up to the global cursor AFTER emitting
    /// the events for a mutation. mutate() runs before emit() mints seqs, so
    /// reading the cursor there always lags; call this once per mutation batch.
    pub(crate) fn stamp_snapshot_seq(&self, seq: i64) {
        let mut inner = self.inner.write_or_recover();
        if let Some(snapshot) = inner.snapshot.as_mut() {
            if seq > snapshot.seq {
                snapshot.seq = seq;
            }
        }
    }

    pub(crate) fn sync_snapshot_seq(&self) {
        let seq = self.seq.load(Ordering::SeqCst);
        let mut inner = self.inner.write_or_recover();
        if let Some(snapshot) = inner.snapshot.as_mut() {
            if seq > snapshot.seq {
                snapshot.seq = seq;
            }
        }
    }

    /// Canonical status hash over every pane (`paneId=status;` sorted by
    /// pane id, FNV-1a-64, hex). The client recomputes the identical string
    /// over its folded snapshot; equality proves the fold matches the server
    /// without transferring the snapshot. Keep in lockstep with the Kotlin
    /// `statusHash()` (same field order, same wire strings, same FNV).
    pub fn status_hash(&self) -> String {
        let inner = self.inner.read_or_recover();
        let Some(snapshot) = inner.snapshot.as_ref() else {
            return String::from("0000000000000000");
        };
        status_hash_of(snapshot)
    }

    /// The 60s consistency tick: carries only the status hash. Clients
    /// compare instead of blindly re-GETting the snapshot (the old 90s poll
    /// moved ~5MB/day on a large session; the tick is ~70B/min). Emitted
    /// AFTER any reconcile catch-up events so the hash covers them.
    pub fn tick_event(&self) -> SemanticEvent {
        let revision = self.revision.load(Ordering::SeqCst);
        let ev = SemanticEvent {
            detail: Some(serde_json::json!({"hash": self.status_hash()})),
            ..semantic("snapshot.tick", revision)
        };
        self.sync_snapshot_seq();
        ev
    }
}

pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false)
}

/// A semantic event with no fields set: callers fill what they know with
/// struct update syntax. `seq` is stamped by the event bus.
fn semantic(kind: &str, revision: i64) -> SemanticEvent {
    SemanticEvent {
        seq: 0,
        kind: kind.to_string(),
        at: Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false),
        workspace_id: None,
        tab_id: None,
        pane_id: None,
        status: None,
        label: None,
        message: None,
        revision: Some(revision),
        detail: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn fixture() -> HerdrSnapshot {
        serde_json::from_value(serde_json::json!({
            "version": "0.9.1", "protocol": 22,
            "focused_workspace_id": "w1", "focused_tab_id": "w1:tR", "focused_pane_id": "w1:pT",
            "mystery_future_field": {"anything": [1, 2, {"deep": true}]},
            "workspaces": [
                {"workspace_id": "w2", "number": 2, "label": "second", "focused": false,
                 "active_tab_id": "w2:t1", "agent_status": "idle", "tokens": {}},
                {"workspace_id": "w1", "number": 1, "label": "cpp-fabricmc", "focused": true,
                 "active_tab_id": "w1:tR", "agent_status": "working", "tokens": {"k": "v"}}
            ],
            "tabs": [
                {"tab_id": "w2:t1", "workspace_id": "w2", "number": 1, "label": "main",
                 "focused": false, "agent_status": "idle"},
                {"tab_id": "w1:tR", "workspace_id": "w1", "number": 24, "label": "agents",
                 "focused": true, "agent_status": "working"}
            ],
            "panes": [
                {"pane_id": "w2:p1", "tab_id": "w2:t1", "workspace_id": "w2", "focused": false,
                 "agent": null, "agent_status": "idle", "cwd": "/home/nico/proj", "terminal_id": "term_a",
                 "revision": 1},
                {"pane_id": "w1:pT", "tab_id": "w1:tR", "workspace_id": "w1", "focused": true,
                 "agent": "codex", "agent_status": "working",
                 "cwd": "/home/nico/proj", "foreground_cwd": "/home/nico/proj",
                 "terminal_id": "term_x", "terminal_title": "cpp-fabricmc 7th | cpp-fabricmc",
                 "terminal_title_stripped": "cpp-fabricmc 7th | cpp-fabricmc", "revision": 26,
                 "tokens": {}, "scroll": {"offset_from_bottom": 0, "max_offset_from_bottom": 0, "viewport_rows": 68}}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn pane_scroll_is_exposed_and_lookupable() {
        let raw: HerdrSnapshot = serde_json::from_value(serde_json::json!({
            "workspaces": [{"workspace_id": "w9", "number": 1, "label": "x"}],
            "tabs": [{"tab_id": "w9:t1", "workspace_id": "w9", "number": 1}],
            "panes": [
                {"pane_id": "w9:p1", "tab_id": "w9:t1", "workspace_id": "w9",
                 "scroll": {"offset_from_bottom": 12, "max_offset_from_bottom": 400,
                            "viewport_rows": 52}},
                {"pane_id": "w9:p2", "tab_id": "w9:t1", "workspace_id": "w9"}
            ]
        }))
        .unwrap();
        let snap =
            build_snapshot(raw, 1, 0, None, None, crate::model::HerdrUpdate::default()).unwrap();
        let panes = &snap.workspaces[0].tabs[0].panes;
        assert_eq!(
            panes[0].scroll,
            Some(ScrollInfo {
                offset_from_bottom: 12,
                max_offset_from_bottom: 400,
                viewport_rows: 52,
            })
        );
        // Panes Herdr reports no scroll for keep the field absent on the wire.
        assert_eq!(panes[1].scroll, None);
        assert!(serde_json::to_value(&panes[1]).unwrap().get("scroll").is_none());

        let cache = SessionCache::new(HerdrClient::new("/nonexistent.sock".into(), "herdr".into()));
        *cache.inner.write().expect("cache lock") = Inner { snapshot: Some(snap), ..Default::default() };
        assert_eq!(cache.pane_scroll("w9:p1").map(|s| s.offset_from_bottom), Some(12));
        assert_eq!(cache.pane_scroll("w9:p2"), None);
        assert_eq!(cache.pane_scroll("w9:missing"), None);
    }

    #[test]
    fn revision_and_seq_rules() {
        let cache = SessionCache::new(HerdrClient::new("/nonexistent.sock".into(), "herdr".into()));
        assert_eq!(cache.revision(), 0);
        assert_eq!(cache.seq(), 0);
        // next_seq is private; the broadcast reservation path exercises the same counter.
        assert_eq!(cache.next_seq_for_broadcast(2), 2);
        assert_eq!(cache.seq(), 2);
        // A later reservation is unique even when it asks for an older number.
        assert_eq!(cache.next_seq_for_broadcast(1), 3);
        assert_eq!(cache.seq(), 3);
    }
}
