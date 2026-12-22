//! `rex.data.terminal.v1`: a block's terminal stream.
//!
//! The stream is a Ghostty snapshot followed by everything the program
//! writes, with Rex's own messages spliced in as `ESC _ rex1;<nonce>;<json>
//! ESC \`. [`ApcSplitter`] separates those messages from program output;
//! a `rex1` APC whose nonce doesn't match the channel's is program output
//! (a program printed it) and passes through untouched.

use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

pub const SUBPROTOCOL: &str = "rex.data.terminal.v1";

/// The fixed-size WELCOME that opens every accepted data connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataWelcome {
    pub reconnect_token: [u8; 16],
    pub keep_ms: u32,
    pub nonce: u64,
}

pub fn parse_welcome(frame: &[u8]) -> Result<DataWelcome> {
    if frame.first() != Some(&0x81) {
        let reason = frame.get(1).copied().unwrap_or(0);
        bail!("rex refused the data connection (reason 0x{reason:02x})");
    }
    let Some(welcome) = frame.get(..32) else {
        bail!("short rex data welcome ({} bytes)", frame.len());
    };
    let mut head = [0u8; 32];
    head.copy_from_slice(welcome);
    let mut token = [0u8; 16];
    token.copy_from_slice(&head[1..17]);
    let keep_ms = u32::from_le_bytes([head[20], head[21], head[22], head[23]]);
    let nonce = u64::from_le_bytes([head[24], head[25], head[26], head[27], head[28], head[29], head[30], head[31]]);
    if nonce == 0 {
        bail!("rex data welcome has a zero nonce");
    }
    Ok(DataWelcome { reconnect_token: token, keep_ms, nonce })
}

pub fn hello(ticket: &str) -> Result<Vec<u8>> {
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(ticket.trim_end_matches('='))
        .context("rex data ticket is not base64url")?;
    if raw.len() != 16 {
        bail!("rex data ticket is {} bytes, expected 16", raw.len());
    }
    let mut out = Vec::with_capacity(17);
    out.push(0x01);
    out.extend_from_slice(&raw);
    Ok(out)
}

pub struct DataStream {
    ws: WebSocketStream<UnixStream>,
    pub welcome: DataWelcome,
}

impl DataStream {
    pub async fn open(socket: &Path, ticket: &str) -> Result<DataStream> {
        let mut ws = super::conn::open_ws(socket, "/api/data", SUBPROTOCOL).await?;
        ws.send(Message::Binary(hello(ticket)?.into())).await.context("cannot send rex data hello")?;
        let first = tokio::time::timeout(std::time::Duration::from_secs(10), ws.next())
            .await
            .context("rex data welcome timed out")?
            .ok_or_else(|| anyhow!("rex closed the data connection before welcome"))?
            .context("rex data welcome read failed")?;
        let welcome = match first {
            Message::Binary(bytes) => parse_welcome(&bytes)?,
            other => bail!("unexpected rex data welcome frame: {other:?}"),
        };
        Ok(DataStream { ws, welcome })
    }

    /// The next chunk of stream bytes; `None` when the stream ended.
    pub async fn next(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            match self.ws.next().await {
                Some(Ok(Message::Binary(bytes))) => return Ok(Some(bytes.to_vec())),
                Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) | Some(Ok(Message::Frame(_))) => continue,
                Some(Ok(Message::Text(_))) => continue,
                Some(Ok(Message::Close(_))) | None => return Ok(None),
                Some(Err(error)) => return Err(error.into()),
            }
        }
    }

    pub async fn close(&mut self) {
        let _ = self.ws.close(None).await;
    }
}

/// What the splitter found in a chunk, in stream order.
#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    /// Program output: write it to the terminal.
    Output(Vec<u8>),
    /// A Rex message (`resize`, `theme`, `child_exited`, ...).
    Message(Value),
}

const PREFIX: &[u8] = b"\x1b_rex1;";
const MAX_APC: usize = 1 << 20;

/// Stateful splitter: feed chunks, get pieces. Bytes that might begin a Rex
/// APC are held back until it is clear whether they do.
pub struct ApcSplitter {
    nonce: Vec<u8>,
    held: Vec<u8>,
}

impl ApcSplitter {
    pub fn new(nonce: u64) -> Self {
        ApcSplitter { nonce: nonce.to_string().into_bytes(), held: Vec::new() }
    }

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<Piece> {
        let mut data = std::mem::take(&mut self.held);
        data.extend_from_slice(chunk);
        let mut pieces = Vec::new();
        let mut out: Vec<u8> = Vec::new();
        let mut i = 0;
        while i < data.len() {
            if data[i] != 0x1b {
                // Copy the run up to the next ESC in one go.
                let next = data[i..].iter().position(|&b| b == 0x1b).map(|p| i + p).unwrap_or(data.len());
                out.extend_from_slice(&data[i..next]);
                i = next;
                continue;
            }
            let rest = &data[i..];
            // A prefix of PREFIX at the very end: wait for more bytes.
            if rest.len() < PREFIX.len() {
                if PREFIX.starts_with(rest) {
                    self.held = rest.to_vec();
                    break;
                }
                out.push(0x1b);
                i += 1;
                continue;
            }
            if !rest.starts_with(PREFIX) {
                out.push(0x1b);
                i += 1;
                continue;
            }
            // Find the string terminator ESC \.
            let body_start = PREFIX.len();
            let terminator = rest[body_start..].windows(2).position(|w| w == b"\x1b\\");
            let Some(end) = terminator else {
                if rest.len() > MAX_APC {
                    // Not a Rex message we can hold; let the terminal have it.
                    out.extend_from_slice(rest);
                    i = data.len();
                    continue;
                }
                self.held = rest.to_vec();
                break;
            };
            let body = &rest[body_start..body_start + end];
            let total = body_start + end + 2;
            match split_body(body, &self.nonce) {
                Some(json) => {
                    if !out.is_empty() {
                        pieces.push(Piece::Output(std::mem::take(&mut out)));
                    }
                    pieces.push(Piece::Message(json));
                }
                None => out.extend_from_slice(&rest[..total]),
            }
            i += total;
        }
        if !out.is_empty() {
            pieces.push(Piece::Output(out));
        }
        pieces
    }
}

fn split_body(body: &[u8], nonce: &[u8]) -> Option<Value> {
    let semi = body.iter().position(|&b| b == b';')?;
    if &body[..semi] != nonce {
        return None;
    }
    serde_json::from_slice(&body[semi + 1..]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn apc(nonce: u64, json: &str) -> Vec<u8> {
        format!("\x1b_rex1;{nonce};{json}\x1b\\").into_bytes()
    }

    fn collect(splitter: &mut ApcSplitter, chunks: &[&[u8]]) -> (Vec<u8>, Vec<Value>) {
        let mut output = Vec::new();
        let mut messages = Vec::new();
        for chunk in chunks {
            for piece in splitter.feed(chunk) {
                match piece {
                    Piece::Output(bytes) => output.extend(bytes),
                    Piece::Message(value) => messages.push(value),
                }
            }
        }
        (output, messages)
    }

    #[test]
    fn strips_matching_messages_and_keeps_order() {
        let mut stream = b"hello ".to_vec();
        stream.extend(apc(42, r#"{"type":"resize","cols":80,"rows":24}"#));
        stream.extend_from_slice(b"world\x1b[31m!");
        let mut splitter = ApcSplitter::new(42);
        let pieces = splitter.feed(&stream);
        assert_eq!(pieces, vec![
            Piece::Output(b"hello ".to_vec()),
            Piece::Message(json!({"type":"resize","cols":80,"rows":24})),
            Piece::Output(b"world\x1b[31m!".to_vec()),
        ]);
    }

    #[test]
    fn a_wrong_nonce_is_program_output() {
        let forged = apc(7, r#"{"type":"resize","cols":1,"rows":1}"#);
        let mut splitter = ApcSplitter::new(42);
        let (output, messages) = collect(&mut splitter, &[&forged]);
        assert!(messages.is_empty());
        assert_eq!(output, forged);
    }

    #[test]
    fn every_split_point_gives_the_same_result() {
        let mut stream = b"a\x1b[1mb".to_vec();
        stream.extend(apc(9, r#"{"type":"theme","foreground":"ffffff"}"#));
        stream.extend_from_slice(b"\x1b_other\x1b\\c\x1b");
        stream.extend(apc(9, r#"{"type":"child_exited","exit_code":3}"#));
        let expected = collect(&mut ApcSplitter::new(9), &[&stream]);
        assert_eq!(expected.1.len(), 2);
        for cut in 0..=stream.len() {
            let got = collect(&mut ApcSplitter::new(9), &[&stream[..cut], &stream[cut..]]);
            assert_eq!(got, expected, "cut at {cut}");
        }
        // Byte-at-a-time as well.
        let singles: Vec<&[u8]> = stream.chunks(1).collect();
        assert_eq!(collect(&mut ApcSplitter::new(9), &singles), expected);
    }

    #[test]
    fn welcome_and_hello_round_trip() {
        let mut frame = vec![0x81];
        frame.extend_from_slice(&[7u8; 16]);
        frame.extend_from_slice(&[0, 0, 0]);
        frame.extend_from_slice(&60_000u32.to_le_bytes());
        frame.extend_from_slice(&123u64.to_le_bytes());
        let welcome = parse_welcome(&frame).unwrap();
        assert_eq!(welcome.keep_ms, 60_000);
        assert_eq!(welcome.nonce, 123);
        assert!(parse_welcome(&[0x7f, 0x02]).is_err());
        let hello = hello("Jdpng3SvZc-9kYEyjaji9g").unwrap();
        assert_eq!(hello.len(), 17);
        assert_eq!(hello[0], 0x01);
    }
}
