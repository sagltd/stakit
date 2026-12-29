//! `OpenAI` Responses API: the one where newer models reason and use tools in
//! the same request.
//!
//! Requests are stateless (`store: false`): the whole conversation travels as
//! input items. A tool call is identified by its `call_id` alone. The model's
//! own reasoning items are not replayed, since the unified history has no place
//! for them; the model reasons again from the visible conversation.

use serde_json::{Map, Value, json};

use super::response::decode_error;
use super::{OpenAiModel, capabilities, data_url, file_name};
use crate::message::{AssistantContent, Document, Image, Message, ToolResultPart, UserContent};
use crate::provider::http::{ensure_success, pick_model, read_response_json};
use crate::provider::{ChatRequest, ChatResponse, EventStream, Provider, ToolChoice, ToolDef};
use crate::{CacheCapabilities, ProviderCapabilities, ProviderError};

mod parse;
mod stream;

const PATH: &str = "/v1/responses";

/// A specific `OpenAI` model over the Responses API.
///
/// Reasoning, output format and other `OpenAI` controls go through
/// [`ChatRequest::extra`] in their wire form (`reasoning`, `text`, …).
#[derive(Debug, Clone)]
pub struct OpenAiResponsesModel(
    /// The same model over Chat Completions, whose client and limits it shares.
    OpenAiModel,
);

impl OpenAiResponsesModel {
    pub(super) const fn new(model: OpenAiModel) -> Self {
        Self(model)
    }

    /// Validates `request` and posts it.
    async fn send(
        &self,
        request: &ChatRequest,
        stream: bool,
    ) -> Result<reqwest::Response, ProviderError> {
        let model = pick_model(&self.0.model, request);
        request.validate_cache(&self.cache_capabilities_for(&model))?;
        if !request.stop_sequences.is_empty() {
            return Err(ProviderError::InvalidArgument(
                "the Responses API has no stop sequences".into(),
            ));
        }
        self.0
            .client
            .send(PATH, &build_body(&model, request, stream))
            .await
    }
}

impl Provider for OpenAiResponsesModel {
    fn model_id(&self) -> &str {
        self.0.model_id()
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.0.capabilities()
    }

    fn capabilities_for(&self, model: &str) -> ProviderCapabilities {
        self.0.capabilities_for(model)
    }

    fn cache_capabilities(&self) -> CacheCapabilities {
        self.0.cache_capabilities()
    }

    fn cache_capabilities_for(&self, model: &str) -> CacheCapabilities {
        self.0.cache_capabilities_for(model)
    }

    fn complete(
        &self,
        request: ChatRequest,
    ) -> futures::future::BoxFuture<'_, Result<ChatResponse, ProviderError>> {
        Box::pin(async move {
            let response = self.send(&request, false).await?;
            let limit = self.0.client.config.response_byte_limit;
            parse::response(&read_response_json(response, limit).await?)
        })
    }

    fn stream(
        &self,
        request: ChatRequest,
    ) -> futures::future::BoxFuture<'_, Result<EventStream, ProviderError>> {
        Box::pin(async move {
            let response = self.send(&request, true).await?;
            let limit = self.0.client.config.response_byte_limit;
            Ok(stream::decode(
                ensure_success(response, limit).await?.bytes_stream(),
            ))
        })
    }
}

/// Builds the Responses body of `request`; [`ChatRequest::extra`] wins over
/// every generated field.
fn build_body(model: &str, request: &ChatRequest, stream: bool) -> Value {
    let capabilities = capabilities::model_capabilities(model);
    let max_tokens = capabilities
        .max_output_tokens
        .map_or(request.max_tokens, |limit| request.max_tokens.min(limit));
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("store".into(), json!(false));
    body.insert("max_output_tokens".into(), json!(max_tokens));
    if let Some(system) = &request.system {
        body.insert("instructions".into(), json!(&*system.text));
    }
    body.insert("input".into(), input_items(&request.messages));
    if !request.tools.is_empty() {
        body.insert("tools".into(), request.tools.iter().map(tool).collect());
        body.insert("tool_choice".into(), tool_choice(&request.tool_choice));
        if let Some(parallel) = request.parallel_tool_calls {
            body.insert("parallel_tool_calls".into(), json!(parallel));
        }
    }
    if let Some(temperature) = request.temperature.filter(|_| capabilities.sampling_params) {
        body.insert("temperature".into(), json!(temperature));
    }
    if let Some(key) = &request.cache_key {
        body.insert("prompt_cache_key".into(), json!(&**key));
    }
    if stream {
        body.insert("stream".into(), json!(true));
    }
    body.extend(
        request
            .extra
            .iter()
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    Value::Object(body)
}

fn input_items(messages: &[Message]) -> Value {
    let mut items = Vec::new();
    for message in messages {
        match message {
            Message::User(parts) => user_items(parts, &mut items),
            Message::Assistant(parts) => items.extend(parts.iter().filter_map(assistant_item)),
        }
    }
    Value::Array(items)
}

/// Tool outputs are items of their own, ahead of what the user adds to them.
fn user_items(parts: &[UserContent], items: &mut Vec<Value>) {
    let mut content = Vec::new();
    for part in parts {
        match part {
            UserContent::ToolResult { id, content, .. } => items.push(json!({
                "type": "function_call_output",
                "call_id": id,
                "output": tool_output(content),
            })),
            UserContent::Text(text) => content.push(input_text(text)),
            UserContent::Image(image) => content.push(input_image(image)),
            UserContent::Document(document) => content.push(input_file(document)),
        }
    }
    if !content.is_empty() {
        items.push(json!({ "role": "user", "content": content }));
    }
}

fn assistant_item(part: &AssistantContent) -> Option<Value> {
    match part {
        AssistantContent::Text(text) if text.is_empty() => None,
        AssistantContent::Text(text) => Some(json!({ "role": "assistant", "content": &**text })),
        AssistantContent::ToolUse { id, name, input } => Some(json!({
            "type": "function_call",
            "call_id": id,
            "name": name,
            "arguments": input.to_string(),
        })),
        AssistantContent::Thinking(_) => None,
    }
}

/// A tool's result: plain text, or content parts once it holds an image.
fn tool_output(parts: &[ToolResultPart]) -> Value {
    if parts
        .iter()
        .any(|part| matches!(part, ToolResultPart::Image(_)))
    {
        return parts
            .iter()
            .map(|part| match part {
                ToolResultPart::Text(text) => input_text(text),
                ToolResultPart::Image(image) => input_image(image),
            })
            .collect();
    }
    json!(super::tool_result_text(parts))
}

fn input_text(text: &str) -> Value {
    json!({ "type": "input_text", "text": text })
}

fn input_image(image: &Image) -> Value {
    match image {
        Image::Url { url } => json!({ "type": "input_image", "image_url": &**url }),
        Image::FileId { file_id } => json!({ "type": "input_image", "file_id": &**file_id }),
        Image::Base64 { media_type, data } => {
            json!({ "type": "input_image", "image_url": data_url(media_type, data) })
        }
    }
}

fn input_file(document: &Document) -> Value {
    match document {
        Document::Url { url } => json!({ "type": "input_file", "file_url": &**url }),
        Document::FileId { file_id } => json!({ "type": "input_file", "file_id": &**file_id }),
        Document::Base64 { media_type, data } => json!({
            "type": "input_file",
            "filename": file_name(media_type),
            "file_data": data_url(media_type, data),
        }),
    }
}

/// `strict` is always stated: leaving it out turns strict mode on here, unlike
/// in Chat Completions, and that changes which arguments a model may omit.
fn tool(tool: &ToolDef) -> Value {
    json!({
        "type": "function",
        "name": tool.name,
        "description": tool.description,
        "parameters": tool.parameters,
        "strict": tool.strict,
    })
}

fn tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Tool(name) => json!({ "type": "function", "name": name }),
        other => super::map_tool_choice(other),
    }
}

#[cfg(test)]
#[path = "responses/body_test.rs"]
mod body_test;
