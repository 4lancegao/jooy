//! Host supervisor for embedded `pi --mode rpc` subprocesses (`M0-T06` / `M3`).
//!
//! Per `pi` RPC specification (`rpc.md`):
//! - Records are framed strictly by LF (`0x0A`), stripping an optional preceding CR (`0x0D`).
//! - Unicode line/paragraph separators (`U+2028`, `U+2029`) are valid inside JSON strings and
//!   MUST NEVER be treated as record boundaries.

use anyhow::{Context, Result};
use bytes::{Buf, BytesMut};
use serde::de::DeserializeOwned;
use serde_json::Value;

pub mod bootstrap;
pub mod host;
pub mod models;
pub mod rpc_pool;
pub mod sandbox;

pub use host::AgentHost;
pub use rpc_pool::{AgentConsentBridge, AgentEventSink};

/// Incremental byte-level LF JSONL decoder safe against arbitrary pipe chunking and `U+2028`/`U+2029`.
#[derive(Debug, Default)]
pub struct JsonlFrameDecoder {
    buf: BytesMut,
}

impl JsonlFrameDecoder {
    pub fn new() -> Self {
        Self {
            buf: BytesMut::with_capacity(8192),
        }
    }

    /// Appends raw bytes without decoding yet (used when frame types change mid-stream, e.g. `events.stream`).
    pub fn feed_bytes(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// Pops and decodes the single next complete LF-delimited JSON record, if one is buffered.
    pub fn pop_next_frame<T: DeserializeOwned>(&mut self) -> Result<Option<T>> {
        while let Some(lf_pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line = self.buf.split_to(lf_pos);
            self.buf.advance(1); // consume '\n'
            if line.last() == Some(&b'\r') {
                line.truncate(line.len() - 1);
            }
            if line.is_empty() {
                continue;
            }
            let parsed: T = serde_json::from_slice(&line).with_context(|| {
                format!(
                    "failed to decode JSONL record: {}",
                    String::from_utf8_lossy(&line)
                )
            })?;
            return Ok(Some(parsed));
        }
        Ok(None)
    }

    /// Appends raw stdout bytes from `pi --mode rpc` and extracts all complete JSON records.
    pub fn push_bytes<T: DeserializeOwned>(&mut self, chunk: &[u8]) -> Result<Vec<T>> {
        self.feed_bytes(chunk);
        let mut out = Vec::new();
        while let Some(parsed) = self.pop_next_frame()? {
            out.push(parsed);
        }
        Ok(out)
    }

    /// Encodes a JSON command into strict UTF-8 + LF (`\n`) bytes for writing to `pi` stdin.
    pub fn encode_record<T: serde::Serialize>(record: &T) -> Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec(record).context("failed to serialize JSONL record")?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub fn has_partial_frame(&self) -> bool {
        !self.buf.is_empty()
    }
}

/// Helper alias decoding raw `serde_json::Value` frames.
pub fn decode_value_frames(decoder: &mut JsonlFrameDecoder, chunk: &[u8]) -> Result<Vec<Value>> {
    decoder.push_bytes(chunk)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde::{Deserialize, Serialize};

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    struct SampleRpcRecord {
        id: String,
        kind: String,
        text: String,
    }

    #[test]
    fn preserves_unicode_line_separators_inside_json_strings() {
        // Explicit literal U+2028 (E2 80 A8) and U+2029 (E2 80 A9) unescaped inside UTF-8 JSON string!
        let raw =
            "{\"id\":\"1\",\"kind\":\"delta\",\"text\":\"before\u{2028}middle\u{2029}after\"}\r\n";
        let mut decoder = JsonlFrameDecoder::new();
        let records: Vec<SampleRpcRecord> = decoder
            .push_bytes(raw.as_bytes())
            .expect("must not split on U+2028/U+2029");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].text, "before\u{2028}middle\u{2029}after");
        assert!(!decoder.has_partial_frame());
    }

    proptest! {
        #[test]
        fn ts_unit_01_proptest_jsonl_framing_across_arbitrary_chunks_and_unicode(
            items in prop::collection::vec(
                (
                    "[a-z0-9-]{1,16}",
                    any::<String>(),
                    prop::bool::ANY,
                ),
                1..20
            ),
            chunk_sizes in prop::collection::vec(1usize..128, 1..40)
        ) {
            let expected: Vec<SampleRpcRecord> = items
                .iter()
                .map(|(id, body, _)| SampleRpcRecord {
                    id: id.clone(),
                    kind: "event".to_owned(),
                    // Inject literal U+2028 / U+2029 plus arbitrary Unicode strings
                    text: format!("{body}\u{2028}\u{2029}"),
                })
                .collect();

            // Build stream mixing LF and CRLF terminators and literal U+2028/U+2029 bytes
            let mut stream = Vec::new();
            for ((id, _, use_crlf), rec) in items.iter().zip(expected.iter()) {
                let _ = id;
                // Force unescaped U+2028/U+2029 into raw UTF-8 JSON payload
                let json = serde_json::to_string(rec)
                    .unwrap()
                    .replace("\\u2028", "\u{2028}")
                    .replace("\\u2029", "\u{2029}");
                stream.extend_from_slice(json.as_bytes());
                if *use_crlf {
                    stream.extend_from_slice(b"\r\n");
                } else {
                    stream.push(b'\n');
                }
            }

            let mut decoder = JsonlFrameDecoder::new();
            let mut actual = Vec::new();
            let mut cursor = 0;
            let mut idx = 0;
            while cursor < stream.len() {
                let step = chunk_sizes[idx % chunk_sizes.len()];
                let end = (cursor + step).min(stream.len());
                let mut decoded: Vec<SampleRpcRecord> = decoder.push_bytes(&stream[cursor..end]).unwrap();
                actual.append(&mut decoded);
                cursor = end;
                idx += 1;
            }

            prop_assert_eq!(actual, expected);
            prop_assert!(!decoder.has_partial_frame());
        }
    }
}
