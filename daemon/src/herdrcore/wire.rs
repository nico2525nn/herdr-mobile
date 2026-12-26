//! Herdr Core's socket formats: JSON lines and framed attachments.

use super::*;

pub(super) const JSON_CHANNEL: u32 = 0;
pub(super) const FRAME_DATA: u8 = 0;
const FRAME_CREDIT: u8 = 1;
pub(super) const FRAME_FACTS: u8 = 2;
pub(super) const FRAME_RESIZE: u8 = 3;
pub(super) const FRAME_FOCUS: u8 = 4;
pub(super) const FRAME_CLOSE: u8 = 5;
const FRAME_HEADER_LEN: usize = 9;
const MAX_FRAME_LEN: usize = 16 * 1024 * 1024;
// Core emits a heartbeat every 15 s; three missed beats means wedged.
const CORE_STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

pub struct CoreSubscription {
    pub(super) reader: BufReader<UnixStream>,
    /// Bytes already read from the socket. `read_line` is not cancellation
    /// safe: the events WebSocket selects on this future and a client frame
    /// can drop it mid-line. Reading raw bytes with a cancel-safe `read` into
    /// this buffer preserves a partial JSON line across select rounds.
    pub(super) read_buf: Vec<u8>,
    /// Where the next newline search starts. A line-less stream must not make
    /// every 8 KiB read rescan the whole buffer from byte zero.
    pub(super) scan_from: usize,
    pub initial: CoreSnapshot,
}

/// Upper bound for one JSON event line. Core sends compact status records;
/// 16 MiB is far above any real event and still bounds a wedged/broken writer.
const CORE_MAX_EVENT_LINE: usize = 16 * 1024 * 1024;

impl CoreSubscription {
    pub async fn next(&mut self) -> Result<Option<Value>> {
        loop {
            let newline = self.read_buf[self.scan_from..]
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|offset| self.scan_from + offset);
            if let Some(newline) = newline {
                if newline + 1 > CORE_MAX_EVENT_LINE {
                    bail!(
                        "herdr-core event line exceeds {} bytes",
                        CORE_MAX_EVENT_LINE
                    );
                }
                let line: Vec<u8> = self.read_buf.drain(..=newline).collect();
                self.scan_from = 0;
                let text = std::str::from_utf8(&line).context("herdr-core event is not UTF-8")?;
                let message: Value = serde_json::from_str(text)
                    .context("invalid herdr-core event notification")?;
                return Ok(Some(message));
            }
            if self.read_buf.len() > CORE_MAX_EVENT_LINE {
                bail!(
                    "herdr-core event line exceeds {} bytes without a newline",
                    CORE_MAX_EVENT_LINE
                );
            }
            let mut chunk = [0u8; 8192];
            // Bypass BufReader so a cancelled read cannot strand bytes in its
            // internal buffer. `read` itself is cancel-safe.
            let read = timeout(
                CORE_STREAM_IDLE_TIMEOUT,
                self.reader.get_mut().read(&mut chunk),
            )
            .await
            .context("herdr-core event stream went idle")??;
            if read == 0 {
                return Ok(None);
            }
            self.scan_from = self.read_buf.len();
            self.read_buf.extend_from_slice(&chunk[..read]);
        }
    }
}

pub struct CoreAttachment {
    pub(super) stream: UnixStream,
    /// Partial frame bytes preserved across cancellation of `next_frame`.
    pub(super) read_buf: Vec<u8>,
    pub channel: u32,
    pub terminal: Value,
    /// History rows the server says it painted before live data.
    pub history_rows: u32,
}

impl CoreAttachment {
    pub async fn grant_credit(&mut self, bytes: u32) -> Result<()> {
        write_frame(&mut self.stream, self.channel, FRAME_CREDIT, &bytes.to_le_bytes()).await
    }

    pub async fn send_data(&mut self, bytes: &[u8]) -> Result<()> {
        if !bytes.is_empty() {
            write_frame(&mut self.stream, self.channel, FRAME_DATA, bytes).await?;
        }
        Ok(())
    }

    pub async fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        let mut payload = [0u8; 4];
        payload[..2].copy_from_slice(&cols.to_le_bytes());
        payload[2..].copy_from_slice(&rows.to_le_bytes());
        write_frame(&mut self.stream, self.channel, FRAME_RESIZE, &payload).await
    }

    pub async fn focus(&mut self) -> Result<()> {
        write_frame(&mut self.stream, self.channel, FRAME_FOCUS, &[]).await
    }

    pub async fn close(&mut self) -> Result<()> {
        write_frame(&mut self.stream, self.channel, FRAME_CLOSE, &[]).await
    }

    pub async fn next_frame(&mut self) -> Result<CoreFrame> {
        loop {
            if let Some(frame) = take_frame(&mut self.read_buf)? {
                return Ok(frame);
            }
            let mut chunk = [0u8; 8192];
            // `read_exact` is not cancellation safe. The terminal bridge
            // selects this future against client input, so read raw bytes into
            // our own buffer and only consume complete frames.
            let read = timeout(CORE_STREAM_IDLE_TIMEOUT, self.stream.read(&mut chunk))
                .await
                .context("herdr-core terminal stream went idle")??;
            if read == 0 {
                bail!("herdr-core closed the terminal stream");
            }
            self.read_buf.extend_from_slice(&chunk[..read]);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreFrame {
    pub channel: u32,
    pub kind: u8,
    pub payload: Vec<u8>,
}

pub(super) async fn write_json_line<W: AsyncWrite + Unpin>(writer: &mut W, message: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(message)?;
    writer.write_all(&bytes).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await?;
    Ok(())
}

pub(super) async fn read_json_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Result<Value> {
    let mut line = String::new();
    let mut limited = reader.take(CORE_MAX_EVENT_LINE as u64 + 1);
    let read = limited.read_line(&mut line).await?;
    if read == 0 {
        bail!("herdr-core closed the socket before replying");
    }
    if read > CORE_MAX_EVENT_LINE {
        bail!(
            "herdr-core reply exceeds {} bytes",
            CORE_MAX_EVENT_LINE
        );
    }
    serde_json::from_str(&line).context("invalid herdr-core JSON-RPC response")
}

pub(super) fn rpc_result(message: Value, id: i64) -> Result<Value> {
    if message.get("id").and_then(Value::as_i64) != Some(id) {
        bail!("herdr-core response id does not match request {id}");
    }
    if let Some(error) = message.get("error") {
        let kind = error.pointer("/data/kind").and_then(Value::as_str).unwrap_or("core_error");
        let detail = error.get("message").and_then(Value::as_str).unwrap_or("herdr-core request failed");
        bail!("{kind}: {detail}");
    }
    message.get("result").cloned().ok_or_else(|| anyhow!("herdr-core response has no result"))
}

pub(super) async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, channel: u32, kind: u8, payload: &[u8]) -> Result<()> {
    let length = u32::try_from(payload.len()).context("herdr-core frame is too large")?;
    let mut header = [0u8; FRAME_HEADER_LEN];
    header[..4].copy_from_slice(&channel.to_le_bytes());
    header[4] = kind;
    header[5..].copy_from_slice(&length.to_le_bytes());
    writer.write_all(&header).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;
    Ok(())
}

/// `channel: u32 LE, kind: u8, length: u32 LE`. A fixed array, so every
/// index is checked at compile time.
fn frame_header(header: &[u8; FRAME_HEADER_LEN]) -> Result<(u32, u8, usize)> {
    let [c0, c1, c2, c3, kind, l0, l1, l2, l3] = *header;
    let length = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
    if length > MAX_FRAME_LEN {
        return Err(anyhow!("herdr-core frame exceeds {} bytes", MAX_FRAME_LEN));
    }
    Ok((u32::from_le_bytes([c0, c1, c2, c3]), kind, length))
}

fn take_frame(buffer: &mut Vec<u8>) -> Result<Option<CoreFrame>> {
    let Some(header) = buffer.get(..FRAME_HEADER_LEN) else {
        return Ok(None);
    };
    let mut fixed = [0u8; FRAME_HEADER_LEN];
    fixed.copy_from_slice(header);
    let (channel, kind, length) = frame_header(&fixed)?;
    let total = FRAME_HEADER_LEN + length;
    if buffer.len() < total {
        return Ok(None);
    }
    let payload = buffer[FRAME_HEADER_LEN..total].to_vec();
    buffer.drain(..total);
    Ok(Some(CoreFrame { channel, kind, payload }))
}

pub(super) async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<CoreFrame> {
    let mut header = [0u8; FRAME_HEADER_LEN];
    reader.read_exact(&mut header).await?;
    let (channel, kind, length) = frame_header(&header)?;
    let mut payload = vec![0; length];
    reader.read_exact(&mut payload).await?;
    Ok(CoreFrame { channel, kind, payload })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_frame(channel: u32, kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(FRAME_HEADER_LEN + payload.len());
        out.extend_from_slice(&channel.to_le_bytes());
        out.push(kind);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn encode_resize(cols: u16, rows: u16) -> [u8; 4] {
        let mut payload = [0u8; 4];
        payload[..2].copy_from_slice(&cols.to_le_bytes());
        payload[2..].copy_from_slice(&rows.to_le_bytes());
        payload
    }

    #[test]
    fn core_attach_frame_encoding_matches_measured_wire_header() {
        // Regression for bug class #6: resize is encoded as RESIZE, never FOCUS;
        // Android IME handling remains outside this protocol bridge.
        assert_eq!(
            encode_frame(1, FRAME_RESIZE, &encode_resize(101, 31)),
            [1, 0, 0, 0, 3, 4, 0, 0, 0, 101, 0, 31, 0],
        );
        assert_eq!(FRAME_FACTS, 2);
        assert_eq!(FRAME_FOCUS, 4);
        assert_eq!(FRAME_CLOSE, 5);
    }
}
