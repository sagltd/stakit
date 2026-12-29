//! Strict reading of a Responses `response` object; nothing missing is invented.

use serde_json::Value;

use super::super::response::required_text;
use super::decode_error;
use crate::provider::http::api_error;
use crate::{AssistantContent, ChatResponse, ProviderError, StopReason, Thinking, Usage};

/// A complete non-streamed answer.
pub(super) fn response(value: &Value) -> Result<ChatResponse, ProviderError> {
    let end = End::read(value)?;
    let output = value["output"]
        .as_array()
        .ok_or_else(|| decode_error("missing OpenAI response output"))?;
    let mut content = Vec::new();
    let mut calls = Calls::default();
    let mut refused = false;
    for item in output {
        match item["type"].as_str() {
            Some("message") => {
                let parts = item["content"]
                    .as_array()
                    .ok_or_else(|| decode_error("missing OpenAI message content"))?;
                for part in parts {
                    let is_refusal = part["type"].as_str() == Some("refusal");
                    let field = if is_refusal { "refusal" } else { "text" };
                    if let Some(text) = part[field].as_str().filter(|text| !text.is_empty()) {
                        content.push(AssistantContent::Text(text.into()));
                        refused |= is_refusal;
                    }
                }
            }
            Some("reasoning") => {
                let text = summary(item);
                if !text.is_empty() {
                    content.push(AssistantContent::Thinking(Thinking::Visible {
                        text: text.into(),
                        signature: None,
                    }));
                }
            }
            // A cut answer never exposes partial calls for execution.
            Some("function_call") if end.is_complete() => {
                let call = calls.read(item)?;
                content.push(AssistantContent::ToolUse {
                    id: call.id.into(),
                    name: call.name.into(),
                    input: serde_json::from_str(&call.arguments)
                        .map_err(|_| decode_error("invalid OpenAI tool arguments JSON"))?,
                });
            }
            Some(_) => {}
            None => return Err(decode_error("OpenAI output item without a type")),
        }
    }
    Ok(ChatResponse {
        content,
        stop: end.stop(refused, calls.any()),
        usage: end.usage,
    })
}

/// The visible summary of a `reasoning` item.
fn summary(item: &Value) -> String {
    let parts = item["summary"].as_array().map_or(&[][..], Vec::as_slice);
    parts
        .iter()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// One complete `function_call` item.
pub(super) struct Call {
    pub(super) id: String,
    pub(super) name: String,
    /// Raw argument text, exactly as the model wrote it.
    pub(super) arguments: String,
}

/// The identities seen in one answer: each call needs its own.
#[derive(Default)]
pub(super) struct Calls(std::collections::HashSet<String>);

impl Calls {
    pub(super) fn read(&mut self, item: &Value) -> Result<Call, ProviderError> {
        let id = required_text(&item["call_id"])?;
        if !self.0.insert(id.to_owned()) {
            return Err(decode_error("duplicate OpenAI tool call ID"));
        }
        Ok(Call {
            id: id.to_owned(),
            name: required_text(&item["name"])?.to_owned(),
            arguments: item["arguments"]
                .as_str()
                .ok_or_else(|| decode_error("missing OpenAI tool arguments"))?
                .to_owned(),
        })
    }

    pub(super) fn any(&self) -> bool {
        !self.0.is_empty()
    }
}

/// How an answer ended: its final usage and, when it was cut, why.
pub(super) struct End {
    pub(super) usage: Usage,
    cut: Option<StopReason>,
}

impl End {
    /// Reads a terminal `response` object.
    ///
    /// # Errors
    /// The API error of a failed response; a decode error for one that has not
    /// ended or does not state its usage.
    pub(super) fn read(value: &Value) -> Result<Self, ProviderError> {
        let cut = match value["status"].as_str() {
            Some("completed") => None,
            Some("incomplete") => Some(match value["incomplete_details"]["reason"].as_str() {
                Some("max_output_tokens") => StopReason::MaxTokens,
                Some("content_filter") => StopReason::Refusal,
                other => StopReason::Other(other.unwrap_or("incomplete").to_owned()),
            }),
            Some("failed") => return Err(failed(&value["error"])),
            _ => return Err(decode_error("OpenAI response has not ended")),
        };
        Ok(Self {
            usage: usage(&value["usage"])?,
            cut,
        })
    }

    pub(super) const fn is_complete(&self) -> bool {
        self.cut.is_none()
    }

    pub(super) fn stop(&self, refused: bool, called: bool) -> StopReason {
        match &self.cut {
            Some(reason) => reason.clone(),
            None if refused => StopReason::Refusal,
            None if called => StopReason::ToolUse,
            None => StopReason::EndTurn,
        }
    }
}

/// The error of a failed response or an `error` event: a `code` and a message.
pub(super) fn failed(error: &Value) -> ProviderError {
    let code = error["code"].as_str().unwrap_or("server_error");
    let status = if code == "rate_limit_exceeded" {
        429
    } else {
        500
    };
    let body = serde_json::json!({ "error": { "type": code, "message": error["message"] } });
    api_error(status, &body.to_string(), None)
}

/// Disjoint buckets from the API's inclusive totals. Cache writes kept past the
/// default lifetime count as the long-lived kind.
fn usage(value: &Value) -> Result<Usage, ProviderError> {
    let total = |key: &str| {
        value[key]
            .as_u64()
            .ok_or_else(|| decode_error("OpenAI response requires input and output usage"))
    };
    let detail = |group: &str, key: &str| value[group][key].as_u64().unwrap_or(0);
    let (input, output) = (total("input_tokens")?, total("output_tokens")?);
    let read = detail("input_tokens_details", "cached_tokens");
    let written = detail("input_tokens_details", "cache_write_tokens");
    let long = value["input_tokens_details"]["cache_write_tokens_details"]["ttl_12h_tokens"]
        .as_u64()
        .unwrap_or(0);
    let reasoning = detail("output_tokens_details", "reasoning_tokens");
    let uncached = input
        .checked_sub(read)
        .and_then(|rest| rest.checked_sub(written))
        .filter(|_| reasoning <= output)
        .ok_or_else(|| decode_error("OpenAI usage contains inconsistent token totals"))?;
    Ok(Usage {
        input_tokens: uncached,
        output_tokens: output,
        cache_create_tokens: written,
        cache_create_1h_tokens: long.min(written),
        cache_read_tokens: read,
        reasoning_tokens: reasoning,
    })
}

#[cfg(test)]
#[path = "parse_test.rs"]
mod tests;
