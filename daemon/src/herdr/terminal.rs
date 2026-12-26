use anyhow::{Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tracing::{debug, warn};

use crate::herdr::HerdrClient;
use crate::scroll_policy::{PageGesture, ScrollAction};

/// One `herdr terminal session control` child: NDJSON on stdin/stdout.
///
/// Stdout records:
/// - `{"type":"terminal.frame","bytes":"<base64 ANSI>",...}`
/// - `{"type":"terminal.closed","reason":"..."}`
/// - `{"error":{...}}`
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChildRecord {
    Frame(Vec<u8>),
    Closed(String),
}

pub struct TerminalChild {
    child: Child,
    stdin: ChildStdin,
    stdout_lines: tokio::io::Lines<BufReader<ChildStdout>>,
    pub pane_id: String,
    pub cols: u32,
    pub rows: u32,
    page_gesture: PageGesture,
}

impl TerminalChild {
    pub async fn spawn(
        herdr: &HerdrClient,
        pane_id: &str,
        takeover: bool,
        cols: u32,
        rows: u32,
    ) -> Result<TerminalChild> {
        let mut cmd = tokio::process::Command::new(&herdr.herdr_bin);
        // The child resolves Herdr through its own env, NOT our --herdr-socket
        // flag: without this a daemon pointed at a non-default session (dev /
        // sandbox) spawns children into the DEFAULT session and every attach
        // fails with "terminal target not found".
        cmd.env("HERDR_SOCKET_PATH", herdr.socket_path());
        cmd.arg("terminal")
            .arg("session")
            .arg("control")
            .arg(pane_id);
        if takeover {
            cmd.arg("--takeover");
        }
        cmd.arg("--cols")
            .arg(cols.to_string())
            .arg("--rows")
            .arg(rows.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn().with_context(|| {
            format!("cannot spawn `{bin} terminal session control`", bin = herdr.herdr_bin)
        })?;
        let stdin = child.stdin.take().context("terminal child has no stdin")?;
        let stdout = child.stdout.take().context("terminal child has no stdout")?;
        Ok(TerminalChild {
            child,
            stdin,
            stdout_lines: BufReader::new(stdout).lines(),
            pane_id: pane_id.to_string(),
            cols,
            rows,
            page_gesture: PageGesture::default(),
        })
    }

    async fn send_line(&mut self, value: &Value) -> Result<()> {
        let mut line = serde_json::to_string(value).context("cannot encode terminal command")?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .await
            .context("terminal child stdin broke")?;
        self.stdin.flush().await?;
        Ok(())
    }

    pub async fn send_input_text(&mut self, text: &str) -> Result<()> {
        self.send_line(&json!({"type": "terminal.input", "text": text})).await
    }

    pub async fn send_input_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        self.send_line(&json!({"type": "terminal.input", "bytes": encoded})).await
    }

    pub async fn send_scroll(&mut self, action: ScrollAction) -> Result<()> {
        let (direction, lines, source) = match action {
            // source=page_key (not the wheel default): main-screen TUIs like
            // codex keep no host scrollback (ghostty max_offset=0) — wheel
            // would no-op. page_key sends PGUP/PGDN bytes when the app handles
            // scrolling itself, else falls back to host offset.
            //
            // Herdr counts `lines` in PAGES here, while the client speaks
            // ROWS: divide by the attach grid so a 3-row swipe does not jump
            // three screens.
            ScrollAction::PageKey { up, rows } => {
                let pages = self.page_gesture.pages(up, rows, self.rows, std::time::Instant::now());
                (if up { "up" } else { "down" }, pages, "page_key")
            }
            // Wheel-routed apps (mouse tracking / AgentMatrix) get the wheel
            // source, which Herdr turns into SGR wheel reports.
            ScrollAction::Wheel { notches } => {
                let lines = notches.unsigned_abs().min(u32::MAX as u64) as u32;
                (if notches < 0 { "up" } else { "down" }, lines, "wheel")
            }
            ScrollAction::Ignore => return Ok(()),
        };
        if lines == 0 {
            return Ok(());
        }
        self.send_line(
            &json!({"type": "terminal.scroll", "direction": direction, "lines": lines, "source": source}),
        )
        .await
    }

    pub async fn send_resize(&mut self, cols: u32, rows: u32) -> Result<()> {
        self.cols = cols;
        self.rows = rows;
        self.send_line(&json!({"type": "terminal.resize", "cols": cols, "rows": rows})).await
    }

    pub async fn send_mouse(&mut self, action: &str, button: &str, column: u32, row: u32) -> Result<()> {
        self.send_line(
            &json!({"type": "terminal.mouse", "action": action, "button": button, "column": column, "row": row}),
        )
        .await
    }

    pub async fn send_release(&mut self) -> Result<()> {
        // Best effort: the child may already be gone.
        let _ = self.send_line(&json!({"type": "terminal.release"})).await;
        Ok(())
    }

    /// Next record from the child, or `None` when it exited.
    pub async fn next_record(&mut self) -> Result<Option<ChildRecord>> {
        loop {
            let line = match self.stdout_lines.next_line().await {
                Ok(Some(line)) => line,
                Ok(None) => return Ok(None),
                Err(e) => return Err(e).context("terminal child stdout broke"),
            };
            if line.trim().is_empty() {
                continue;
            }
            match parse_record(&line) {
                Ok(Some(record)) => return Ok(Some(record)),
                Ok(None) => continue,
                Err(e) => {
                    // Herdr {"error":{...}} records (busy/missing pane) are REAL
                    // failures, not ignorable lines: surface them so the caller
                    // can fail the attach instead of hanging on a dead child.
                    let msg = format!("{e:#}");
                    if msg.contains("terminal child error") {
                        return Err(e);
                    }
                    debug!("skipping invalid terminal child line: {e}");
                    continue;
                }
            }
        }
    }

    /// Kill a child whose stdin is known to contain a partial NDJSON record.
    /// Do not write `terminal.release` into that pipe.
    pub async fn kill_now(&mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }

    pub async fn kill(&mut self) {
        // A child that stopped reading stdin must not hold teardown forever.
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            self.send_release(),
        )
        .await;
        // Give release a moment; then force.
        tokio::select! {
            _ = self.child.wait() => {},
            _ = tokio::time::sleep(std::time::Duration::from_millis(400)) => {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(1),
                    self.child.kill(),
                )
                .await
                {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => warn!("cannot kill terminal child for {}: {e:#}", self.pane_id),
                    Err(_) => warn!("timed out killing terminal child for {}", self.pane_id),
                }
            }
        }
    }

    /// True while the child process is still alive. Used to decide whether a final
    /// viewport-restore resize is worth attempting.
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

/// Parse one stdout line. Returns `Ok(None)` for lines that carry no payload.
pub fn parse_record(line: &str) -> Result<Option<ChildRecord>> {
    // Typed decode, not a JSON DOM: this runs for every child frame (one per
    // terminal chunk), and Value built a temporary tree per call.
    let record: ChildRecordJson = serde_json::from_str(line)?;
    if let Some(error) = record.error {
        let code = error.code.as_deref().unwrap_or("terminal_error");
        let message = error.message.as_deref().unwrap_or("terminal child error");
        anyhow::bail!("terminal child error {code}: {message}");
    }
    match record.kind.as_deref() {
        Some("terminal.frame") => {
            let encoded = record.bytes.context("terminal.frame has no bytes")?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .context("terminal.frame bytes are not base64")?;
            Ok(Some(ChildRecord::Frame(bytes)))
        }
        Some("terminal.closed") => Ok(Some(ChildRecord::Closed(
            record.reason.unwrap_or_else(|| "closed".to_string()),
        ))),
        _ => Ok(None),
    }
}

#[derive(serde::Deserialize)]
struct ChildRecordJson {
    #[serde(rename = "type")]
    kind: Option<String>,
    bytes: Option<String>,
    reason: Option<String>,
    error: Option<ChildErrorJson>,
}

#[derive(serde::Deserialize)]
struct ChildErrorJson {
    code: Option<String>,
    message: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frame_and_closed() {
        let frame = parse_record(
            r#"{"type":"terminal.frame","bytes":"G1sxOzEwSA==","encoding":"ansi","full":true,"width":90,"height":30,"seq":1}"#,
        )
        .unwrap()
        .unwrap();
        match frame {
            ChildRecord::Frame(bytes) => assert_eq!(bytes, b"\x1b[1;10H"),
            other => panic!("unexpected {other:?}"),
        }
        let closed = parse_record(r#"{"type":"terminal.closed","reason":"detached"}"#)
            .unwrap()
            .unwrap();
        assert_eq!(closed, ChildRecord::Closed("detached".to_string()));
    }

    #[test]
    fn rejects_error_lines() {
        let err = parse_record(r#"{"error":{"code":"terminal_busy","message":"taken"}}"#);
        assert!(err.is_err());
    }

    #[test]
    fn command_shapes() {
        // Encoder contract: exactly these JSON lines go to the child's stdin.
        assert_eq!(
            serde_json::to_string(&json!({"type": "terminal.input", "text": "x"})).unwrap(),
            r#"{"text":"x","type":"terminal.input"}"#,
        );
        assert_eq!(
            serde_json::to_string(&json!({"type": "terminal.resize", "cols": 90, "rows": 30})).unwrap(),
            r#"{"cols":90,"rows":30,"type":"terminal.resize"}"#,
        );
        assert_eq!(
            serde_json::to_string(&json!({"type": "terminal.scroll", "direction": "up", "lines": 5})).unwrap(),
            r#"{"direction":"up","lines":5,"type":"terminal.scroll"}"#,
        );
        assert_eq!(
            serde_json::to_string(&json!({"type": "terminal.release"})).unwrap(),
            r#"{"type":"terminal.release"}"#,
        );
    }
}
