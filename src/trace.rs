//! Sensitive model payloads, enabled only by --trace. Capture at the packet
//! boundary so a selected edit cannot accidentally include its parent line.
//! The operation owns partial replies across cancellation. Streaming never
//! waits for trace file I/O, and the provider never sees a trace handle.
use crate::{Error, settings::Endpoint};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs::File,
    io::{self, Write},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const MAX_BYTES: usize = 64 << 20;

/// Per-operation trace recording every primary and worker wire call.
#[derive(Serialize)]
pub struct Capture {
    started_unix_ms: u128,
    #[serde(skip)]
    start: Instant,
    calls: Vec<Call>,
}

/// Which model slot issued a traced wire request.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Primary interactive model.
    Primary,
    /// Evidence selection worker model.
    Worker,
}

/// One traced HTTP request/response exchange with timing and bounded reasoning.
#[derive(Serialize)]
pub struct Call {
    role: Role,
    port: u16,
    external: bool,
    input_limit: usize,
    start_offset_ms: u128,
    #[serde(skip)]
    start: Instant,
    request_body: String,
    response_text: String,
    first_text_ms: Option<u128>,
    first_reasoning_ms: Option<u128>,
    reasoning_bytes: usize,
    reasoning_text: String,
    reasoning_truncated: bool,
    elapsed_ms: Option<u128>,
    outcome: &'static str,
}

impl Capture {
    /// Start a new trace capture anchored to an operation's start instant.
    pub fn new(start: Instant) -> Self {
        Self {
            started_unix_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
            start,
            calls: Vec::new(),
        }
    }

    /// Begin recording one model wire call with its exact serialized request bytes.
    pub fn begin(&mut self, role: Role, endpoint: &Endpoint, body: &[u8]) -> Option<&mut Call> {
        // Budget::build returns serialized UTF-8. Preserve its exact bytes
        // (including nested JSON strings), not a second rendering of the plan.
        self.calls.push(Call {
            role,
            port: endpoint.destination.port(),
            external: endpoint.is_external(),
            input_limit: endpoint.budget.input_limit(),
            start_offset_ms: self.start.elapsed().as_millis(),
            start: Instant::now(),
            request_body: std::str::from_utf8(body).ok()?.to_owned(),
            response_text: String::new(),
            first_text_ms: None,
            first_reasoning_ms: None,
            reasoning_bytes: 0,
            reasoning_text: String::new(),
            reasoning_truncated: false,
            elapsed_ms: None,
            // A dropped future never reaches finish. Its pieces still belong
            // to this operation and must not look like a complete reply.
            outcome: "interrupted",
        });
        self.calls.last_mut()
    }
}

impl Call {
    /// Capture only a UTF-8 prefix. Once a scalar crosses the boundary,
    /// later fragments cannot fill the gap and misrepresent the stream.
    pub fn reasoning(&mut self, text: &str) {
        const LIMIT: usize = 64 * 1024;
        self.first_reasoning_ms
            .get_or_insert_with(|| self.start.elapsed().as_millis());
        self.reasoning_bytes += text.len();
        if !self.reasoning_truncated {
            let end = text.floor_char_boundary((LIMIT - self.reasoning_text.len()).min(text.len()));
            self.reasoning_text.push_str(&text[..end]);
            self.reasoning_truncated = end != text.len();
        }
    }

    /// Append one visible response text fragment and mark first-token latency.
    pub fn piece(&mut self, text: &str) {
        if !text.is_empty() && self.first_text_ms.is_none() {
            self.first_text_ms = Some(self.start.elapsed().as_millis());
        }
        self.response_text.push_str(text);
    }

    /// Mark the call finished. A failure is classified as `output_limit`,
    /// `timeout` or `error`.
    pub fn finish<T>(&mut self, result: &Result<T, Error>) {
        self.elapsed_ms = Some(self.start.elapsed().as_millis());
        self.outcome = match result.as_ref().map_err(Error::cause) {
            Ok(_) => "complete",
            Err(Error::OutputLimit(_)) => "output_limit",
            Err(Error::Deadline) => "timeout",
            Err(_) => "error",
        };
    }
}

#[derive(Serialize)]
struct Record<'a> {
    trace_schema: u8,
    event: &'a Value,
    // None indicates private editing. A local operation has an empty calls list.
    capture: Option<&'a Capture>,
}

/// Bounded JSONL sink for opt-in `--trace` payload logs.
pub struct Sink {
    file: File,
    remaining: usize,
}

impl Sink {
    /// Wrap an exclusively opened private trace file.
    pub fn new(file: File) -> Self {
        Self {
            file,
            remaining: MAX_BYTES,
        }
    }

    /// Write one trace record if it fits within the remaining byte ceiling.
    pub fn record(&mut self, event: &Value, capture: Option<&Capture>) -> io::Result<()> {
        let mut row = serde_json::to_vec(&Record {
            trace_schema: 1,
            event,
            capture,
        })?;
        row.push(b'\n');
        if row.len() > self.remaining {
            return Err(io::Error::other("trace size limit reached"));
        }
        self.file.write_all(&row)?;
        self.remaining -= row.len();
        Ok(())
    }
}

#[test]
fn size_limit_drops_the_whole_next_record() {
    let mut sink = Sink::new(tempfile::tempfile().unwrap());
    let event = serde_json::json!({"sequence": 1});
    sink.record(&event, None).unwrap();
    let size = sink.file.metadata().unwrap().len();
    sink.remaining = 2;
    assert!(sink.record(&event, None).is_err());
    assert_eq!(sink.file.metadata().unwrap().len(), size);
}

#[test]
fn reasoning_prefix_is_utf8_and_bounded_even_after_more_chunks() {
    let mut capture = Capture::new(Instant::now());
    let call = capture
        .begin(
            Role::Primary,
            crate::settings::Profile::default().primary(),
            b"{}",
        )
        .unwrap();
    call.reasoning(&"a".repeat(65535));
    call.reasoning("é");
    call.reasoning("b");
    assert_eq!(call.reasoning_bytes, 65538);
    assert_eq!(call.reasoning_text.len(), 65535);
    assert!(call.reasoning_truncated && call.first_reasoning_ms.is_some());
    assert!(call.first_text_ms.is_none() && call.response_text.is_empty());
}

#[test]
fn a_call_is_classified_once_from_its_typed_result() {
    let mut capture = Capture::new(Instant::now());
    let profile = crate::settings::Profile::default();
    let limit = || Error::from(crate::OutputLimit::Answer);
    for (result, expected) in [
        (Ok(()), "complete"),
        (Err(limit()), "output_limit"),
        (Err(Error::External(Box::new(limit()))), "output_limit"),
        (Err(Error::Deadline), "timeout"),
        (Err(Error::protocol("x")), "error"),
    ] {
        let call = capture
            .begin(Role::Primary, profile.primary(), b"{}")
            .unwrap();
        assert_eq!(call.outcome, "interrupted");
        call.finish(&result);
        assert_eq!(call.outcome, expected);
    }
}
