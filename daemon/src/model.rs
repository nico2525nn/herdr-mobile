use serde::{Deserialize, Serialize};

/// Wire protocol generation implemented by this daemon. The Android client compares it
/// against its own and reports `protocol_mismatch` instead of misbehaving.
pub const PROTOCOL: i64 = 1;

// ---------------------------------------------------------------------------
// Android-facing model (camelCase). Mirrors
// core-model/.../SessionSnapshot.kt field for field.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentStatus {
    Blocked,
    Working,
    Done,
    Idle,
    Failed,
    #[default]
    Unknown,
}

impl AgentStatus {
    pub fn priority(self) -> u32 {
        match self {
            AgentStatus::Failed => 600,
            AgentStatus::Blocked => 500,
            AgentStatus::Working => 400,
            AgentStatus::Done => 300,
            AgentStatus::Idle => 200,
            AgentStatus::Unknown => 100,
        }
    }

    pub fn from_wire(value: Option<&str>) -> AgentStatus {
        match value {
            Some("blocked") => AgentStatus::Blocked,
            Some("working") => AgentStatus::Working,
            Some("done") => AgentStatus::Done,
            Some("idle") => AgentStatus::Idle,
            Some("failed") => AgentStatus::Failed,
            _ => AgentStatus::Unknown,
        }
    }

    pub fn as_wire(self) -> &'static str {
        match self {
            AgentStatus::Blocked => "blocked",
            AgentStatus::Working => "working",
            AgentStatus::Done => "done",
            AgentStatus::Idle => "idle",
            AgentStatus::Failed => "failed",
            AgentStatus::Unknown => "unknown",
        }
    }

    pub fn roll_up(statuses: impl IntoIterator<Item = AgentStatus>) -> Option<AgentStatus> {
        statuses.into_iter().max_by_key(|s| s.priority())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pane {
    pub id: String,
    pub tab_id: String,
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default)]
    pub status: AgentStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_id: Option<String>,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub tokens: std::collections::BTreeMap<String, String>,
    /// Herdr's host-scroll viewport for this pane, when the server reports it.
    /// Absent for panes without host scrollback (main-screen TUIs often keep
    /// none) and for the herdr-core backend, which exposes no such state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll: Option<ScrollInfo>,
    /// Rows advanced by one SGR wheel notch when the agent's host config
    /// overrides the client's audited default (currently OpenCode's
    /// `scroll.speed`). Absent means "use the built-in matrix".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wheel_rows_per_event: Option<f64>,
}

/// Absolute host-scroll position, in rows from the live bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollInfo {
    #[serde(default)]
    pub offset_from_bottom: u64,
    #[serde(default)]
    pub max_offset_from_bottom: u64,
    #[serde(default)]
    pub viewport_rows: u32,
}

impl ScrollInfo {
    /// True when herdr has scrollback for this pane, i.e. `pane.scroll` can
    /// move the view at all.
    pub fn has_scrollback(self) -> bool {
        self.max_offset_from_bottom > 0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tab {
    pub id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub status: AgentStatus,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub panes: Vec<Pane>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<String>,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub status: AgentStatus,
    #[serde(default)]
    pub focused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab_id: Option<String>,
    #[serde(default)]
    pub tabs: Vec<Tab>,
    #[serde(default)]
    pub tokens: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Focus {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HerdrInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HerdrUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Epoch seconds of the last completed latest.json fetch (0 = never).
    #[serde(default)]
    pub last_checked_at: i64,
    /// Cached manifest notes for `latest_version`, unformatted markdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSnapshot {
    pub revision: i64,
    pub seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_at: Option<String>,
    #[serde(default)]
    pub herdr: HerdrInfo,
    #[serde(default)]
    pub update: HerdrUpdate,
    #[serde(default)]
    pub focus: Focus,
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
}

impl SessionSnapshot {
    /// A Rex-backed snapshot: `revision` mirrors the hub seq it was cut at.
    pub fn rex(seq: i64, workspaces: Vec<Workspace>) -> SessionSnapshot {
        SessionSnapshot {
            revision: seq,
            seq,
            captured_at: Some(crate::cache::now_rfc3339()),
            herdr: HerdrInfo { version: None, protocol: None, binary: Some("rex".to_owned()) },
            update: HerdrUpdate::default(),
            focus: Focus::default(),
            workspaces,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SemanticEvent {
    pub seq: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<AgentStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<serde_json::Value>,
}

impl SemanticEvent {
    /// An event about the stream itself (`stream.ready`, `snapshot.required`).
    pub fn stream(kind: &str, seq: i64, revision: i64) -> SemanticEvent {
        SemanticEvent {
            seq,
            kind: kind.to_owned(),
            at: crate::cache::now_rfc3339(),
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
}

// ---------------------------------------------------------------------------
// Herdr-facing model (snake_case, maximally tolerant).
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Deserialize)]
pub struct HerdrWorkspace {
    #[serde(default)]
    pub workspace_id: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub active_tab_id: Option<String>,
    #[serde(default)]
    pub agent_status: Option<String>,
    #[serde(default)]
    pub tokens: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct HerdrTab {
    #[serde(default)]
    pub tab_id: String,
    #[serde(default)]
    pub workspace_id: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub agent_status: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct HerdrPane {
    #[serde(default)]
    pub pane_id: String,
    #[serde(default)]
    pub tab_id: String,
    #[serde(default)]
    pub workspace_id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub terminal_title: Option<String>,
    #[serde(default)]
    pub terminal_title_stripped: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub agent_status: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub foreground_cwd: Option<String>,
    #[serde(default)]
    pub terminal_id: Option<String>,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub tokens: std::collections::BTreeMap<String, String>,
    /// Viewport/scrollback state; `None` for herdr builds that omit it.
    #[serde(default)]
    pub scroll: Option<HerdrScroll>,
}

/// Herdr's snake_case pane `scroll` object (also returned by `pane.get` and
/// `pane.scroll`).
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct HerdrScroll {
    #[serde(default)]
    pub offset_from_bottom: u64,
    #[serde(default)]
    pub max_offset_from_bottom: u64,
    #[serde(default)]
    pub viewport_rows: u64,
}

impl From<HerdrScroll> for ScrollInfo {
    fn from(scroll: HerdrScroll) -> ScrollInfo {
        ScrollInfo {
            offset_from_bottom: scroll.offset_from_bottom,
            max_offset_from_bottom: scroll.max_offset_from_bottom,
            viewport_rows: scroll.viewport_rows.min(u32::MAX as u64) as u32,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct HerdrSnapshot {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub protocol: Option<i64>,
    #[serde(default)]
    pub focused_workspace_id: Option<String>,
    #[serde(default)]
    pub focused_tab_id: Option<String>,
    #[serde(default)]
    pub focused_pane_id: Option<String>,
    #[serde(default)]
    pub workspaces: Vec<HerdrWorkspace>,
    #[serde(default)]
    pub tabs: Vec<HerdrTab>,
    #[serde(default)]
    pub panes: Vec<HerdrPane>,
}

/// `https://herdr.dev/latest.json` projection: only what the update pill needs.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HerdrManifest {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Strip a leading `v` so `0.9.5` and `v0.9.5` compare equal.
pub fn normalize_version(raw: &str) -> &str {
    raw.strip_prefix('v').unwrap_or(raw)
}

/// True when `latest` is a strictly newer dotted version than `current`.
/// Unparseable input compares lexicographically as a last resort — never panics.
pub fn version_is_newer(current: &str, latest: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        normalize_version(v)
            .split('.')
            .map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>())
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect()
    }
    let (a, b) = (parts(current), parts(latest));
    let n = a.len().max(b.len());
    for i in 0..n {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return y > x;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_round_trip() {
        for (wire, status) in [
            ("blocked", AgentStatus::Blocked),
            ("working", AgentStatus::Working),
            ("done", AgentStatus::Done),
            ("idle", AgentStatus::Idle),
            ("failed", AgentStatus::Failed),
            ("unknown", AgentStatus::Unknown),
        ] {
            assert_eq!(AgentStatus::from_wire(Some(wire)), status);
            assert_eq!(status.as_wire(), wire);
        }
        assert_eq!(AgentStatus::from_wire(None), AgentStatus::Unknown);
    }

    #[test]
    fn roll_up_order() {
        use AgentStatus::*;
        assert_eq!(AgentStatus::roll_up([Idle, Working, Blocked]), Some(Blocked));
        assert_eq!(AgentStatus::roll_up([Done, Working, Idle]), Some(Working));
        assert_eq!(AgentStatus::roll_up([Idle, Done]), Some(Done));
        assert_eq!(AgentStatus::roll_up([Unknown, Idle]), Some(Idle));
        assert_eq!(AgentStatus::roll_up([Unknown]), Some(Unknown));
        let empty: Vec<AgentStatus> = vec![];
        assert_eq!(AgentStatus::roll_up(empty), None);
    }

    #[test]
    fn serialization_is_camel_case() {
        let pane = Pane {
            id: "w1:p1".into(),
            tab_id: "w1:t1".into(),
            workspace_id: "w1".into(),
            label: None,
            title: Some("t".into()),
            agent: Some("codex".into()),
            status: AgentStatus::Idle,
            cwd: None,
            terminal_id: Some("term_x".into()),
            focused: false,
            revision: 3,
            tokens: Default::default(),
            scroll: None,
            wheel_rows_per_event: None,
        };
        let v = serde_json::to_value(&pane).unwrap();
        assert_eq!(v["tabId"], "w1:t1");
        assert_eq!(v["workspaceId"], "w1");
        assert_eq!(v["terminalId"], "term_x");
        assert!(v.get("label").is_none());
        assert_eq!(v["status"], "idle");
        // Panes without host scroll state must not grow a null field.
        assert!(v.get("scroll").is_none());
    }

    #[test]
    fn pane_scroll_serializes_as_camel_case() {
        let pane = Pane {
            id: "w1:p1".into(),
            tab_id: "w1:t1".into(),
            workspace_id: "w1".into(),
            label: None,
            title: None,
            agent: None,
            status: AgentStatus::Idle,
            cwd: None,
            terminal_id: None,
            focused: true,
            revision: 1,
            tokens: Default::default(),
            scroll: Some(ScrollInfo {
                offset_from_bottom: 12,
                max_offset_from_bottom: 400,
                viewport_rows: 52,
            }),
            wheel_rows_per_event: None,
        };
        let v = serde_json::to_value(&pane).unwrap();
        assert_eq!(v["scroll"]["offsetFromBottom"], 12);
        assert_eq!(v["scroll"]["maxOffsetFromBottom"], 400);
        assert_eq!(v["scroll"]["viewportRows"], 52);
        assert!(pane.scroll.unwrap().has_scrollback());
    }

    #[test]
    fn version_compare_semver_like() {
        assert!(version_is_newer("0.9.3", "0.9.5"));
        assert!(version_is_newer("0.9.9", "0.10.0"));
        assert!(version_is_newer("v0.9.3", "0.9.5"));
        assert!(!version_is_newer("0.9.5", "0.9.5"));
        assert!(!version_is_newer("0.9.5", "0.9.3"));
        assert!(!version_is_newer("0.9.5", "garbage"));
    }
}

/// The phone's DTOs are written by hand in `core-model`. These samples set
/// every field; `WireContractTest.kt` decodes the same files strictly, so a
/// field added, renamed or dropped on one side only fails a test there or
/// here. Regenerate with `UPDATE_CONTRACT=1 cargo test wire_contract`.
#[cfg(test)]
mod wire_contract {
    use super::*;

    fn check(name: &str, value: &impl Serialize) {
        let path = format!("{}/../core-model/src/test/resources/contract/{name}.json", env!("CARGO_MANIFEST_DIR"));
        let ours = serde_json::to_value(value).unwrap();
        if std::env::var_os("UPDATE_CONTRACT").is_some() {
            std::fs::write(&path, serde_json::to_string_pretty(&ours).unwrap() + "\n").unwrap();
        }
        let shared: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(ours, shared, "{name}.json no longer matches the daemon's model");
    }

    // No `..Default::default()` here: a new field must be given a value.
    fn snapshot() -> SessionSnapshot {
        let text = |value: &str| Some(value.to_owned());
        let pane = Pane {
            id: "w1:p1".into(),
            tab_id: "w1:t1".into(),
            workspace_id: "w1".into(),
            label: text("build"),
            title: text("cargo test"),
            agent: text("codex"),
            status: AgentStatus::Working,
            cwd: text("/home/me/app"),
            terminal_id: text("term_a"),
            focused: true,
            revision: 26,
            tokens: [("k".to_owned(), "v".to_owned())].into(),
            scroll: Some(ScrollInfo { offset_from_bottom: 7, max_offset_from_bottom: 400, viewport_rows: 52 }),
            wheel_rows_per_event: Some(1.5),
        };
        let quiet = Pane { id: "w1:p2".into(), status: AgentStatus::Failed, focused: false, scroll: None, ..pane.clone() };
        let tab = Tab {
            id: "w1:t1".into(),
            workspace_id: "w1".into(),
            label: "agents".into(),
            number: 2,
            status: AgentStatus::Failed,
            focused: true,
            panes: vec![pane, quiet],
        };
        let workspace = Workspace {
            id: "w1".into(),
            label: "app".into(),
            path: text("/home/me/app"),
            home: text("/home/me"),
            number: 1,
            status: AgentStatus::Failed,
            focused: true,
            active_tab_id: text("w1:t1"),
            tabs: vec![tab],
            tokens: [("w".to_owned(), "x".to_owned())].into(),
        };
        SessionSnapshot {
            revision: 1831,
            seq: 90210,
            captured_at: text("2026-12-26T00:00:00+00:00"),
            herdr: HerdrInfo { version: text("0.9.5"), protocol: Some(22), binary: text("/bin/herdr") },
            update: HerdrUpdate { latest_version: text("0.9.6"), error: text("offline"), last_checked_at: 1_766_700_000, notes: text("- fixes") },
            focus: Focus { workspace_id: text("w1"), tab_id: text("w1:t1"), pane_id: text("w1:p1") },
            workspaces: vec![workspace],
        }
    }

    #[test]
    fn snapshot_matches_the_shared_sample() {
        check("snapshot", &snapshot());
    }

    #[test]
    fn status_hash_matches_the_shared_sample() {
        check("status-hash", &crate::cache::status_hash_of(&snapshot()));
    }

    #[test]
    fn event_matches_the_shared_sample() {
        let text = |value: &str| Some(value.to_owned());
        check(
            "event",
            &SemanticEvent {
                seq: 18,
                kind: "pane.status_changed".into(),
                at: "2026-12-26T00:00:00+00:00".into(),
                workspace_id: text("w1"),
                tab_id: text("w1:t1"),
                pane_id: text("w1:p1"),
                status: Some(AgentStatus::Blocked),
                label: text("agents"),
                message: text("needs approval"),
                revision: Some(1832),
                detail: Some(serde_json::json!({"hash": "cbf29ce484222325"})),
            },
        );
    }
}
