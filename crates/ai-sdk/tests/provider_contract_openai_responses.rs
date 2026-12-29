//! Deterministic HTTP coverage of the `OpenAI` Responses adapter.
#![cfg(feature = "openai")]
#[path = "provider_contract/http.rs"]
mod fixture;
use fixture::{HttpFixture, http, sse};
use serde_json::{Value, json};
use stakit_ai_sdk::{
    AssistantContent, ChatRequest, Message, OpenAiClient, OpenAiResponsesModel, Provider,
    ProviderError, StopReason, StreamEvent, ToolDef, Usage,
    test_support::contract::{
        ErrorStage, assert_completion, assert_completion_error, assert_request_fitting,
        assert_stream, assert_stream_error,
    },
};

const MODEL: &str = "gpt-6-luna";

fn model(fixture: &HttpFixture) -> OpenAiResponsesModel {
    OpenAiClient::new("fixture-not-a-key")
        .with_base_url(&fixture.base_url)
        .responses(MODEL)
}

/// A question the model may answer with a tool, reasoning on.
fn request() -> ChatRequest {
    let mut request = ChatRequest::new(MODEL);
    request.messages = vec![Message::user("weather in Oslo?")];
    request.tools = vec![ToolDef::new("weather", "", json!({ "type": "object" }))].into();
    request
        .extra
        .insert("reasoning".into(), json!({ "effort": "high" }));
    request
}

fn answer() -> Value {
    json!({
        "status": "completed",
        "output": [{
            "type": "function_call", "call_id": "call_1", "name": "weather",
            "arguments": "{\"city\":\"Oslo\"}",
        }],
        "usage": {
            "input_tokens": 10,
            "input_tokens_details": { "cached_tokens": 3 },
            "output_tokens": 4,
            "output_tokens_details": { "reasoning_tokens": 2 },
        },
    })
}

const fn usage() -> Usage {
    Usage {
        input_tokens: 7,
        output_tokens: 4,
        cache_read_tokens: 3,
        reasoning_tokens: 2,
        ..Usage::zero()
    }
}

#[tokio::test]
async fn a_completion_reasons_and_calls_a_tool() {
    let fixture = http(200, "application/json", answer().to_string().into_bytes());
    let call = AssistantContent::ToolUse {
        id: "call_1".into(),
        name: "weather".into(),
        input: json!({ "city": "Oslo" }),
    };
    let response = assert_completion(&model(&fixture), request(), &[call], &StopReason::ToolUse)
        .await
        .expect("completion contract");
    assert_eq!(response.usage, usage());
    let sent = fixture.finish();
    assert_eq!(sent["reasoning"]["effort"], "high");
    assert_eq!(sent["tools"][0]["type"], "function");
    assert_eq!(sent["store"], false);
}

#[tokio::test]
async fn a_stream_reasons_and_calls_a_tool() {
    let events = [
        json!({ "type": "response.output_item.done", "item": answer()["output"][0] }),
        json!({ "type": "response.completed", "response": answer() }),
    ];
    let fixture = http(200, "text/event-stream", sse(&events));
    let seen = assert_stream(&model(&fixture), request(), &StopReason::ToolUse, &usage())
        .await
        .expect("stream contract");
    assert!(seen.contains(&StreamEvent::ToolCall {
        id: "call_1".into(),
        name: "weather".into(),
        arguments: "{\"city\":\"Oslo\"}".into(),
    }));
    assert_eq!(fixture.finish()["stream"], true);
}

#[tokio::test]
async fn a_refused_request_is_a_typed_error_on_both_paths() {
    let body = || {
        let error = json!({ "error": { "type": "invalid_request_error", "message": "no" } });
        http(400, "application/json", error.to_string().into_bytes())
    };
    let refused = |error: &ProviderError| matches!(error, ProviderError::Api { status: 400, .. });
    let fixture = body();
    assert_completion_error(&model(&fixture), request(), refused)
        .await
        .expect("completion error");
    fixture.finish();
    let fixture = body();
    assert_stream_error(
        &model(&fixture),
        request(),
        ErrorStage::Acquisition,
        refused,
    )
    .await
    .expect("stream error");
    fixture.finish();
}

#[tokio::test]
async fn stop_sequences_are_refused_before_transport() {
    let provider = OpenAiClient::new("fixture-not-a-key")
        .with_base_url("http://127.0.0.1:1")
        .responses(MODEL);
    let mut request = request();
    request.stop_sequences = vec!["END".into()];
    assert_completion_error(&provider, request, |error| {
        matches!(error, ProviderError::InvalidArgument(_))
    })
    .await
    .expect("no silent change");
}

#[test]
fn the_model_states_what_it_takes() {
    let provider = OpenAiClient::new("fixture-not-a-key").responses(MODEL);
    assert_eq!(provider.model_id(), MODEL);
    let chat = OpenAiClient::new("fixture-not-a-key").model(MODEL);
    assert_eq!(provider.capabilities(), chat.capabilities());
    assert_eq!(provider.cache_capabilities(), chat.cache_capabilities());
    assert_request_fitting(&provider, &request()).expect("fitting");
}
