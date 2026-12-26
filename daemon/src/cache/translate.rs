//! Herdr's `session.snapshot` as the phone's snapshot, and its hash.

use super::*;


pub(super) fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in bytes {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub(crate) fn status_hash_of(snapshot: &SessionSnapshot) -> String {
    // Snapshot order, NOT sorted: tab/workspace order must flip the hash so
    // the 60s tick heals order drift (missed moves) as well as status drift.
    // Both sides iterate identically (daemon sorts workspaces by number once
    // at build; tabs/panes keep wire order; the client preserves both).
    let mut canonical = String::new();
    for workspace in &snapshot.workspaces {
        for tab in &workspace.tabs {
            for pane in &tab.panes {
                canonical.push_str(&pane.id);
                canonical.push('=');
                canonical.push_str(pane.status.as_wire());
                canonical.push('@');
                if let Some(scroll) = pane.scroll {
                    canonical.push_str(&format!(
                        "{}:{}:{}",
                        scroll.offset_from_bottom,
                        scroll.max_offset_from_bottom,
                        scroll.viewport_rows
                    ));
                } else {
                    canonical.push('-');
                }
                canonical.push(';');
            }
        }
    }
    format!("{:016x}", fnv1a64(canonical.as_bytes()))
}

pub fn build_snapshot(
    raw: HerdrSnapshot,
    revision: i64,
    seq: i64,
    binary: Option<String>,
    home: Option<String>,
    update: crate::model::HerdrUpdate,
) -> Result<SessionSnapshot> {
    let panes_by_tab: HashMap<&str, Vec<&HerdrPane>> = {
        let mut map: HashMap<&str, Vec<&HerdrPane>> = HashMap::new();
        for pane in &raw.panes {
            map.entry(pane.tab_id.as_str()).or_default().push(pane);
        }
        map
    };

    let mut workspaces: Vec<Workspace> = raw
        .workspaces
        .iter()
        .map(|w| {
            let tabs: Vec<Tab> = raw
                .tabs
                .iter()
                .filter(|t| t.workspace_id == w.workspace_id)
                .map(|t| {
                    let panes: Vec<Pane> = panes_by_tab
                        .get(t.tab_id.as_str())
                        .map(|panes| panes.iter().map(|p| to_pane(p)).collect())
                        .unwrap_or_default();
                    let status =
                        AgentStatus::roll_up(panes.iter().map(|p| p.status)).unwrap_or(AgentStatus::Unknown);
                    Tab {
                        id: t.tab_id.clone(),
                        workspace_id: t.workspace_id.clone(),
                        label: t.label.clone().unwrap_or_default(),
                        number: t.number,
                        status,
                        focused: t.focused,
                        panes,
                    }
                })
                .collect();
            let status =
                AgentStatus::roll_up(tabs.iter().map(|t| t.status)).unwrap_or(AgentStatus::Unknown);
            let path = workspace_path(w, &tabs, &raw.panes);
            Workspace {
                id: w.workspace_id.clone(),
                label: w.label.clone(),
                path,
                home: home.clone(),
                number: w.number,
                status,
                focused: w.focused,
                active_tab_id: w.active_tab_id.clone(),
                tabs,
                tokens: w.tokens.clone(),
            }
        })
        .collect();
    workspaces.sort_by_key(|w| w.number);

    Ok(SessionSnapshot {
        revision,
        seq,
        captured_at: Some(Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false)),
        update,
        herdr: HerdrInfo {
            version: raw.version,
            protocol: raw.protocol,
            binary,
        },
        focus: Focus {
            workspace_id: raw.focused_workspace_id,
            tab_id: raw.focused_tab_id,
            pane_id: raw.focused_pane_id,
        },
        workspaces,
    })
}

fn to_pane(p: &HerdrPane) -> Pane {
    let title = p
        .terminal_title_stripped
        .clone()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| p.terminal_title.clone().filter(|t| !t.trim().is_empty()))
        .or_else(|| p.label.clone());
    Pane {
        id: p.pane_id.clone(),
        tab_id: p.tab_id.clone(),
        workspace_id: p.workspace_id.clone(),
        label: p.label.clone(),
        title,
        agent: p.agent.clone(),
        status: AgentStatus::from_wire(p.agent_status.as_deref()),
        cwd: p.cwd.clone().or_else(|| p.foreground_cwd.clone()),
        terminal_id: p.terminal_id.clone(),
        focused: p.focused,
        revision: p.revision,
        tokens: p.tokens.clone(),
        scroll: p.scroll.map(ScrollInfo::from),
        wheel_rows_per_event: crate::agent_config::wheel_rows_per_event(p.agent.as_deref()),
    }
}

/// Herdr has no workspace-level cwd: take the most common pane cwd in the active tab,
/// else any pane cwd in the workspace, else the label.
fn workspace_path(
    workspace: &HerdrWorkspace,
    tabs: &[Tab],
    _panes: &[HerdrPane],
) -> Option<String> {
    let active = workspace
        .active_tab_id
        .as_deref()
        .and_then(|id| tabs.iter().find(|t| t.id == id));
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    if let Some(tab) = active {
        for pane in &tab.panes {
            if let Some(cwd) = pane.cwd.as_deref() {
                *counts.entry(cwd).or_default() += 1;
            }
        }
    }
    if counts.is_empty() {
        for tab in tabs {
            for pane in &tab.panes {
                if let Some(cwd) = pane.cwd.as_deref() {
                    *counts.entry(cwd).or_default() += 1;
                }
            }
        }
    }
    counts
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(cwd, _)| cwd.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::tests::fixture;

    #[test]
    fn maps_snapshot_with_nulls_and_unknown_fields() {
        let snap = build_snapshot(fixture(), 7, 42, Some("/bin/herdr".into()), Some("/home/nico".into()), crate::model::HerdrUpdate::default()).unwrap();
        assert_eq!(snap.revision, 7);
        assert_eq!(snap.seq, 42);
        assert_eq!(snap.workspaces.len(), 2);
        // Ordered by number even though Herdr sent w2 first.
        assert_eq!(snap.workspaces[0].id, "w1");
        assert_eq!(snap.workspaces[0].status, AgentStatus::Working);
        assert_eq!(snap.workspaces[0].path.as_deref(), Some("/home/nico/proj"));
        assert_eq!(snap.workspaces[0].home.as_deref(), Some("/home/nico"));
        let tab = &snap.workspaces[0].tabs[0];
        assert_eq!(tab.status, AgentStatus::Working);
        let pane = &tab.panes[0];
        assert_eq!(pane.agent.as_deref(), Some("codex"));
        assert_eq!(pane.title.as_deref(), Some("cpp-fabricmc 7th | cpp-fabricmc"));
        let idle = &snap.workspaces[1];
        assert_eq!(idle.status, AgentStatus::Idle);
        assert_eq!(snap.focus.workspace_id.as_deref(), Some("w1"));
    }

    #[test]
    fn unknown_status_maps_to_unknown() {
        let raw: HerdrSnapshot = serde_json::from_value(serde_json::json!({
            "workspaces": [{"workspace_id": "w9", "number": 1, "label": "x"}],
            "tabs": [{"tab_id": "w9:t1", "workspace_id": "w9", "number": 1}],
            "panes": [{"pane_id": "w9:p1", "tab_id": "w9:t1", "workspace_id": "w9",
                       "agent_status": "transmogrifying"}]
        }))
        .unwrap();
        let snap = build_snapshot(raw, 1, 0, None, None, crate::model::HerdrUpdate::default()).unwrap();
        assert_eq!(snap.workspaces[0].status, AgentStatus::Unknown);
    }

    #[test]
    fn fnv_test_vectors() {
        // Standard FNV-1a-64 vectors: the Kotlin twin must match these.
        assert_eq!(format!("{:016x}", fnv1a64(b"")), "cbf29ce484222325");
        assert_eq!(format!("{:016x}", fnv1a64(b"a")), "af63dc4c8601ec8c");
        assert_eq!(format!("{:016x}", fnv1a64(b"w1:p1=idle;")), "d45c43e692645000");
    }

    #[test]
    fn status_hash_canonical() {
        // Order-sensitive (snapshot order) and status-sensitive.
        let snap = |panes: Vec<(&str, AgentStatus)>| SessionSnapshot {
            revision: 1,
            seq: 1,
            captured_at: None,
            herdr: HerdrInfo { version: None, protocol: None, binary: None },
            update: crate::model::HerdrUpdate::default(),
            focus: Focus { workspace_id: None, tab_id: None, pane_id: None },
            workspaces: vec![Workspace {
                id: "w1".into(),
                label: "w".into(),
                path: None,
                home: None,
                number: 1,
                status: AgentStatus::Idle,
                focused: false,
                active_tab_id: None,
                tabs: vec![Tab {
                    id: "w1:t1".into(),
                    workspace_id: "w1".into(),
                    label: String::new(),
                    number: 1,
                    status: AgentStatus::Idle,
                    focused: false,
                    panes: panes
                        .into_iter()
                        .map(|(id, status)| Pane {
                            id: id.into(),
                            tab_id: "w1:t1".into(),
                            workspace_id: "w1".into(),
                            label: None,
                            title: None,
                            agent: None,
                            status,
                            cwd: None,
                            terminal_id: None,
                            focused: false,
                            revision: 0,
                            tokens: Default::default(),
                            scroll: None,
                            wheel_rows_per_event: None,
                        })
                        .collect(),
                }],
                tokens: Default::default(),
            }],
        };
        let a = snap(vec![("w1:p1", AgentStatus::Idle), ("w1:p2", AgentStatus::Working)]);
        let b = snap(vec![("w1:p2", AgentStatus::Working), ("w1:p1", AgentStatus::Idle)]);
        assert_ne!(status_hash_of(&a), status_hash_of(&b));
        let c = snap(vec![("w1:p1", AgentStatus::Done), ("w1:p2", AgentStatus::Working)]);
        assert_ne!(status_hash_of(&a), status_hash_of(&c));
    }
}
