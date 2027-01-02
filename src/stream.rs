//! Decode one textual completion. Refuse competing choices, duplicate fields,
//! tool invocations and late content. Usage metadata can legally follow stop.
use crate::{
    Error, Result,
    error::require,
    transport::{Chunk, OutputLimit},
};
use serde::Deserialize;
use serde_json::Value;

const MAX_REASONING: usize = 256 * 1024;
const MAX_TEXT: usize = 65536;
const MAX_TOOL_CALLS: usize = 12;
const MAX_TOOL_ARGS: usize = 16384;

/// One complete tool invocation assembled from streamed SSE deltas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolCall {
    /// Provider-assigned or synthetic tool call identifier.
    pub id: String,
    /// Function tool name.
    pub name: String,
    /// Raw JSON argument object string.
    pub arguments: String,
}

/// Complete decoded turn from a local provider.
#[derive(Debug, Default)]
pub struct TurnOutput {
    /// Visible streamed answer text.
    pub text: String,
    /// Streamed tool calls requested by the model (empty on text-only turns).
    pub tool_calls: Vec<ToolCall>,
}

#[derive(Deserialize)]
struct Event {
    choices: Vec<Choice>,
    error: Option<Value>,
    usage: Option<Value>,
}

#[derive(Deserialize)]
struct Choice {
    index: Option<u64>,
    delta: Option<Delta>,
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct FunctionDelta {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Deserialize)]
struct ToolCallDelta {
    index: Option<usize>,
    id: Option<String>,
    function: Option<FunctionDelta>,
}

#[derive(Deserialize)]
struct Delta {
    role: Option<String>,
    content: Option<String>,
    reasoning: Option<String>,
    reasoning_content: Option<String>,
    tool_calls: Option<Value>,
    function_call: Option<Value>,
    refusal: Option<Value>,
}

#[derive(Default)]
pub(super) struct Stream {
    line: Vec<u8>,
    pub(super) text: String,
    pub(super) tool_calls: Vec<ToolCall>,
    allow_tools: bool,
    tool_args_bytes: usize,
    stopped: bool,
    reasoning_bytes: usize,
}

impl Stream {
    pub(super) fn with_tools(allow_tools: bool) -> Self {
        Self {
            allow_tools,
            ..Self::default()
        }
    }

    pub(super) fn into_output(mut self) -> TurnOutput {
        for (i, call) in self.tool_calls.iter_mut().enumerate() {
            if call.id.is_empty() {
                call.id = format!("call_{}", i + 1);
            }
        }
        TurnOutput {
            text: self.text,
            tool_calls: self.tool_calls,
        }
    }

    pub(super) fn feed(
        &mut self,
        bytes: &[u8],
        publish: &mut impl FnMut(Chunk<'_>),
    ) -> Result<bool> {
        for &byte in bytes {
            if byte != b'\n' {
                require!(
                    protocol,
                    self.line.len() < 256 * 1024,
                    "oversized stream event"
                );
                self.line.push(byte);
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let Some(data) = std::str::from_utf8(&line)
                .map_err(|e| Error::protocol(e.to_string()))?
                .strip_prefix("data:")
            else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                require!(
                    protocol,
                    self.stopped && (!self.text.trim().is_empty() || !self.tool_calls.is_empty()),
                    "incomplete response"
                );
                return Ok(true);
            }
            let event = serde_json::from_str(data).map_err(|e| Error::protocol(e.to_string()))?;
            self.event(event, publish)?;
        }
        Ok(false)
    }

    fn event(&mut self, event: Event, publish: &mut impl FnMut(Chunk<'_>)) -> Result<()> {
        require!(
            protocol,
            event.error.is_none(),
            "provider reported a stream error"
        );
        if event.choices.is_empty() && event.usage.is_some_and(|v| v.is_object()) {
            return Ok(());
        }
        require!(protocol, !self.stopped, "unexpected choice after stop");
        require!(
            protocol,
            event.choices.len() == 1,
            "expected one completion"
        );
        let choice = &event.choices[0];
        require!(
            protocol,
            choice.index.unwrap_or(0) == 0,
            "unexpected choice index"
        );
        let length = match choice.finish_reason.as_deref() {
            None => false,
            Some("stop") => {
                self.stopped = true;
                false
            }
            Some("tool_calls") if self.allow_tools => {
                self.stopped = true;
                false
            }
            Some("length") => true,
            Some(reason) => {
                return Err(Error::protocol(format!("generation stopped: {reason}")));
            }
        };
        // The terminal event may carry the final fragment. Account for it
        // before reporting a cutoff, even when the provider omits delta.
        if let Some(delta) = &choice.delta {
            self.delta(delta, publish)?;
        } else if !self.stopped && !length {
            return Err(Error::protocol("missing completion delta"));
        }
        if length {
            let limit = if self.reasoning_bytes != 0
                && self.text.trim().is_empty()
                && self.tool_calls.is_empty()
            {
                OutputLimit::Thinking
            } else {
                OutputLimit::Answer
            };
            return Err(limit.into());
        }
        Ok(())
    }

    fn delta(&mut self, delta: &Delta, publish: &mut impl FnMut(Chunk<'_>)) -> Result<()> {
        require!(
            protocol,
            delta.role.as_deref().is_none_or(|role| role == "assistant"),
            "unexpected message role"
        );
        require!(
            protocol,
            delta.function_call.is_none() && delta.refusal.is_none(),
            "unexpected non-text completion"
        );
        if let Some(raw_calls) = &delta.tool_calls {
            require!(protocol, self.allow_tools, "unexpected non-text completion");
            let calls: Vec<ToolCallDelta> = serde_json::from_value(raw_calls.clone())
                .map_err(|e| Error::protocol(e.to_string()))?;
            for item in calls {
                let is_continuation = item.id.as_deref().is_none_or(str::is_empty)
                    && item
                        .function
                        .as_ref()
                        .and_then(|f| f.name.as_deref())
                        .is_none_or(str::is_empty);
                let index = item.index.unwrap_or_else(|| {
                    if is_continuation && !self.tool_calls.is_empty() {
                        self.tool_calls.len() - 1
                    } else {
                        self.tool_calls.len()
                    }
                });
                require!(protocol, index < MAX_TOOL_CALLS, "too many tool calls");
                while self.tool_calls.len() <= index {
                    self.tool_calls.push(ToolCall {
                        id: String::new(),
                        name: String::new(),
                        arguments: String::new(),
                    });
                }
                let slot = &mut self.tool_calls[index];
                if let Some(id) = item.id
                    && !id.is_empty()
                {
                    require!(protocol, id.len() <= 128, "oversized tool call id");
                    slot.id = id;
                }
                if let Some(func) = item.function {
                    if let Some(name) = func.name {
                        require!(
                            protocol,
                            slot.name.len() + name.len() <= 64,
                            "oversized tool name"
                        );
                        slot.name.push_str(&name);
                    }
                    if let Some(args) = func.arguments {
                        require!(
                            protocol,
                            self.tool_args_bytes + args.len() <= MAX_TOOL_ARGS,
                            "oversized tool arguments"
                        );
                        self.tool_args_bytes += args.len();
                        slot.arguments.push_str(&args);
                    }
                }
            }
        }
        for piece in [&delta.reasoning, &delta.reasoning_content]
            .into_iter()
            .flatten()
        {
            if !piece.is_empty() {
                require!(
                    protocol,
                    self.reasoning_bytes + piece.len() <= MAX_REASONING,
                    "reasoning stream too long"
                );
                self.reasoning_bytes += piece.len();
                publish(Chunk::Reasoning(piece));
            }
        }
        if let Some(piece) = &delta.content {
            require!(
                protocol,
                self.text.len() + piece.len() <= MAX_TEXT,
                "answer too long"
            );
            self.text.push_str(piece);
            publish(Chunk::Content(piece));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STOP: &str = r#"{"choices":[{"delta":{"content":"answer"},"finish_reason":"stop"}]}"#;
    fn send(state: &mut Stream, data: &str) -> Result<bool> {
        state.feed(format!("data: {data}\n\n").as_bytes(), &mut |_| {})
    }

    #[test]
    fn usage_can_follow_stop_but_another_choice_cannot() {
        let mut s = Stream::default();
        assert!(!send(&mut s, STOP).unwrap());
        assert!(!send(&mut s, r#"{"choices":[],"usage":{"total_tokens":15}}"#).unwrap());
        assert!(send(&mut s, "[DONE]").unwrap());
        let mut s = Stream::default();
        send(&mut s, STOP).unwrap();
        assert!(send(&mut s, STOP).is_err());
        assert_eq!(s.text, "answer");
    }

    #[test]
    fn reasoning_is_separate_and_cutoff_uses_the_final_delta() {
        let mut state = Stream::default();
        let mut events = Vec::new();
        let wire = b"data: {\"choices\":[{\"delta\":{\"reasoning\":\"a\"}}]}\n\
                     data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"b\",\"content\":\"ok\"}}]}\n";
        state
            .feed(wire, &mut |chunk| match chunk {
                Chunk::Reasoning(s) => events.push(s.to_string()),
                Chunk::Content(s) => assert_eq!(s, "ok"),
            })
            .unwrap();
        assert_eq!(state.text, "ok");
        assert_eq!(events, ["a", "b"]);
        let end = r#"{"choices":[{"delta":{"reasoning":"x"},"finish_reason":"length"}]}"#;
        for (mut s, thinking) in [(state, false), (Stream::default(), true)] {
            let err = send(&mut s, end).unwrap_err();
            assert_eq!(
                matches!(err, Error::OutputLimit(OutputLimit::Thinking)),
                thinking
            );
        }
        let mut s = Stream {
            reasoning_bytes: MAX_REASONING,
            ..Stream::default()
        };
        assert!(
            send(&mut s, end)
                .unwrap_err()
                .to_string()
                .contains("too long")
        );
    }

    #[test]
    fn tool_calls_stream_only_when_explicitly_allowed() {
        let chunk1 = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"inspect_host","arguments":"{\"source\":"}}]}}]}"#;
        let chunk2 = r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"memory\"}"}}]},"finish_reason":"tool_calls"}]}"#;
        let mut strict = Stream::default();
        assert!(send(&mut strict, chunk1).is_err());

        let mut allowed = Stream::with_tools(true);
        assert!(!send(&mut allowed, chunk1).unwrap());
        assert!(!send(&mut allowed, chunk2).unwrap());
        assert!(send(&mut allowed, "[DONE]").unwrap());
        let output = allowed.into_output();
        assert_eq!(output.tool_calls.len(), 1);
        assert_eq!(output.tool_calls[0].id, "c1");
        assert_eq!(output.tool_calls[0].name, "inspect_host");
        assert_eq!(output.tool_calls[0].arguments, r#"{"source":"memory"}"#);
    }

    #[test]
    fn reject_ambiguous_and_non_text_events_before_publishing() {
        for invalid in [
            r#"{"choices":[{"delta":{"content":"a"}},{"delta":{"content":"b"}}]}"#,
            r#"{"choices":[{"index":1,"delta":{"content":"a"}}]}"#,
            r#"{"choices":[{"delta":{"content":"a","content":"b"}}]}"#,
            r#"{"choices":[{"delta":{"content":42}}]}"#,
            r#"{"choices":[{"delta":{"content":"a","tool_calls":[{}]}}]}"#,
            r#"{"choices":[{"delta":{"content":"a","function_call":{}}}]}"#,
            r#"{"choices":[{"delta":{"role":"user","content":"a"}}]}"#,
            r#"{"choices":[{"delta":{"refusal":"declined","content":"a"}}]}"#,
        ] {
            let mut s = Stream::default();
            assert!(send(&mut s, invalid).is_err(), "{invalid}");
            assert!(s.text.is_empty());
        }
    }
}
