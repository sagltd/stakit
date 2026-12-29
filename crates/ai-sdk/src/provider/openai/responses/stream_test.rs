//! Responses event streams, down to what a cut or hostile one may release.
use serde_json::json;

use super::*;
use crate::provider::test_util::{Events, assert_uncertified, collect, one_chunk, sse_wire};
use crate::{StopReason, Usage};

fn text(delta: &str) -> Value {
    json!({ "type": "response.output_text.delta", "delta": delta })
}

fn call(id: &str) -> Value {
    json!({ "type": "response.output_item.done", "item": {
        "type": "function_call", "call_id": id, "name": "weather", "arguments": "{\"c\":1}",
        "status": "completed",
    }})
}

fn ended(status: &str) -> Value {
    json!({ "type": format!("response.{status}"), "response": {
        "status": status,
        "incomplete_details": { "reason": "max_output_tokens" },
        "usage": { "input_tokens": 9, "output_tokens": 4 },
    }})
}

async fn events(wire: &[Value]) -> Events {
    collect(decode(one_chunk(sse_wire(wire)))).await
}

fn end(stop: StopReason) -> StreamEvent {
    let usage = Usage {
        input_tokens: 9,
        output_tokens: 4,
        ..Usage::zero()
    };
    StreamEvent::End { stop, usage }
}

fn released(events: Events) -> Vec<StreamEvent> {
    events
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .expect("a valid stream")
}

#[tokio::test]
async fn text_reasoning_and_calls_arrive_before_one_end() {
    let wire = [
        json!({ "type": "response.created", "response": { "status": "in_progress" } }),
        json!({ "type": "response.reasoning_summary_text.delta", "delta": "hm" }),
        text(""),
        text("Looking."),
        json!({ "type": "response.function_call_arguments.delta", "delta": "{\"c\"" }),
        json!({ "type": "response.output_item.done", "item": { "type": "reasoning" } }),
        call("call_1"),
        call("call_2"),
        ended("completed"),
        text("late"),
    ];
    let call = |id: &str| StreamEvent::ToolCall {
        id: id.into(),
        name: "weather".into(),
        arguments: "{\"c\":1}".into(),
    };
    assert_eq!(
        released(events(&wire).await),
        [
            StreamEvent::Start {
                usage: Usage::zero()
            },
            StreamEvent::ReasoningDelta("hm".into()),
            StreamEvent::TextDelta("Looking.".into()),
            call("call_1"),
            call("call_2"),
            end(StopReason::ToolUse),
        ]
    );
}

#[tokio::test]
async fn a_cut_stream_releases_no_call() {
    let mut unfinished = call("call_2");
    unfinished["item"]["status"] = json!("incomplete");
    let seen = released(events(&[call("call_1"), unfinished, ended("incomplete")]).await);
    assert_eq!(seen.last(), Some(&end(StopReason::MaxTokens)));
    assert_eq!(seen.len(), 2, "{seen:?}");
}

#[tokio::test]
async fn a_streamed_refusal_is_text_and_a_stop_reason() {
    let refusal = json!({ "type": "response.refusal.delta", "delta": "No." });
    let seen = released(events(&[refusal, call("call_1"), ended("completed")]).await);
    assert_eq!(seen[1], StreamEvent::TextDelta("No.".into()));
    assert_eq!(seen[2..], [end(StopReason::Refusal)]);
}

#[tokio::test]
async fn failures_inside_a_stream_are_api_errors() {
    let error = json!({ "code": "server_error", "message": "no" });
    for event in [
        json!({ "type": "error", "code": "server_error", "message": "no" }),
        json!({ "type": "error", "error": error }),
        json!({ "type": "response.failed", "response": { "status": "failed", "error": error } }),
    ] {
        let seen = events(&[text("hi"), event]).await;
        assert!(
            matches!(seen.last(), Some(Err(ProviderError::Api { status: 500, message, .. }))
                if message == "no"),
            "{seen:?}"
        );
    }
}

#[tokio::test]
async fn a_stream_without_its_final_event_never_ends_well() {
    let mut wire = sse_wire(&[text("hi"), call("call_1")]);
    wire.push_str("data: [DONE]\n\n");
    let seen = collect(decode(one_chunk(wire))).await;
    assert!(
        matches!(seen.last(), Some(Err(ProviderError::Transport(_)))),
        "{seen:?}"
    );
    assert!(
        !seen
            .iter()
            .any(|event| matches!(event, Ok(StreamEvent::ToolCall { .. })))
    );
}

#[tokio::test]
async fn malformed_events_are_never_certified() {
    let mut unmetered = ended("completed");
    unmetered["response"]["usage"] = Value::Null;
    for bad in [
        json!({}),
        json!({ "type": "response.output_text.delta", "delta": 4 }),
        json!({ "type": "response.completed" }),
        json!({ "type": "response.output_item.done", "item": { "type": "function_call" } }),
        call("call_1"),
        unmetered,
    ] {
        assert_uncertified(&events(&[call("call_1"), bad, ended("completed")]).await);
    }
    assert_uncertified(&collect(decode(one_chunk("data: nope\n\n".into()))).await);
}

#[tokio::test]
async fn an_event_repeating_a_long_prompt_fits_and_calls_are_bounded() {
    let mut long = ended("completed");
    long["response"]["instructions"] = json!("x".repeat(3 * 1024 * 1024));
    let seen = released(events(&[text("hi"), long]).await);
    assert_eq!(seen.last(), Some(&end(StopReason::EndTurn)));

    let mut huge = call("call_1");
    huge["item"]["arguments"] = json!("x".repeat(MAX_STREAM_BLOCK_BYTES));
    assert_uncertified(&events(&[huge, ended("completed")]).await);
    let many: Vec<Value> = (0..=MAX_STREAM_RESPONSE_BLOCKS)
        .map(|index| call(&format!("call_{index}")))
        .chain([ended("completed")])
        .collect();
    assert_uncertified(&events(&many).await);
}
