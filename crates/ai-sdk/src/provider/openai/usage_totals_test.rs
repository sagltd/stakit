//! An optional total is never below its counters; above them it is output the
//! host left out of `completion_tokens`.
use super::decoded;
use crate::StreamEvent;
use crate::provider::openai::response::parse_response;
use crate::provider::test_util::assert_uncertified;
use serde_json::json;

#[test]
fn absent_total_is_valid_but_a_present_total_must_cover_its_counters() {
    for usage in [
        json!({"prompt_tokens":0,"completion_tokens":0}),
        json!({"prompt_tokens":7,"completion_tokens":1,"total_tokens":8}),
    ] {
        assert!(parse_response(&json!({"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}],"usage":usage})).is_ok());
    }
    for usage in [
        json!({"prompt_tokens":7,"completion_tokens":2,"total_tokens":8}),
        json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":null}),
        json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":-1}),
        json!({"prompt_tokens":0,"completion_tokens":0,"total_tokens":"0"}),
        json!({"prompt_tokens":u64::MAX,"completion_tokens":1,"total_tokens":u64::MAX}),
    ] {
        assert!(parse_response(&json!({"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}],"usage":usage})).is_err());
    }
}

#[tokio::test]
async fn stale_partial_total_does_not_reject_fresh_counters_before_final_footer() {
    let events = decoded(&[
        json!({"choices":[{"delta":{"content":"A"},"finish_reason":null}],"usage":{"prompt_tokens":7,"completion_tokens":1,"total_tokens":8}}),
        json!({"choices":[],"usage":{"completion_tokens":2}}),
        json!({"choices":[{"delta":{},"finish_reason":"stop"}]}),
        json!({"choices":[],"usage":{"completion_tokens":3,"total_tokens":10}}),
    ]).await;
    assert!(
        matches!(events.last(),Some(Ok(StreamEvent::End { usage, .. })) if usage.total_input() == 7 && usage.output_tokens == 3)
    );
}

#[tokio::test]
async fn partial_total_is_checked_when_both_counters_become_observed() {
    for total in [8, 7] {
        let events = decoded(&[
            json!({"choices":[{"delta":{"content":"A"},"finish_reason":null}],"usage":{"total_tokens":total}}),
            json!({"choices":[],"usage":{"prompt_tokens":7}}),
            json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"completion_tokens":1}}),
        ]).await;
        if total == 8 {
            assert!(matches!(events.last(), Some(Ok(StreamEvent::End { .. }))));
        } else {
            assert_uncertified(&events);
        }
    }
}

#[test]
fn thinking_counted_only_in_the_total_is_output() {
    let answer = |usage: serde_json::Value| {
        let body =
            json!({"choices":[{"message":{"content":"ok"},"finish_reason":"stop"}],"usage":usage});
        parse_response(&body).unwrap().usage
    };
    let hidden = answer(json!({"prompt_tokens":7,"completion_tokens":1,"total_tokens":58}));
    assert_eq!((hidden.total_input(), hidden.output_tokens), (7, 51));
    let split = answer(json!({
        "prompt_tokens":7,"completion_tokens":1,"total_tokens":58,
        "completion_tokens_details":{"reasoning_tokens":50}
    }));
    assert_eq!((split.output_tokens, split.reasoning_tokens), (51, 50));
}

#[tokio::test]
async fn streamed_thinking_counted_only_in_the_total_is_output() {
    let events = decoded(&[
        json!({"choices":[{"delta":{"content":"A"},"finish_reason":null}],"usage":{"prompt_tokens":7,"completion_tokens":1,"total_tokens":38}}),
        json!({"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":7,"completion_tokens":3,"total_tokens":60}}),
    ]).await;
    assert!(
        matches!(events.last(),Some(Ok(StreamEvent::End { usage, .. })) if usage.total_input() == 7 && usage.output_tokens == 53),
        "{events:?}"
    );
}
