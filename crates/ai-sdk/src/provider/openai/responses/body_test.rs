//! The unified request as a stateless Responses body.
use super::*;
use crate::{SystemPrompt, Thinking};

fn weather(strict: bool) -> ToolDef {
    let mut tool = ToolDef::new("weather", "Reads the weather", json!({ "type": "object" }));
    tool.strict = strict;
    tool
}

#[test]
fn a_tool_turn_becomes_call_and_output_items_in_order() {
    let mut request = ChatRequest::new("gpt-6-luna");
    request.system = Some(SystemPrompt::from("be brief"));
    request.messages = vec![
        Message::user("weather in Oslo?"),
        Message::Assistant(vec![
            AssistantContent::Thinking(Thinking::Redacted {
                data: "opaque".into(),
            }),
            AssistantContent::Text("Looking.".into()),
            AssistantContent::ToolUse {
                id: "call_1".into(),
                name: "weather".into(),
                input: json!({ "city": "Oslo" }),
            },
        ]),
        Message::User(vec![
            UserContent::Text("and tomorrow?".into()),
            UserContent::ToolResult {
                id: "call_1".into(),
                content: vec![ToolResultPart::Text("-3".into())],
                is_error: false,
            },
        ]),
    ];
    let body = build_body("gpt-6-luna", &request, false);
    assert_eq!(body["instructions"], "be brief");
    assert_eq!(body["store"], false, "nothing is kept at the vendor");
    assert!(body.get("stream").is_none());
    assert_eq!(
        body["input"],
        json!([
            { "role": "user", "content": [{ "type": "input_text", "text": "weather in Oslo?" }] },
            { "role": "assistant", "content": "Looking." },
            {
                "type": "function_call",
                "call_id": "call_1",
                "name": "weather",
                "arguments": "{\"city\":\"Oslo\"}",
            },
            { "type": "function_call_output", "call_id": "call_1", "output": "-3" },
            { "role": "user", "content": [{ "type": "input_text", "text": "and tomorrow?" }] },
        ])
    );
}

#[test]
fn every_tool_states_whether_it_is_strict() {
    let mut request = ChatRequest::new("m");
    request.tools = vec![weather(false), weather(true)].into();
    request.parallel_tool_calls = Some(false);
    request.tool_choice = ToolChoice::Tool("weather".into());
    let body = build_body("m", &request, true);
    assert_eq!(body["tools"][0]["strict"], false);
    assert_eq!(body["tools"][1]["strict"], true);
    assert_eq!(body["tools"][0]["name"], "weather");
    assert_eq!(body["parallel_tool_calls"], false);
    assert_eq!(body["stream"], true);
    assert_eq!(
        body["tool_choice"],
        json!({ "type": "function", "name": "weather" })
    );
    request.tool_choice = ToolChoice::Any;
    assert_eq!(build_body("m", &request, true)["tool_choice"], "required");
}

#[test]
fn media_travels_as_input_parts_also_inside_a_tool_result() {
    let png = || Image::Base64 {
        media_type: "image/png".into(),
        data: bytes::Bytes::from_static(b"png"),
    };
    let mut request = ChatRequest::new("m");
    request.messages = vec![Message::User(vec![
        UserContent::ToolResult {
            id: "call_1".into(),
            content: vec![
                ToolResultPart::Text("shot".into()),
                ToolResultPart::Image(png()),
            ],
            is_error: false,
        },
        UserContent::Image(Image::Url {
            url: "https://x/y.png".into(),
        }),
        UserContent::Document(Document::Url {
            url: "https://x/y.pdf".into(),
        }),
        UserContent::Document(Document::Base64 {
            media_type: "application/pdf".into(),
            data: bytes::Bytes::from_static(b"pdf"),
        }),
    ])];
    let body = build_body("m", &request, false);
    assert_eq!(
        body["input"],
        json!([
            {
                "type": "function_call_output",
                "call_id": "call_1",
                "output": [
                    { "type": "input_text", "text": "shot" },
                    { "type": "input_image", "image_url": "data:image/png;base64,cG5n" },
                ],
            },
            {
                "role": "user",
                "content": [
                    { "type": "input_image", "image_url": "https://x/y.png" },
                    { "type": "input_file", "file_url": "https://x/y.pdf" },
                    {
                        "type": "input_file",
                        "filename": "document.pdf",
                        "file_data": "data:application/pdf;base64,cGRm",
                    },
                ],
            },
        ])
    );
}

#[test]
fn extra_fields_carry_reasoning_and_win_over_generated_ones() {
    let mut request = ChatRequest::new("gpt-6-luna");
    request.max_tokens = 1_000_000;
    request.temperature = Some(0.5);
    request.cache_key = Some("conversation".into());
    request
        .extra
        .insert("reasoning".into(), json!({ "effort": "high" }));
    let body = build_body("gpt-6-luna", &request, false);
    assert_eq!(body["reasoning"]["effort"], "high");
    assert_eq!(body["max_output_tokens"], 128_000, "the model's own limit");
    assert_eq!(body["prompt_cache_key"], "conversation");
    assert!(body.get("temperature").is_none(), "it takes no sampling");
    request.extra.insert("max_output_tokens".into(), json!(7));
    assert_eq!(
        build_body("gpt-6-luna", &request, false)["max_output_tokens"],
        7
    );
}
