//! Bounded decoding of a Responses event stream. Tool calls and the end are
//! released together, only once the terminal event states the final usage.

use serde_json::Value;

use super::super::sse::{event_json, with_start};
use super::decode_error;
use super::parse::{Call, Calls, End, failed};
use crate::provider::sse::{ByteStream, Framer, drive};
use crate::provider::{
    MAX_RESPONSES_FRAME_BYTES, MAX_STREAM_BLOCK_BYTES, MAX_STREAM_RESPONSE_BLOCKS,
    MAX_STREAM_RESPONSE_BYTES,
};
use crate::{EventStream, ProviderError, StreamEvent};

struct Decoder {
    framer: Framer,
    started: bool,
    refused: bool,
    seen: Calls,
    calls: Vec<Call>,
    call_bytes: usize,
}

impl Decoder {
    fn new() -> Self {
        Self {
            framer: Framer::with_limit(MAX_RESPONSES_FRAME_BYTES),
            started: false,
            refused: false,
            seen: Calls::default(),
            calls: Vec::new(),
            call_bytes: 0,
        }
    }

    fn accept(&mut self, part: &[u8]) -> Result<Vec<StreamEvent>, ProviderError> {
        let Some(frame) = self.framer.accept(part)? else {
            return Ok(Vec::new());
        };
        // Compatible hosts may close with Chat's marker; the end is the event.
        if frame.data == b"[DONE]" {
            return Ok(Vec::new());
        }
        let mut events = self.push(&event_json(&frame.data)?)?;
        with_start(&mut self.started, &mut events);
        Ok(events)
    }

    fn push(&mut self, event: &Value) -> Result<Vec<StreamEvent>, ProviderError> {
        let kind = event["type"]
            .as_str()
            .ok_or_else(|| decode_error("OpenAI stream event without a type"))?;
        match kind {
            "response.output_text.delta" => delta(event, StreamEvent::TextDelta),
            "response.refusal.delta" => {
                self.refused = true;
                delta(event, StreamEvent::TextDelta)
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                delta(event, StreamEvent::ReasoningDelta)
            }
            "response.output_item.done" => {
                if event["item"]["type"].as_str() == Some("function_call") {
                    self.call(&event["item"])?;
                }
                Ok(Vec::new())
            }
            "response.completed" | "response.incomplete" | "response.failed" => {
                self.finish(&event["response"])
            }
            // The error sits in the event itself or, as over HTTP, under `error`.
            "error" => Err(failed(event.get("error").unwrap_or(event))),
            _ => Ok(Vec::new()),
        }
    }

    fn call(&mut self, item: &Value) -> Result<(), ProviderError> {
        // An unfinished call belongs to an answer that was cut.
        if item["status"].as_str() == Some("incomplete") {
            return Ok(());
        }
        let call = self.seen.read(item)?;
        let bytes = call.id.len() + call.name.len() + call.arguments.len();
        self.call_bytes = self.call_bytes.saturating_add(bytes);
        if bytes > MAX_STREAM_BLOCK_BYTES
            || self.call_bytes > MAX_STREAM_RESPONSE_BYTES
            || self.calls.len() >= MAX_STREAM_RESPONSE_BLOCKS
        {
            return Err(decode_error(
                "OpenAI retained tool calls exceeded their limit",
            ));
        }
        self.calls.push(call);
        Ok(())
    }

    fn finish(&mut self, response: &Value) -> Result<Vec<StreamEvent>, ProviderError> {
        let end = End::read(response)?;
        let stop = end.stop(self.refused, !self.calls.is_empty());
        let mut events = Vec::new();
        if end.is_complete() && !self.refused {
            events.extend(self.calls.drain(..).map(|call| StreamEvent::ToolCall {
                id: call.id,
                name: call.name,
                arguments: call.arguments,
            }));
        }
        events.push(StreamEvent::End {
            stop,
            usage: end.usage,
        });
        Ok(events)
    }
}

/// The event's text as `wrap` makes it; an empty one is no event.
fn delta(
    event: &Value,
    wrap: fn(String) -> StreamEvent,
) -> Result<Vec<StreamEvent>, ProviderError> {
    let text = event["delta"]
        .as_str()
        .ok_or_else(|| decode_error("invalid OpenAI stream delta"))?;
    Ok(if text.is_empty() {
        Vec::new()
    } else {
        vec![wrap(text.to_owned())]
    })
}

pub(super) fn decode(bytes: impl ByteStream) -> EventStream {
    let mut decoder = Decoder::new();
    drive(
        bytes,
        move |part| decoder.accept(part),
        "OpenAI stream ended before its final event",
    )
}

#[cfg(test)]
#[path = "stream_test.rs"]
mod tests;
