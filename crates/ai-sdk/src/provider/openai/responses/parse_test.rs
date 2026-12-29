//! Complete Responses answers: content, stop reason and disjoint usage.
use serde_json::json;

use super::*;
use crate::provider::test_util::expect_decode_error;

fn answer(status: &str, output: &Value) -> Value {
    json!({
        "status": status,
        "output": output,
        "usage": {
            "input_tokens": 100,
            "input_tokens_details": {
                "cached_tokens": 60,
                "cache_write_tokens": 30,
                "cache_write_tokens_details": { "ttl_12h_tokens": 10 },
            },
            "output_tokens": 20,
            "output_tokens_details": { "reasoning_tokens": 12 },
        },
    })
}

fn call(id: &str) -> Value {
    json!({ "type": "function_call", "call_id": id, "name": "weather", "arguments": "{\"c\":1}" })
}

fn text(text: &str) -> Value {
    json!({ "type": "message", "content": [{ "type": "output_text", "text": text }] })
}

#[test]
fn reasoning_text_and_calls_keep_their_order() {
    let reasoning = json!({
        "type": "reasoning",
        "encrypted_content": "opaque",
        "summary": [{ "type": "summary_text", "text": "a" }, { "type": "summary_text", "text": "b" }],
    });
    let silent = json!({ "type": "reasoning", "summary": [] });
    let output = json!([reasoning, silent, text("Looking."), call("call_1")]);
    let parsed = response(&answer("completed", &output)).expect("valid answer");
    assert_eq!(parsed.stop, StopReason::ToolUse);
    assert_eq!(
        parsed.content,
        [
            AssistantContent::Thinking(Thinking::Visible {
                text: "a\n\nb".into(),
                signature: None,
            }),
            AssistantContent::Text("Looking.".into()),
            AssistantContent::ToolUse {
                id: "call_1".into(),
                name: "weather".into(),
                input: json!({ "c": 1 }),
            },
        ]
    );
}

#[test]
fn usage_is_split_into_disjoint_buckets() {
    let parsed = response(&answer("completed", &json!([text("hi")]))).expect("valid answer");
    assert_eq!(parsed.stop, StopReason::EndTurn);
    assert_eq!(
        parsed.usage,
        Usage {
            input_tokens: 10,
            output_tokens: 20,
            cache_create_tokens: 30,
            cache_create_1h_tokens: 10,
            cache_read_tokens: 60,
            reasoning_tokens: 12,
        }
    );
    assert_eq!(parsed.usage.total_input(), 100);
}

#[test]
fn a_cut_answer_says_why_and_exposes_no_call() {
    for (reason, stop) in [
        (json!("max_output_tokens"), StopReason::MaxTokens),
        (json!("content_filter"), StopReason::Refusal),
        (json!("later"), StopReason::Other("later".into())),
        (Value::Null, StopReason::Other("incomplete".into())),
    ] {
        let mut value = answer("incomplete", &json!([text("par"), call("call_1")]));
        value["incomplete_details"] = json!({ "reason": reason });
        let parsed = response(&value).expect("a cut answer is one");
        assert_eq!(parsed.stop, stop);
        assert_eq!(parsed.content, [AssistantContent::Text("par".into())]);
    }
}

#[test]
fn a_refusal_is_text_and_a_stop_reason() {
    let refusal =
        json!([{ "type": "message", "content": [{ "type": "refusal", "refusal": "No." }] }]);
    let parsed = response(&answer("completed", &refusal)).expect("valid answer");
    assert_eq!(parsed.stop, StopReason::Refusal);
    assert_eq!(parsed.content, [AssistantContent::Text("No.".into())]);
}

#[test]
fn a_failed_answer_is_the_api_error_it_states() {
    for (code, expected) in [("rate_limit_exceeded", 429), ("server_error", 500)] {
        let value = json!({ "status": "failed", "error": { "code": code, "message": "no" } });
        let error = response(&value).expect_err("failed");
        assert!(
            matches!(&error, ProviderError::Api { status, kind, message, .. }
                if *status == expected && kind == code && message == "no"),
            "{error:?}"
        );
    }
}

#[test]
fn an_answer_missing_anything_certain_is_refused() {
    let valid = answer("completed", &json!([text("hi")]));
    let without = |pointer: &str| {
        let mut value = valid.clone();
        *value.pointer_mut(pointer).expect("field") = Value::Null;
        value
    };
    for value in [
        json!({}),
        without("/status"),
        without("/output"),
        without("/usage"),
        without("/usage/input_tokens"),
        without("/usage/output_tokens"),
        without("/output/0/type"),
        without("/output/0/content"),
        answer("in_progress", &json!([])),
        answer("completed", &json!([call("a"), call("a")])),
        answer("completed", &json!([call("")])),
        answer(
            "completed",
            &json!([{ "type": "function_call", "call_id": "a", "name": "f", "arguments": "{" }]),
        ),
    ] {
        expect_decode_error(response(&value));
    }
}

#[test]
fn details_beyond_their_total_are_not_usage() {
    for (pointer, tokens) in [
        ("/usage/input_tokens_details/cached_tokens", 71),
        ("/usage/input_tokens_details/cache_write_tokens", 41),
        ("/usage/output_tokens_details/reasoning_tokens", 21),
    ] {
        let mut value = answer("completed", &json!([text("hi")]));
        *value.pointer_mut(pointer).expect("field") = json!(tokens);
        expect_decode_error(response(&value));
    }
}
