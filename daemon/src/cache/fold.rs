//! Folding Herdr events into the cached snapshot.

use super::*;

impl SessionCache {
    /// Fold one Herdr event. Returns semantic events to broadcast (usually 0–3).
    pub async fn apply_herdr_event(&self, event: &HerdrEvent) -> Result<Vec<SemanticEvent>> {
        let name = event.name.as_str();
        match name {
            "pane_agent_status_changed" | "pane_agent_detected" => Ok(self.apply_status_change(event)),
            "pane_exited" => self.apply_exit_diff(event).await,
            "pane_scroll_changed" => Ok(self.apply_scroll_change(event)),
            "tab_renamed" => Ok(self.apply_tab_rename(event)),
            "workspace_renamed" => Ok(self.apply_workspace_rename(event)),
            "pane_created" | "pane_closed" | "tab_created" | "tab_closed" | "workspace_created"
            | "workspace_closed" | "tab_moved" | "workspace_moved" | "workspace_reordered" => {
                self.apply_structural(event).await
            }
            _ => {
                // Focus, layout, metadata, output-changed and other passive events invalidate
                // nothing we render; the next structural event or resync heals any drift.
                debug!("ignoring passive herdr event {name}");
                Ok(vec![])
            }
        }
    }

    pub(super) fn apply_status_change(&self, event: &HerdrEvent) -> Vec<SemanticEvent> {
        let pane_id = event.data.get("pane_id").and_then(|v| v.as_str()).unwrap_or("");
        let workspace_id = event
            .data
            .get("workspace_id")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        // Detection carries `final_status` instead of `agent_status`, plus the
        // harness name — without this, agent registration (None -> codex) never
        // reaches the cache and tab chips can never show harness names.
        let is_detection = event.name == "pane_agent_detected";
        let status = if is_detection {
            AgentStatus::from_wire(event.data.get("final_status").and_then(|v| v.as_str()))
        } else {
            AgentStatus::from_wire(event.data.get("agent_status").and_then(|v| v.as_str()))
        };
        let detected_agent = if is_detection {
            event.data.get("agent").and_then(|v| v.as_str()).map(str::to_string)
        } else {
            None
        };
        // Failure detail: Herdr reports failures as blocked-typed status changes
        // with a reason; the client classifies notifyFailed off message text.
        // Without this, message stays None and the failed branch is dead.
        let message = event
            .data
            .get("message")
            .or_else(|| event.data.get("reason"))
            .or_else(|| event.data.get("detail"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let mut out = vec![];
        let Some((revision, aggregates)) = self.mutate(|snapshot| {
            for workspace in &mut snapshot.workspaces {
                if workspace.id != workspace_id {
                    continue;
                }
                for tab in &mut workspace.tabs {
                    let mut touched = false;
                    for pane in &mut tab.panes {
                        if pane.id == pane_id {
                            pane.status = status;
                            if let Some(agent) = detected_agent.clone() {
                                pane.agent = Some(agent);
                            }
                            touched = true;
                        }
                    }
                    if touched {
                        tab.status = AgentStatus::roll_up(tab.panes.iter().map(|p| p.status))
                            .unwrap_or(AgentStatus::Unknown);
                    }
                }
                workspace.status = AgentStatus::roll_up(workspace.tabs.iter().map(|t| t.status))
                    .unwrap_or(AgentStatus::Unknown);
            }
            // Return the aggregates while the write lock is held: the old
            // code cloned the entire snapshot just to read three fields.
            snapshot
                .workspaces
                .iter()
                .find(|w| w.id == workspace_id)
                .and_then(|w| {
                    w.tabs.iter().find(|t| t.panes.iter().any(|p| p.id == pane_id)).map(|t| {
                        (t.id.clone(), t.status, w.status)
                    })
                })
        }) else {
            return out;
        };
        let Some((tab_id, tab_status, workspace_status)) = aggregates else {
            // The pane is not in the cached tree (moved across workspaces or a
            // close race); emitting Unknown here erased the real status.
            return out;
        };
        out.push(SemanticEvent {
            workspace_id: Some(workspace_id.to_string()),
            tab_id: Some(tab_id.clone()),
            pane_id: Some(pane_id.to_string()),
            status: Some(status),
            detail: detected_agent.clone().map(|agent| serde_json::json!({"status": {"app": agent}})),
            message: message.clone(),
            ..semantic("pane.status_changed", revision)
        });
        out.push(SemanticEvent {
            workspace_id: Some(workspace_id.to_string()),
            tab_id: Some(tab_id),
            status: Some(tab_status),
            message: message.clone(),
            ..semantic("tab.status_changed", revision)
        });
        out.push(SemanticEvent {
            workspace_id: Some(workspace_id.to_string()),
            status: Some(workspace_status),
            message,
            ..semantic("workspace.status_changed", revision)
        });
        self.sync_snapshot_seq();
        out
    }

    /// Periodic reconciliation: refresh from Herdr and emit catch-up status
    /// events for any pane whose status drifted without an event (lost
    /// `pane.agent_status_changed`, structural resubscribe races, herdr-side
    /// quirks). Without this a single dropped event desyncs dots FOREVER —
    /// clients only learn through events and never poll. Called on a 60s tick
    /// from the resync loop; quiet when nothing drifted.
    pub async fn reconcile(&self) -> Result<Vec<SemanticEvent>> {
        let before_snap = self
            .inner
            .read_or_recover()
            .snapshot
            .clone();
        let before: std::collections::HashMap<String, AgentStatus> = before_snap
            .as_ref()
            .map(|s| {
                s.workspaces
                    .iter()
                    .flat_map(|w| w.tabs.iter())
                    .flat_map(|t| t.panes.iter())
                    .map(|p| (p.id.clone(), p.status))
                    .collect()
            })
            .unwrap_or_default();
        self.refresh_from_herdr().await?;
        let snapshot = self
            .inner
            .read_or_recover()
            .snapshot
            .clone()
            .unwrap_or_else(|| SessionSnapshot {
                revision: self.revision.load(Ordering::SeqCst),
                seq: self.seq.load(Ordering::SeqCst),
                captured_at: None,
                herdr: crate::model::HerdrInfo::default(),
                update: crate::model::HerdrUpdate::default(),
                focus: crate::model::Focus::default(),
                workspaces: vec![],
            });
        let mut out = vec![];
        let revision = snapshot.revision;
        // Structural drift first (silent closes the event stream never
        // described): same closed events as the exit path. Clients refetch
        // on any of them; the status triplets below then describe a current
        // tree instead of a stale one. Zero extra traffic (reuses refresh).
        if let Some(before_snap) = &before_snap {
            for closed in diff_closed(before_snap, &snapshot) {
                out.push(SemanticEvent {
                    workspace_id: Some(closed.workspace_id.clone()),
                    tab_id: closed.tab_id.clone(),
                    pane_id: closed.pane_id.clone(),
                    detail: Some(serde_json::json!({"reconciled": true})),
                    ..semantic(closed.kind, revision)
                });
            }
        }
        for drift in diff_statuses(&before, &snapshot) {
            // Unknown panes (born without a structural event) and drifted
            // panes both heal here with the same triplet.
            let detail = serde_json::json!({"reconciled": true});
            out.push(SemanticEvent {
                workspace_id: Some(drift.workspace_id.clone()),
                tab_id: Some(drift.tab_id.clone()),
                pane_id: Some(drift.pane_id.clone()),
                status: Some(drift.pane_status),
                detail: Some(detail.clone()),
                ..semantic("pane.status_changed", revision)
            });
            out.push(SemanticEvent {
                workspace_id: Some(drift.workspace_id.clone()),
                tab_id: Some(drift.tab_id.clone()),
                status: Some(drift.tab_status),
                detail: Some(detail.clone()),
                ..semantic("tab.status_changed", revision)
            });
            out.push(SemanticEvent {
                workspace_id: Some(drift.workspace_id),
                status: Some(drift.workspace_status),
                detail: Some(detail),
                ..semantic("workspace.status_changed", revision)
            });
        }
        if !out.is_empty() {
            tracing::info!(drifted = out.len() / 3, "reconciled status drift");
            self.sync_snapshot_seq();
        }
        Ok(out)
    }

    /// Apply the authoritative tab order from a move RPC response (the
    /// response lists the affected workspace's tabs post-commit, so our own
    /// moves land instantly and exactly — no race with the moved event's
    /// refresh). Unknown ids are ignored; tabs the response omits keep their
    /// relative order at the end.
    pub fn apply_tab_order(&self, tab_id: &str, ordered_ids: &[String]) {
        if ordered_ids.is_empty() {
            return;
        }
        let _ = self.mutate(|snapshot| {
            for workspace in &mut snapshot.workspaces {
                if !workspace.tabs.iter().any(|t| t.id == tab_id) {
                    continue;
                }
                let mut remaining: Vec<Tab> =
                    std::mem::take(&mut workspace.tabs);
                let mut tabs: Vec<Tab> = Vec::with_capacity(remaining.len());
                for id in ordered_ids {
                    if let Some(pos) = remaining.iter().position(|t| &t.id == id) {
                        tabs.push(remaining.remove(pos));
                    }
                }
                tabs.append(&mut remaining);
                workspace.tabs = tabs;
            }
        });
    }

    /// Apply the authoritative workspace order + numbers from a move response.
    pub fn apply_workspace_order(&self, ordered: &[(String, i64)]) {
        if ordered.is_empty() {
            return;
        }
        let _ = self.mutate(|snapshot| {
            let rank: std::collections::HashMap<&str, (usize, i64)> = ordered
                .iter()
                .enumerate()
                .map(|(i, (id, n))| (id.as_str(), (i, *n)))
                .collect();
            for workspace in &mut snapshot.workspaces {
                if let Some((_, n)) = rank.get(workspace.id.as_str()) {
                    workspace.number = *n;
                }
            }
            snapshot.workspaces.sort_by(|a, b| {
                let ra = rank.get(a.id.as_str()).map(|r| r.0);
                let rb = rank.get(b.id.as_str()).map(|r| r.0);
                match (ra, rb) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => a.number.cmp(&b.number),
                }
            });
        });
    }

    pub(super) fn apply_tab_rename(&self, event: &HerdrEvent) -> Vec<SemanticEvent> {
        let tab_id = event.data.get("tab_id").and_then(|v| v.as_str()).unwrap_or("");
        let workspace_id = event.data.get("workspace_id").and_then(|v| v.as_str()).unwrap_or("");
        let label = event.data.get("label").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let Some((revision, _)) = self.mutate(|snapshot| {
            for workspace in &mut snapshot.workspaces {
                if workspace.id != workspace_id {
                    continue;
                }
                for tab in &mut workspace.tabs {
                    if tab.id == tab_id {
                        tab.label = label.clone();
                    }
                }
            }
        }) else {
            return vec![];
        };
        let ev = SemanticEvent {
            workspace_id: Some(workspace_id.to_string()),
            tab_id: Some(tab_id.to_string()),
            label: Some(label),
            ..semantic("tab.renamed", revision)
        };
        self.sync_snapshot_seq();
        vec![ev]
    }

    pub(super) fn apply_workspace_rename(&self, event: &HerdrEvent) -> Vec<SemanticEvent> {
        let workspace_id = event.data.get("workspace_id").and_then(|v| v.as_str()).unwrap_or("");
        let label = event.data.get("label").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let Some((revision, _)) = self.mutate(|snapshot| {
            for workspace in &mut snapshot.workspaces {
                if workspace.id == workspace_id {
                    workspace.label = label.clone();
                }
            }
        }) else {
            return vec![];
        };
        let ev = SemanticEvent {
            workspace_id: Some(workspace_id.to_string()),
            label: Some(label),
            ..semantic("workspace.renamed", revision)
        };
        self.sync_snapshot_seq();
        vec![ev]
    }

    /// Exit path: refresh, then emit precise closed events for whatever
    /// vanished (pane/tab/workspace). Herdr sends only `pane_exited` with the
    /// pane id — no tab_closed follows — so the diff (not the event) decides
    /// what closed. One snapshot GET + tiny events; clients refetch on any
    /// structural kind. Empty diff (duplicate/late exit) emits nothing.
    /// One pane's host scroll viewport changed (desktop scrollbar, wheel, or
    /// our own pane.scroll). Fold it into the cache and broadcast a foldable
    /// event; a full snapshot refetch per scroll tick would be wasteful.
    pub(super) fn apply_scroll_change(&self, event: &HerdrEvent) -> Vec<SemanticEvent> {
        let pane_id = event.data.get("pane_id").and_then(serde_json::Value::as_str).unwrap_or("");
        let workspace_id = event
            .data
            .get("workspace_id")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let Some(scroll) = event.data.get("scroll").cloned()
            .and_then(|value| serde_json::from_value::<crate::model::HerdrScroll>(value).ok())
            .map(ScrollInfo::from)
        else {
            return vec![];
        };
        let Some((revision, found)) = self.mutate(|snapshot| {
            for workspace in &mut snapshot.workspaces {
                if workspace.id != workspace_id {
                    continue;
                }
                for tab in &mut workspace.tabs {
                    for pane in &mut tab.panes {
                        if pane.id == pane_id {
                            pane.scroll = Some(scroll);
                            return true;
                        }
                    }
                }
            }
            false
        }) else {
            return vec![];
        };
        if !found {
            return vec![];
        }
        vec![SemanticEvent {
            workspace_id: Some(workspace_id.to_string()),
            pane_id: Some(pane_id.to_string()),
            detail: Some(serde_json::json!({"scroll": scroll})),
            ..semantic("pane.scroll_changed", revision)
        }]
    }

    pub(super) async fn apply_exit_diff(&self, event: &HerdrEvent) -> Result<Vec<SemanticEvent>> {
        let before = self
            .inner
            .read_or_recover()
            .snapshot
            .clone();
        let summary = self.refresh_from_herdr().await?;
        let after = self
            .inner
            .read_or_recover()
            .snapshot
            .clone();
        let (before, after) = match (before, after) {
            (Some(b), Some(a)) => (b, a),
            _ => return Ok(vec![]),
        };
        let mut out = vec![];
        for closed in diff_closed(&before, &after) {
            out.push(SemanticEvent {
                workspace_id: Some(closed.workspace_id),
                tab_id: closed.tab_id,
                pane_id: closed.pane_id,
                detail: Some(serde_json::json!({"via": "pane_exited"})),
                ..semantic(closed.kind, summary.revision)
            });
        }
        if out.is_empty() {
            // Nothing vanished (duplicate exit, or pane already reaped by an
            // earlier structural refresh): stay quiet, no resubscribe churn.
            tracing::debug!(
                pane = event.data.get("pane_id").and_then(|v| v.as_str()).unwrap_or("?"),
                "pane_exited with no structural delta"
            );
        } else {
            self.sync_snapshot_seq();
        }
        Ok(out)
    }

    pub(super) async fn apply_structural(&self, event: &HerdrEvent) -> Result<Vec<SemanticEvent>> {
        // Never patch structure by hand: rebuild authoritatively, then describe the change.
        let summary = self.refresh_from_herdr().await?;
        let kind = match event.name.as_str() {
            "pane_created" => "pane.created",
            "pane_closed" => "pane.closed",
            "tab_created" => "tab.created",
            "tab_closed" => "tab.closed",
            "tab_moved" => "tab.moved",
            "workspace_created" => "workspace.created",
            "workspace_moved" => "workspace.moved",
            "workspace_reordered" => "workspace.moved",
            _ => "workspace.closed",
        };
        let workspace_id = event.data.get("workspace_id").and_then(|v| v.as_str()).map(str::to_string);
        let tab_id = event.data.get("tab_id").and_then(|v| v.as_str()).map(str::to_string);
        let pane_id = event.data.get("pane_id").and_then(|v| v.as_str()).map(str::to_string);
        // Moved events refetch the client: the herdr payload (full ordered
        // lists, KBs) is dead weight on the wire — drop it.
        let detail = if kind == "tab.moved" || kind == "workspace.moved" {
            None
        } else {
            Some(event.data.clone())
        };
        let ev = SemanticEvent {
            workspace_id,
            tab_id,
            pane_id,
            detail,
            ..semantic(kind, summary.revision)
        };
        self.sync_snapshot_seq();
        Ok(vec![ev])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::tests::fixture;

    #[tokio::test]
    async fn pane_scroll_changes_fold_without_a_snapshot_refresh() {
        let cache = SessionCache::new(HerdrClient::new("/nonexistent.sock".into(), "herdr".into()));
        let snap = build_snapshot(
            fixture(),
            1,
            4,
            None,
            None,
            crate::model::HerdrUpdate::default(),
        )
        .unwrap();
        *cache.inner.write().expect("cache lock") = Inner {
            snapshot: Some(snap),
            ..Default::default()
        };
        let event = HerdrEvent {
            name: "pane_scroll_changed".into(),
            data: serde_json::json!({
                "pane_id": "w1:pT",
                "workspace_id": "w1",
                "scroll": {
                    "offset_from_bottom": 7,
                    "max_offset_from_bottom": 400,
                    "viewport_rows": 68
                }
            }),
        };

        let events = cache.apply_herdr_event(&event).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].kind, "pane.scroll_changed");
        assert_eq!(events[0].pane_id.as_deref(), Some("w1:pT"));
        let snapshot = cache.snapshot().unwrap();
        let pane = snapshot.workspaces.iter()
            .flat_map(|w| w.tabs.iter())
            .flat_map(|t| t.panes.iter())
            .find(|p| p.id == "w1:pT")
            .unwrap();
        let scroll = pane.scroll.unwrap();
        assert_eq!(scroll.offset_from_bottom, 7);
        assert_eq!(scroll.max_offset_from_bottom, 400);
        assert_eq!(scroll.viewport_rows, 68);
    }
}
