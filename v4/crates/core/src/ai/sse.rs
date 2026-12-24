use futures_util::StreamExt;
use std::error::Error;

/// Upper bound for one SSE line. A server that never sends a line break must
/// not grow the buffer without limit (#305).
pub(super) const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;

/// Reassembles SSE lines from raw network chunks (#305).
///
/// Chunks are not aligned to UTF-8 boundaries, so bytes are buffered and only
/// complete lines are decoded: a multibyte character split between two chunks
/// never turns into U+FFFD.
#[derive(Default)]
pub(super) struct SseLineBuffer {
    pending: Vec<u8>,
}

impl SseLineBuffer {
    /// Appends `chunk` and hands every complete line to `on_line`. Returns
    /// `Ok(true)` as soon as the handler asks to stop.
    pub(super) fn push(
        &mut self,
        chunk: &[u8],
        on_line: &mut dyn FnMut(&str) -> bool,
    ) -> Result<bool, String> {
        // Bytes that were already pending hold no line break.
        let mut scan_from = self.pending.len();
        self.pending.extend_from_slice(chunk);

        let mut line_start = 0;
        let mut stop = false;
        while let Some(offset) = self.pending[scan_from..].iter().position(|b| *b == b'\n') {
            let line_end = scan_from + offset;
            stop = deliver_sse_line(&self.pending[line_start..line_end], on_line);
            line_start = line_end + 1;
            scan_from = line_start;
            if stop {
                break;
            }
        }
        self.pending.drain(..line_start);

        if !stop && self.pending.len() > MAX_SSE_LINE_BYTES {
            return Err(format!(
                "AI stream line exceeds {MAX_SSE_LINE_BYTES} bytes without a line break"
            ));
        }
        Ok(stop)
    }

    /// Delivers the unterminated last line once the stream reaches EOF.
    pub(super) fn finish(&mut self, on_line: &mut dyn FnMut(&str) -> bool) {
        let rest = std::mem::take(&mut self.pending);
        deliver_sse_line(&rest, on_line);
    }
}

pub(super) fn deliver_sse_line(raw: &[u8], on_line: &mut dyn FnMut(&str) -> bool) -> bool {
    let line = String::from_utf8_lossy(raw);
    let line = line.trim_end();
    !line.is_empty() && on_line(line)
}

/// Payload of a `data` field. The space after the colon is optional in SSE.
pub(super) fn sse_data(line: &str) -> Option<&str> {
    let data = line.strip_prefix("data:")?;
    Some(data.strip_prefix(' ').unwrap_or(data))
}

/// Handles one line of an OpenAI-compatible stream; returns true on `[DONE]`.
pub(super) fn handle_openai_sse_line(
    line: &str,
    full_text: &mut String,
    on_token: &dyn Fn(&str),
) -> bool {
    let Some(data) = sse_data(line) else {
        return false;
    };
    if data == "[DONE]" {
        return true;
    }
    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(data) {
        if let Some(content) = parsed
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("delta"))
            .and_then(|d| d.get("content"))
            .and_then(|c| c.as_str())
        {
            full_text.push_str(content);
            on_token(content);
        }
    }
    false
}

/// Handles one line of an Anthropic stream. It never asks to stop.
pub(super) fn handle_anthropic_sse_line(
    line: &str,
    full_text: &mut String,
    on_token: &dyn Fn(&str),
) -> bool {
    let Some(data) = sse_data(line) else {
        return false;
    };
    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(data) {
        if parsed.get("type").and_then(|t| t.as_str()) == Some("content_block_delta") {
            if let Some(text) = parsed
                .get("delta")
                .and_then(|d| d.get("text"))
                .and_then(|t| t.as_str())
            {
                full_text.push_str(text);
                on_token(text);
            }
        }
    }
    false
}

/// Reads an OpenAI-compatible SSE stream and emits tokens via the callback.
/// Returns the full assembled text.
pub(super) async fn read_sse_stream_openai<F>(
    resp: reqwest::Response,
    on_token: &F,
) -> Result<String, Box<dyn Error + Send + Sync>>
where
    F: Fn(&str) + Send + Sync,
{
    let mut full_text = String::new();
    let mut lines = SseLineBuffer::default();
    let mut stream = resp.bytes_stream();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        let done = lines.push(&chunk, &mut |line| {
            handle_openai_sse_line(line, &mut full_text, on_token)
        })?;
        if done {
            return Ok(full_text);
        }
    }
    lines.finish(&mut |line| handle_openai_sse_line(line, &mut full_text, on_token));
    Ok(full_text)
}

/// Reads an Anthropic SSE stream and emits tokens via the callback.
/// Returns the full assembled text.
pub(super) async fn read_sse_stream_anthropic<F>(
    resp: reqwest::Response,
    on_token: &F,
) -> Result<String, Box<dyn Error + Send + Sync>>
where
    F: Fn(&str) + Send + Sync,
{
    let mut full_text = String::new();
    let mut lines = SseLineBuffer::default();
    let mut stream = resp.bytes_stream();

    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        lines.push(&chunk, &mut |line| {
            handle_anthropic_sse_line(line, &mut full_text, on_token)
        })?;
    }
    lines.finish(&mut |line| handle_anthropic_sse_line(line, &mut full_text, on_token));
    Ok(full_text)
}
