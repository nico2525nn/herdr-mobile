//! What changed between two snapshots, for the resync fallback.

use super::*;

/// One pane whose status differs between the cache and a fresh Herdr snapshot.
pub(super) struct StatusDrift {
    pub(super) workspace_id: String,
    pub(super) tab_id: String,
    pub(super) pane_id: String,
    pub(super) pane_status: AgentStatus,
    pub(super) tab_status: AgentStatus,
    pub(super) workspace_status: AgentStatus,
}

/// Pure diff: panes missing from [before] (born silently) or with a changed
/// status. Aggregate statuses come from the fresh snapshot (already rolled up).
pub(super) fn diff_statuses(
    before: &std::collections::HashMap<String, AgentStatus>,
    snapshot: &SessionSnapshot,
) -> Vec<StatusDrift> {
    let mut drifts = vec![];
    for workspace in &snapshot.workspaces {
        for tab in &workspace.tabs {
            for pane in &tab.panes {
                if before.get(&pane.id) == Some(&pane.status) {
                    continue;
                }
                drifts.push(StatusDrift {
                    workspace_id: workspace.id.clone(),
                    tab_id: tab.id.clone(),
                    pane_id: pane.id.clone(),
                    pane_status: pane.status,
                    tab_status: tab.status,
                    workspace_status: workspace.status,
                });
            }
        }
    }
    drifts
}


/// One entity present in `before` but missing in `after`.
pub(super) struct ClosedEntity {
    pub(super) kind: &'static str,
    pub(super) workspace_id: String,
    pub(super) tab_id: Option<String>,
    pub(super) pane_id: Option<String>,
}

/// Pure structural diff: tabs/panes/workspaces that vanished between two
/// snapshots. Parent ids come from `before` (the entity is gone in `after`).
/// Used by the exit path and the periodic reconcile — same helper, so silent
/// structural drift heals with identical events in both paths.
pub(super) fn diff_closed(before: &SessionSnapshot, after: &SessionSnapshot) -> Vec<ClosedEntity> {
    let mut out = vec![];
    let after_ws: std::collections::HashSet<&str> =
        after.workspaces.iter().map(|w| w.id.as_str()).collect();
    let after_tabs: std::collections::HashSet<&str> = after
        .workspaces
        .iter()
        .flat_map(|w| w.tabs.iter())
        .map(|t| t.id.as_str())
        .collect();
    let after_panes: std::collections::HashSet<&str> = after
        .workspaces
        .iter()
        .flat_map(|w| w.tabs.iter())
        .flat_map(|t| t.panes.iter())
        .map(|p| p.id.as_str())
        .collect();
    for workspace in &before.workspaces {
        if !after_ws.contains(workspace.id.as_str()) {
            out.push(ClosedEntity {
                kind: "workspace.closed",
                workspace_id: workspace.id.clone(),
                tab_id: None,
                pane_id: None,
            });
            continue;
        }
        for tab in &workspace.tabs {
            if !after_tabs.contains(tab.id.as_str()) {
                out.push(ClosedEntity {
                    kind: "tab.closed",
                    workspace_id: workspace.id.clone(),
                    tab_id: Some(tab.id.clone()),
                    pane_id: None,
                });
                continue;
            }
            for pane in &tab.panes {
                if !after_panes.contains(pane.id.as_str()) {
                    out.push(ClosedEntity {
                        kind: "pane.closed",
                        workspace_id: workspace.id.clone(),
                        tab_id: Some(tab.id.clone()),
                        pane_id: Some(pane.id.clone()),
                    });
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::tests::fixture;

    #[test]
    fn diff_finds_changed_and_silent_panes() {
        let snap = build_snapshot(fixture(), 7, 42, None, None, crate::model::HerdrUpdate::default()).unwrap();
        // w1:pT is working in the fixture; pretend the cache held idle, and
        // drop w2:p1 (born without a structural event).
        let mut before = std::collections::HashMap::new();
        before.insert("w1:pT".to_string(), AgentStatus::Idle);
        before.insert("w2:p1".to_string(), AgentStatus::Idle);
        // w2:p1 idle==idle: no drift. w1:pT idle->working: drift.
        let drifts = diff_statuses(&before, &snap);
        assert_eq!(drifts.len(), 1);
        assert_eq!(drifts[0].pane_id, "w1:pT");
        assert_eq!(drifts[0].pane_status, AgentStatus::Working);
        assert_eq!(drifts[0].tab_status, AgentStatus::Working);
        // Silent birth: remove w2:p1 from before -> drift even though idle.
        before.remove("w2:p1");
        let drifts = diff_statuses(&before, &snap);
        assert_eq!(drifts.len(), 2);
        // No drift when identical.
        let mut same = std::collections::HashMap::new();
        same.insert("w1:pT".to_string(), AgentStatus::Working);
        same.insert("w2:p1".to_string(), AgentStatus::Idle);
        assert!(diff_statuses(&same, &snap).is_empty());
    }

    #[test]
    fn diff_closed_finds_vanished_tab_and_pane() {
        let before = build_snapshot(fixture(), 7, 42, None, None, crate::model::HerdrUpdate::default()).unwrap();
        // After: drop tab w1:tR (and its pane w1:pT); keep w2 intact.
        let mut after = before.clone();
        after.workspaces.retain(|w| w.id != "w1");
        let closed = diff_closed(&before, &after);
        // Whole workspace gone → single workspace.closed (no per-tab spam).
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].kind, "workspace.closed");
        assert_eq!(closed[0].workspace_id, "w1");
        // Tab gone but workspace alive → tab.closed only.
        let mut after2 = before.clone();
        after2.workspaces[0].tabs.clear();
        let closed2 = diff_closed(&before, &after2);
        assert_eq!(closed2.len(), 1);
        assert_eq!(closed2[0].kind, "tab.closed");
        assert_eq!(closed2[0].tab_id.as_deref(), Some("w1:tR"));
        // Identical → silent.
        assert!(diff_closed(&before, &before).is_empty());
    }
}
