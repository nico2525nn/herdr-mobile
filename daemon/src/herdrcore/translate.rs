//! Core terminals and events as the phone's snapshot and events.

use super::*;

use std::collections::BTreeMap;

use crate::model::{AgentStatus, Focus, HerdrInfo, HerdrUpdate, Pane, SessionSnapshot, Tab, Workspace};

pub(super) fn status(value: &Value) -> crate::model::AgentStatus {
    use crate::model::AgentStatus;
    match value.as_str() {
        Some("blocked") => AgentStatus::Blocked,
        Some("working") => AgentStatus::Working,
        Some("done") => AgentStatus::Done,
        Some("idle") => AgentStatus::Idle,
        Some("error") => AgentStatus::Failed,
        _ => AgentStatus::Unknown,
    }
}

pub(super) fn field_string<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub(super) fn split_where(value: Option<&str>) -> (Option<String>, Option<String>) {
    let Some(where_label) = value else { return (None, None) };
    match where_label.split_once(" / ") {
        Some((space, tab)) => (Some(space.to_owned()), Some(tab.to_owned())),
        None => (Some(where_label.to_owned()), None),
    }
}

fn where_space(terminal: &Value) -> Option<String> {
    let labels = terminal.get("labels").unwrap_or(&Value::Null);
    split_where(field_string(labels, "where")).0
}

pub(super) fn workspace_id_of(terminal: &Value) -> Option<String> {
    let labels = terminal.get("labels").unwrap_or(&Value::Null);
    field_string(labels, "herdr.space")
        .map(str::to_owned)
        .or_else(|| where_space(terminal).map(|space| format!("where:{space}")))
        .or_else(|| field_string(terminal, "address").map(|address| format!("core:{address}")))
}

pub(crate) fn tab_id_of(terminal: &Value) -> Option<String> {
    let labels = terminal.get("labels").unwrap_or(&Value::Null);
    field_string(labels, "herdr.tab")
        .map(str::to_owned)
        .or_else(|| {
            // Two workspaces may share the same `where` label; without the
            // workspace component their fallback tab ids collide and a close
            // in one workspace removed the other workspace's pane.
            let space = workspace_id_of(terminal)?;
            field_string(labels, "where").map(|value| {
                // Length/escaping must be unambiguous: `one:two` + `Same / Tab`
                // and `one` + `two:Same / Tab` previously produced the same id.
                format!(
                    "where:{}:{}",
                    escape_where_component(&space),
                    escape_where_component(value),
                )
            })
        })
        .or_else(|| field_string(terminal, "address").map(str::to_owned))
}

fn escape_where_component(value: &str) -> String {
    value.replace('%', "%25").replace(':', "%3A")
}

pub fn translate_snapshot(
    seq: i64,
    terminals: &[Value],
    version: Option<String>,
    focus: Option<&CoreFocus>,
    read_panes: &HashMap<String, CoreReadMark>,
) -> crate::model::SessionSnapshot {
    let mut workspaces = Vec::<Workspace>::new();
    let mut workspace_indices = HashMap::<String, usize>::new();
    let mut tab_indices = HashMap::<(String, String), usize>::new();

    for terminal in in_display_order(terminals) {
        let Some(address) = field_string(terminal, "address") else { continue };
        let labels = terminal.get("labels").unwrap_or(&Value::Null);
        let (where_space, where_tab) = split_where(field_string(labels, "where"));
        let workspace_id = workspace_id_of(terminal).unwrap_or_else(|| format!("core:{address}"));
        let workspace_label = field_string(labels, "herdr.space_label")
            .map(str::to_owned)
            .or(where_space)
            .unwrap_or_else(|| terminal.get("name").and_then(Value::as_str).unwrap_or(address).to_owned());
        let tab_id = tab_id_of(terminal).unwrap_or_else(|| address.to_owned());
        let tab_label = field_string(labels, "herdr.tab_label")
            .map(str::to_owned)
            .or(where_tab)
            .unwrap_or_else(|| terminal.get("name").and_then(Value::as_str).unwrap_or(address).to_owned());
        let pane = translate_pane(terminal, address, &workspace_id, &tab_id, seq, read_panes.get(address));
        let status_value = pane.status;

        let workspace_index = *workspace_indices.entry(workspace_id.clone()).or_insert_with(|| {
            let index = workspaces.len();
            workspaces.push(Workspace {
                id: workspace_id.clone(),
                label: workspace_label,
                path: pane.cwd.clone(),
                home: None,
                number: index as i64 + 1,
                status: AgentStatus::Unknown,
                focused: false,
                active_tab_id: None,
                tabs: Vec::new(),
                tokens: BTreeMap::new(),
            });
            index
        });
        let workspace = &mut workspaces[workspace_index];
        let tab_key = (workspace_id.clone(), tab_id.clone());
        let tab_index = *tab_indices.entry(tab_key).or_insert_with(|| {
            let index = workspace.tabs.len();
            let number = field_string(labels, "where")
                .and_then(|value| value.rsplit_once(" / ").map(|(_, suffix)| suffix))
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(index as i64 + 1);
            workspace.tabs.push(Tab {
                id: tab_id.clone(),
                workspace_id: workspace_id.clone(),
                label: tab_label,
                number,
                status: AgentStatus::Unknown,
                focused: false,
                panes: Vec::new(),
            });
            index
        });
        let tab = &mut workspace.tabs[tab_index];
        tab.status = AgentStatus::roll_up([tab.status, status_value]).unwrap_or(status_value);
        tab.panes.push(pane);
        workspace.status = AgentStatus::roll_up([workspace.status, status_value]).unwrap_or(status_value);
    }

    // A closed pane/tab must not leave a dangling focus in the snapshot.
    let focus = focus.filter(|focus| {
        terminals.iter().any(|terminal| {
            terminal.get("address").and_then(Value::as_str) == Some(focus.pane_id.as_str())
        })
    });
    if let Some(focus) = focus {
        mark_focus(&mut workspaces, focus);
    }
    SessionSnapshot {
        revision: seq,
        seq,
        captured_at: Some(crate::cache::now_rfc3339()),
        herdr: HerdrInfo { version, protocol: Some(1), binary: Some("herdr-core".to_owned()) },
        update: HerdrUpdate::default(),
        focus: Focus {
            workspace_id: focus.map(|f| f.workspace_id.clone()),
            tab_id: focus.map(|f| f.tab_id.clone()),
            pane_id: focus.map(|f| f.pane_id.clone()),
        },
        workspaces,
    }
}

/// Terminals in the order the phone shows them.
fn in_display_order(terminals: &[Value]) -> impl Iterator<Item = &Value> {
    // Order labels live on terminals, but a space/tab may gain a terminal
    // after the move (no label on the newcomer). Aggregate at the group level
    // so the whole space/tab keeps its position.
    let mut space_orders: HashMap<String, i64> = HashMap::new();
    let mut tab_orders: HashMap<String, i64> = HashMap::new();
    for terminal in terminals {
        let labels = terminal.get("labels").unwrap_or(&Value::Null);
        if let Some(id) = workspace_id_of(terminal) {
            let order = order_label(labels, SPACE_ORDER_LABEL);
            space_orders.entry(id).and_modify(|value| *value = (*value).min(order)).or_insert(order);
        }
        if let Some(id) = tab_id_of(terminal) {
            let order = order_label(labels, TAB_ORDER_LABEL);
            tab_orders.entry(id).and_modify(|value| *value = (*value).min(order)).or_insert(order);
        }
    }
    let mut ordered: Vec<(usize, &Value)> = terminals.iter().enumerate().collect();
    ordered.sort_by_key(|(index, terminal)| {
        let space = workspace_id_of(terminal)
            .and_then(|id| space_orders.get(&id).copied())
            .unwrap_or(i64::MAX);
        let tab = tab_id_of(terminal)
            .and_then(|id| tab_orders.get(&id).copied())
            .unwrap_or(i64::MAX);
        (space, tab, *index)
    });
    ordered.into_iter().map(|(_, terminal)| terminal)
}

fn translate_pane(terminal: &Value, address: &str, workspace_id: &str, tab_id: &str, seq: i64, read: Option<&CoreReadMark>) -> Pane {
    let mut status_value = terminal.pointer("/status/state").map(status).unwrap_or(AgentStatus::Unknown);
    // Core's `done` is an unseen completion (it has no focus/seen RPC).
    // Present only the completion this daemon actually read as idle; a
    // later completion has a new identity and stays done.
    if status_value == AgentStatus::Done
        && read.is_some_and(|mark| mark.matches(terminal))
    {
        status_value = AgentStatus::Idle;
    }
    // Core `Status.app` is the OSC 7501 app identity consumed by AgentMatrix.
    // `foreground.name` is any process (e.g. `sleep`), not an agent kind.
    let agent = terminal.pointer("/status/app").and_then(Value::as_str)
        .map(str::trim)
        .filter(|app| !app.is_empty())
        .map(str::to_owned);
    let title = field_string(terminal, "title").map(str::to_owned);
    let wheel_rows_per_event = crate::agent_config::wheel_rows_per_event(agent.as_deref());
    Pane {
        id: address.to_owned(),
        tab_id: tab_id.to_owned(),
        workspace_id: workspace_id.to_owned(),
        label: terminal.get("name").and_then(Value::as_str).map(str::to_owned),
        title,
        agent,
        status: status_value,
        cwd: field_string(terminal, "cwd").map(str::to_owned),
        terminal_id: Some(address.to_owned()),
        focused: false,
        revision: seq,
        tokens: BTreeMap::new(),
        // The core protocol exposes PTY data only: there is no host
        // scrollback offset to report.
        scroll: None,
        wheel_rows_per_event,
    }
}

fn mark_focus(workspaces: &mut [Workspace], focus: &CoreFocus) {
    for workspace in workspaces {
        workspace.focused = workspace.id == focus.workspace_id;
        if workspace.id == focus.workspace_id {
            workspace.active_tab_id = Some(focus.tab_id.clone());
        }
        for tab in &mut workspace.tabs {
            tab.focused = tab.id == focus.tab_id;
            for pane in &mut tab.panes {
                pane.focused = pane.id == focus.pane_id;
            }
        }
    }
}

pub fn locations(terminals: &[Value]) -> HashMap<String, (String, String)> {
    terminals.iter().filter_map(|terminal| {
        let address = field_string(terminal, "address")?;
        let workspace = workspace_id_of(terminal).unwrap_or_else(|| format!("core:{address}"));
        let tab = tab_id_of(terminal).unwrap_or_else(|| address.to_owned());
        Some((address.to_owned(), (workspace, tab)))
    }).collect()
}

pub fn translate_event(message: &Value, locations: &HashMap<String, (String, String)>) -> Option<crate::model::SemanticEvent> {
    use crate::model::SemanticEvent;
    let params = message.get("params").unwrap_or(message);
    let event_type = field_string(params, "type")?;
    let seq = params.get("seq").and_then(Value::as_i64).unwrap_or(0);
    let terminal = field_string(params, "terminal");
    let data = params.get("data").unwrap_or(&Value::Null);
    let (workspace_id, tab_id, pane_id) = terminal.map(|id| {
        let location = locations.get(id);
        (location.map(|v| v.0.clone()), location.map(|v| v.1.clone()), Some(id.to_owned()))
    }).unwrap_or((None, None, None));
    let (kind, status, label) = match event_type {
        "created" => ("pane.created", None, None),
        "removed" | "finished" => ("pane.closed", None, None),
        "lost" | "restarted" | "labels" => ("snapshot.required", None, None),
        "status" => {
            let state = data.pointer("/status/state")
                .or_else(|| data.get("state"))
                .or_else(|| data.get("status"));
            ("pane.status_changed", state.map(status).filter(|value| *value != crate::model::AgentStatus::Unknown), None)
        }
        "title" => ("pane.title_changed", None, data.get("title").and_then(Value::as_str).map(str::to_owned)),
        _ => ("core.event", None, None),
    };
    Some(SemanticEvent {
        seq,
        kind: kind.to_owned(),
        at: crate::cache::now_rfc3339(),
        workspace_id,
        tab_id,
        pane_id,
        status,
        label,
        message: None,
        revision: None,
        detail: Some(data.clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_translates_core_terminals_to_spaces_tabs_and_panes() {
        let snapshot = translate_snapshot(17, &[json!({
            "address":"t7", "cwd":"/work", "title":"Codex", "state":"live", "turn":3,
            "status":{"state":"working","app":"codex"},
            "labels":{"herdr.space":"space-1","herdr.tab":"tab-1","where":"Project / 2"}
        })], Some("0.1.14".to_owned()), None, &std::collections::HashMap::new());
        assert_eq!(snapshot.seq, 17);
        assert_eq!(snapshot.workspaces[0].id, "space-1");
        assert_eq!(snapshot.workspaces[0].label, "Project");
        assert_eq!(snapshot.workspaces[0].tabs[0].id, "tab-1");
        assert_eq!(snapshot.workspaces[0].tabs[0].label, "2");
        assert_eq!(snapshot.workspaces[0].tabs[0].panes[0].terminal_id.as_deref(), Some("t7"));
        assert_eq!(snapshot.workspaces[0].tabs[0].panes[0].status, crate::model::AgentStatus::Working);
        assert_eq!(snapshot.workspaces[0].tabs[0].panes[0].agent.as_deref(), Some("codex"));
    }

    #[test]
    fn core_foreground_process_is_not_mistaken_for_agent() {
        // Regression for bug class #2: `foreground.name` may be `sleep`, a shell,
        // or any other command; only the Status.app field selects AgentMatrix routing.
        let snapshot = translate_snapshot(18, &[json!({
            "address":"t8", "cwd":"/work", "state":"live",
            "foreground":{"name":"sleep"}, "status":null
        })], None, None, &std::collections::HashMap::new());
        assert_eq!(snapshot.workspaces[0].tabs[0].panes[0].agent, None);
    }

    #[test]
    fn event_translation_maps_status_and_structure() {
        let location = HashMap::from([("t7".to_owned(), ("space-1".to_owned(), "tab-1".to_owned()))]);
        let status = translate_event(&json!({"method":"event","params":{"seq":18,"terminal":"t7","type":"status","data":{"status":{"state":"blocked","app":"pi"}}}}), &location).unwrap();
        assert_eq!(status.kind, "pane.status_changed");
        assert_eq!(status.workspace_id.as_deref(), Some("space-1"));
        assert_eq!(status.status, Some(crate::model::AgentStatus::Blocked));
        assert_eq!(status.detail.as_ref().and_then(|detail| detail.pointer("/status/app")).and_then(Value::as_str), Some("pi"));
        let created = translate_event(&json!({"params":{"seq":19,"terminal":"t8","type":"created","data":{}}}), &location).unwrap();
        assert_eq!(created.kind, "pane.created");
    }

    #[test]
    fn snapshot_sorts_spaces_and_tabs_by_order_labels() {
        let terminals = vec![
            json!({"address":"t1","labels":{"herdr.space":"a","herdr.space_label":"A","herdr.tab":"a1","herdr.tab_label":"1","herdr.space_order":2,"herdr.tab_order":2}}),
            json!({"address":"t2","labels":{"herdr.space":"b","herdr.space_label":"B","herdr.tab":"b1","herdr.tab_label":"1","herdr.space_order":0,"herdr.tab_order":0}}),
            json!({"address":"t3","labels":{"herdr.space":"b","herdr.space_label":"B","herdr.tab":"b2","herdr.tab_label":"2","herdr.space_order":0,"herdr.tab_order":1}}),
            json!({"address":"t4","labels":{"herdr.space":"a","herdr.space_label":"A","herdr.tab":"a2","herdr.tab_label":"2","herdr.space_order":2,"herdr.tab_order":0}}),
        ];
        let snapshot = translate_snapshot(1, &terminals, None, None, &std::collections::HashMap::new());
        let spaces: Vec<_> = snapshot.workspaces.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(spaces, ["B", "A"]);
        let a_tabs: Vec<_> = snapshot.workspaces[1].tabs.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(a_tabs, ["a2", "a1"]);
        let b_tabs: Vec<_> = snapshot.workspaces[0].tabs.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(b_tabs, ["b1", "b2"]);
    }

    #[test]
    fn where_only_terminals_group_into_one_workspace() {
        let terminals = vec![
            json!({"address":"t1","labels":{"where":"Project / 1"}}),
            json!({"address":"t2","labels":{"where":"Project / 1"}}),
            json!({"address":"t3","labels":{"where":"Project / 2"}}),
        ];
        let snapshot = translate_snapshot(1, &terminals, None, None, &std::collections::HashMap::new());
        assert_eq!(snapshot.workspaces.len(), 1);
        assert_eq!(snapshot.workspaces[0].id, "where:Project");
        assert_eq!(snapshot.workspaces[0].tabs.len(), 2);
        assert_eq!(snapshot.workspaces[0].tabs[0].panes.len(), 2);
        assert_eq!(snapshot.workspaces[0].tabs[1].panes.len(), 1);
    }

    #[test]
    fn focused_done_pane_is_presented_as_read() {
        let terminals = vec![json!({
            "address":"t1", "turn":1, "status_ms":100,
            "status":{"state":"done","app":"omp"},
            "labels":{"herdr.space":"s1","herdr.tab":"tab1"}
        })];
        let read = std::collections::HashMap::from([(
            "t1".to_owned(),
            CoreReadMark::for_terminal(&terminals[0]).expect("done terminal has a mark"),
        )]);
        let snapshot = translate_snapshot(1, &terminals, None, None, &read);
        assert_eq!(snapshot.workspaces[0].tabs[0].panes[0].status, crate::model::AgentStatus::Idle);
        let unread = translate_snapshot(1, &terminals, None, None, &std::collections::HashMap::new());
        assert_eq!(unread.workspaces[0].tabs[0].panes[0].status, crate::model::AgentStatus::Done);

        // A new completion on the same pane id must not inherit the old read
        // mark: this is the subscriber-independent fix.
        let next = vec![json!({
            // Same turn as the read completion; only status_ms changed.
            "address":"t1", "turn":1, "status_ms":200,
            "status":{"state":"done","app":"omp"},
            "labels":{"herdr.space":"s1","herdr.tab":"tab1"}
        })];
        let next_snapshot = translate_snapshot(2, &next, None, None, &read);
        assert_eq!(
            next_snapshot.workspaces[0].tabs[0].panes[0].status,
            crate::model::AgentStatus::Done,
        );
    }

    #[test]
    fn snapshot_marks_core_focus_on_workspace_tab_and_pane() {
        let terminals = vec![json!({
            "address":"t1", "labels":{"herdr.space":"s1","herdr.tab":"tab1","herdr.space_label":"S","herdr.tab_label":"1"}
        })];
        let focus = CoreFocus {
            workspace_id: "s1".into(),
            tab_id: "tab1".into(),
            pane_id: "t1".into(),
        };
        let snapshot = translate_snapshot(1, &terminals, None, Some(&focus), &std::collections::HashMap::new());
        assert!(snapshot.workspaces[0].focused);
        assert_eq!(snapshot.workspaces[0].active_tab_id.as_deref(), Some("tab1"));
        assert!(snapshot.workspaces[0].tabs[0].focused);
        assert!(snapshot.workspaces[0].tabs[0].panes[0].focused);
        assert_eq!(snapshot.focus.workspace_id.as_deref(), Some("s1"));
        assert_eq!(snapshot.focus.tab_id.as_deref(), Some("tab1"));
        assert_eq!(snapshot.focus.pane_id.as_deref(), Some("t1"));
    }
}
