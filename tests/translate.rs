// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Translation, judged by what `caig` then puts on the wire.

use caig::Request;
use caix::translate::{Error, Notice, Payload, Source, Target, Translation, translate};
use serde_json::{Value, json};

fn run(from: Source, to: Target, document: &Value) -> Result<Translation, Error> {
    translate(from, to, document.to_string().as_bytes())
}

fn request(from: Source, to: Target, document: &Value) -> (Request, Vec<Notice>) {
    let translation = run(from, to, document).expect("a translation");
    match translation.payload {
        Payload::Request(request) => (*request, translation.notices),
        Payload::Tools(_) => panic!("expected a request"),
    }
}

fn tools(from: Source, document: &Value) -> (Value, Vec<Notice>) {
    let translation = run(from, Target::OpenAiCompat, document).expect("a translation");
    assert!(matches!(translation.payload, Payload::Tools(_)));
    let json = translation.payload.to_json().unwrap();
    (serde_json::from_str(&json).unwrap(), translation.notices)
}

fn openai_wire(request: &Request) -> Value {
    caig::openai_compat::request_body(request, false).unwrap()
}

fn anthropic_wire(request: &Request) -> Value {
    caig::anthropic::request_body(request, false).unwrap()
}

/// An Anthropic conversation with two tool calls and their results.
fn anthropic_conversation() -> Value {
    json!({
        "model": "m",
        "max_tokens": 64,
        "system": [{"type": "text", "text": "one"}, {"type": "text", "text": "two"}],
        "tools": [{"name": "look", "description": "Look up.", "input_schema": {"type": "object"}}],
        "tool_choice": {"type": "auto"},
        "messages": [
            {"role": "user", "content": "go"},
            {"role": "assistant", "content": [
                {"type": "text", "text": "looking"},
                {"type": "tool_use", "id": "t1", "name": "look", "input": {"q": "a"}},
                {"type": "tool_use", "id": "t2", "name": "look", "input": {}}
            ]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": "first"},
                {"type": "tool_result", "tool_use_id": "t2", "content": [{"type": "text", "text": "second"}]},
                {"type": "text", "text": "and now"}
            ]}
        ]
    })
}

#[test]
fn anthropic_tool_results_reach_an_openai_provider() {
    let (request, notices) = request(
        Source::Anthropic,
        Target::OpenAiCompat,
        &anthropic_conversation(),
    );
    assert_eq!(notices, [Notice::Joined("$.system".to_string())]);
    let wire = openai_wire(&request);
    assert_eq!(
        wire["messages"],
        json!([
            {"role": "system", "content": "one\n\ntwo"},
            {"role": "user", "content": "go"},
            {"role": "assistant", "content": "looking", "tool_calls": [
                {"id": "t1", "type": "function", "function": {"name": "look", "arguments": "{\"q\":\"a\"}"}},
                {"id": "t2", "type": "function", "function": {"name": "look", "arguments": "{}"}}
            ]},
            {"role": "tool", "tool_call_id": "t1", "content": "first"},
            {"role": "tool", "tool_call_id": "t2", "content": "second"},
            {"role": "user", "content": "and now"}
        ])
    );
    assert_eq!(wire["tools"][0]["function"]["name"], "look");
    assert_eq!(wire["max_tokens"], 64);
}

#[test]
fn an_openai_conversation_reaches_an_anthropic_provider() {
    let (request, notices) = request(
        Source::OpenAiCompat,
        Target::Anthropic,
        &json!({
            "model": "m",
            "max_completion_tokens": 32,
            "temperature": 0.5,
            "stream": true,
            "stream_options": {"include_usage": true},
            "stop": null,
            "tools": [{"type": "function", "function": {"name": "look"}}],
            "messages": [
                {"role": "system", "content": "one"},
                {"role": "developer", "content": [{"type": "text", "text": "two"}]},
                {"role": "user", "content": "go"},
                {"role": "assistant", "content": null, "refusal": null, "tool_calls": [
                    {"id": "t1", "type": "function", "function": {"name": "look", "arguments": "{\"q\":1}"}},
                    {"id": "t2", "type": "function", "function": {"name": "look", "arguments": "{}"}}
                ]},
                {"role": "tool", "tool_call_id": "t1", "content": "first"},
                {"role": "tool", "tool_call_id": "t2", "content": "second"}
            ]
        }),
    );
    assert_eq!(notices, [Notice::Joined("$.messages".to_string())]);
    assert!(request.stream);
    let wire = anthropic_wire(&request);
    assert_eq!(wire["system"], "one\n\ntwo");
    assert_eq!(wire["max_tokens"], 32);
    assert_eq!(
        wire["messages"],
        json!([
            {"role": "user", "content": [{"type": "text", "text": "go"}]},
            {"role": "assistant", "content": [
                {"type": "tool_use", "id": "t1", "name": "look", "input": {"q": 1}},
                {"type": "tool_use", "id": "t2", "name": "look", "input": {}}
            ]},
            // Both results in one turn, as Anthropic requires.
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text": "first"}]},
                {"type": "tool_result", "tool_use_id": "t2", "content": [{"type": "text", "text": "second"}]}
            ]}
        ])
    );
    assert_eq!(
        wire["tools"][0]["input_schema"],
        json!({"type": "object", "properties": {}})
    );
}

#[test]
fn images_cross_in_both_directions() {
    let anthropic = json!({"model": "m", "messages": [{"role": "user", "content": [
        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "aGk="}},
        {"type": "text", "text": "what"},
        {"type": "text", "text": "is it"}
    ]}]});
    let openai = json!({"model": "m", "messages": [{"role": "user", "content": [
        {"type": "image_url", "image_url": {"url": "data:image/png;base64,aGk=", "detail": "auto"}},
        {"type": "text", "text": "what"},
        {"type": "text", "text": "is it"}
    ]}]});
    let (from_anthropic, notices) = request(Source::Anthropic, Target::OpenAiCompat, &anthropic);
    // Beside an image `caig` keeps the texts apart, so nothing is joined.
    assert_eq!(notices, []);
    let (from_openai, _) = request(Source::OpenAiCompat, Target::Anthropic, &openai);
    assert_eq!(from_anthropic, from_openai);
    assert_eq!(
        openai_wire(&from_anthropic)["messages"][0]["content"][0]["image_url"]["url"],
        "data:image/png;base64,aGk="
    );
}

#[test]
fn several_texts_of_a_message_stay_apart() {
    let document = json!({"model": "m", "messages": [
        {"role": "user", "content": [{"type": "text", "text": "a"}, {"type": "text", "text": "b"}]},
        {"role": "assistant", "content": [
            {"type": "text", "text": "c"},
            {"type": "text", "text": "d"},
            {"type": "tool_use", "id": "t1", "name": "look", "input": {}}
        ]},
        {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": [
            {"type": "text", "text": "e"}, {"type": "text", "text": "f"}
        ]}]}
    ]});
    let (request, notices) = request(Source::Anthropic, Target::OpenAiCompat, &document);
    assert_eq!(notices, []);
    let wire = openai_wire(&request);
    for (message, texts) in [(0, ["a", "b"]), (1, ["c", "d"]), (2, ["e", "f"])] {
        assert_eq!(
            wire["messages"][message]["content"],
            json!([{"type": "text", "text": texts[0]}, {"type": "text", "text": texts[1]}])
        );
    }
}

/// An Anthropic request with every setting `caig` can carry.
fn anthropic_settings() -> Value {
    json!({
        "model": "m",
        "max_tokens": 64,
        "temperature": 1,
        "top_p": 0.9,
        "top_k": 40,
        "stop_sequences": ["END"],
        "metadata": {"user_id": "u-1"},
        "service_tier": "auto",
        "inference_geo": "eu",
        "container": "c-1",
        "thinking": {"type": "enabled", "budget_tokens": 1024, "display": "omitted"},
        "output_config": {"effort": "high", "format": {"type": "json_schema", "schema": {"type": "object"}}},
        "tools": [{"name": "look", "input_schema": {"type": "object"}, "strict": true}],
        "tool_choice": {"type": "tool", "name": "look", "disable_parallel_tool_use": true},
        "messages": [
            {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "look", "input": {}}]},
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": "no", "is_error": true}]}
        ]
    })
}

#[test]
fn every_setting_of_an_anthropic_request_reaches_an_anthropic_provider() {
    let document = anthropic_settings();
    let (request, notices) = request(Source::Anthropic, Target::Anthropic, &document);
    assert_eq!(notices, []);
    let wire = anthropic_wire(&request);
    for field in [
        "temperature",
        "top_p",
        "top_k",
        "stop_sequences",
        "metadata",
        "service_tier",
        "inference_geo",
        "container",
        "thinking",
        "output_config",
        "tool_choice",
    ] {
        assert_eq!(wire[field], document[field], "{field}");
    }
    assert_eq!(wire["tools"][0]["strict"], true);
    assert_eq!(wire["messages"][1]["content"][0]["is_error"], true);
}

#[test]
fn an_openai_request_keeps_its_settings() {
    let document = json!({
        "model": "m",
        "temperature": 1.5,
        "top_p": 0.9,
        "stop": "END",
        "reasoning_effort": "high",
        "service_tier": "flex",
        "user": "u-1",
        "parallel_tool_calls": false,
        "tool_choice": {"type": "function", "function": {"name": "look"}},
        "response_format": {"type": "json_schema", "json_schema":
            {"name": "answer", "strict": true, "schema": {"type": "object"}}},
        "tools": [{"type": "function", "function": {"name": "look", "strict": true}}],
        "messages": [{"role": "user", "content": "hi"}]
    });
    let (request, notices) = request(Source::OpenAiCompat, Target::OpenAiCompat, &document);
    assert_eq!(
        notices,
        [Notice::Dropped(
            "$.response_format.json_schema.name".to_string()
        )]
    );
    let wire = openai_wire(&request);
    for field in [
        "temperature",
        "top_p",
        "reasoning_effort",
        "service_tier",
        "user",
        "parallel_tool_calls",
        "tool_choice",
    ] {
        assert_eq!(wire[field], document[field], "{field}");
    }
    assert_eq!(wire["stop"], json!(["END"]));
    assert_eq!(
        wire["response_format"]["json_schema"]["schema"],
        json!({"type": "object"})
    );
    assert_eq!(wire["tools"][0]["function"]["strict"], true);
}

#[test]
fn thinking_turned_off_is_carried_or_told() {
    let document = json!({"model": "m", "max_tokens": 1, "thinking": {"type": "disabled"},
        "messages": [{"role": "user", "content": "hi"}]});

    let (kept, notices) = request(Source::Anthropic, Target::Anthropic, &document);
    assert_eq!(notices, []);
    assert_eq!(
        anthropic_wire(&kept)["thinking"],
        json!({"type": "disabled"})
    );

    let (left, notices) = request(Source::Anthropic, Target::OpenAiCompat, &document);
    assert!(left.thinking.is_none());
    assert_eq!(notices, [Notice::ThinkingNotOff("$.thinking".to_string())]);
    assert_eq!(
        notices[0].to_string(),
        "dropped: $.thinking (the target is not told to not think: a reasoning model may)"
    );
}

#[test]
fn documents_addresses_and_thinking_reach_an_anthropic_provider() {
    let blocks = json!([
        {"type": "image", "source": {"type": "url", "url": "https://example.org/a.png"}},
        {"type": "document", "title": "one.pdf",
            "source": {"type": "base64", "media_type": "application/pdf", "data": "aGk="}},
        {"type": "document", "source": {"type": "url", "url": "https://example.org/a.pdf"}}
    ]);
    let thought = json!([
        {"type": "thinking", "thinking": "t", "signature": "sig"},
        {"type": "redacted_thinking", "data": "r"},
        {"type": "text", "text": "done"}
    ]);
    let document = json!({"model": "m", "max_tokens": 1, "messages": [
        {"role": "user", "content": blocks},
        {"role": "assistant", "content": thought},
        {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t", "content": blocks}]}
    ]});
    let (request, notices) = request(Source::Anthropic, Target::Anthropic, &document);
    assert_eq!(notices, []);
    let wire = anthropic_wire(&request);
    assert_eq!(wire["messages"][0]["content"], blocks);
    assert_eq!(wire["messages"][1]["content"], thought);
    assert_eq!(wire["messages"][2]["content"][0]["content"], blocks);
}

#[test]
fn a_thinking_block_takes_no_cache_mark() {
    let document = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "assistant",
        "content": [{"type": "thinking", "thinking": "t", "signature": "s",
            "cache_control": {"type": "ephemeral"}}]}]});
    let (request, notices) = request(Source::Anthropic, Target::Anthropic, &document);
    assert_eq!(
        notices,
        [Notice::CacheMark(
            "$.messages[0].content[0].cache_control".to_string()
        )]
    );
    anthropic_wire(&request);
}

#[test]
fn files_and_image_addresses_cross_from_openai() {
    let document = json!({"model": "m", "messages": [{"role": "user", "content": [
        {"type": "image_url", "image_url": {"url": "https://example.org/a.png"}},
        {"type": "file", "file": {"filename": "one.pdf",
            "file_data": "data:application/pdf;base64,aGk="}}
    ]}]});

    let (to_openai, notices) = request(Source::OpenAiCompat, Target::OpenAiCompat, &document);
    assert_eq!(notices, []);
    assert_eq!(openai_wire(&to_openai)["messages"], document["messages"]);

    let (to_anthropic, _) = request(Source::OpenAiCompat, Target::Anthropic, &document);
    assert_eq!(
        anthropic_wire(&to_anthropic)["messages"][0]["content"],
        json!([
            {"type": "image", "source": {"type": "url", "url": "https://example.org/a.png"}},
            {"type": "document", "title": "one.pdf",
                "source": {"type": "base64", "media_type": "application/pdf", "data": "aGk="}}
        ])
    );
}

#[test]
fn an_address_with_login_details_is_refused_and_not_repeated() {
    // Assembled here so that no key-shaped literal stands in the source.
    let url = ["https://user:", "hunter2", "@example.org/a.png"].concat();
    let document = json!({"model": "m", "messages": [{"role": "user", "content": [
        {"type": "image", "source": {"type": "url", "url": url}}]}]});
    let error = run(Source::Anthropic, Target::Anthropic, &document).unwrap_err();
    assert_eq!(
        error.to_string(),
        "unsupported: $.messages[0].content[0].source.url (not an http address without login details)"
    );
}

#[test]
fn a_tool_choice_says_what_it_said() {
    let chosen = |extra: Value| {
        let mut document = json!({"model": "m", "max_tokens": 1,
            "tools": [{"type": "function", "function": {"name": "f"}}],
            "messages": [{"role": "user", "content": "hi"}]});
        for (key, value) in extra.as_object().unwrap() {
            document[key] = value.clone();
        }
        let (request, _) = request(Source::OpenAiCompat, Target::Anthropic, &document);
        anthropic_wire(&request)
            .get("tool_choice")
            .cloned()
            .unwrap_or(Value::Null)
    };
    assert_eq!(chosen(json!({})), Value::Null);
    assert_eq!(chosen(json!({"tool_choice": "auto"})), Value::Null);
    assert_eq!(
        chosen(json!({"tool_choice": "none"})),
        json!({"type": "none"})
    );
    assert_eq!(
        chosen(json!({"tool_choice": "required"})),
        json!({"type": "any"})
    );
    assert_eq!(
        chosen(json!({"parallel_tool_calls": false})),
        json!({"type": "auto", "disable_parallel_tool_use": true})
    );
}

#[test]
fn cache_marks_are_carried_to_anthropic_and_named_for_openai() {
    let hint = json!({"type": "ephemeral"});
    let long = json!({"type": "ephemeral", "ttl": "1h"});
    let document = json!({
        "model": "m",
        "max_tokens": 1,
        "system": [{"type": "text", "text": "s", "cache_control": long}],
        "tools": [{"name": "look", "input_schema": {"type": "object"}, "cache_control": hint}],
        "messages": [
            {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": "look", "input": {}}]},
            {"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": "t", "content": "r"},
                {"type": "text", "text": "hi", "cache_control": hint}
            ]}
        ]
    });

    let (kept, notices) = request(Source::Anthropic, Target::Anthropic, &document);
    assert_eq!(notices, []);
    let wire = anthropic_wire(&kept);
    assert_eq!(wire["system"][0]["cache_control"], long);
    assert_eq!(wire["tools"][0]["cache_control"], hint);
    assert_eq!(wire["messages"][2]["content"][0]["cache_control"], hint);

    let (left, notices) = request(Source::Anthropic, Target::OpenAiCompat, &document);
    assert!(left.cache.is_empty());
    assert_eq!(
        notices,
        [
            Notice::CacheMark("$.system[0].cache_control".to_string()),
            Notice::CacheMark("$.tools[0].cache_control".to_string()),
            Notice::CacheMark("$.messages[1].content[1].cache_control".to_string()),
        ]
    );
}

#[test]
fn a_mark_with_no_place_in_the_request_is_named() {
    let hint = json!({"type": "ephemeral"});
    let document = json!({
        "model": "m",
        "max_tokens": 1,
        "cache_control": hint,
        "tools": [{"name": "look", "input_schema": {"type": "object"},
            "cache_control": {"type": "ephemeral", "scope": "s"}}],
        "messages": [{"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t",
            "content": [{"type": "text", "text": "r", "cache_control": hint}]}]}]
    });
    let (request, notices) = request(Source::Anthropic, Target::Anthropic, &document);
    assert!(request.cache.is_empty());
    assert_eq!(
        notices,
        [
            Notice::CacheMark("$.tools[0].cache_control".to_string()),
            Notice::CacheMark("$.cache_control".to_string()),
            Notice::CacheMark("$.messages[0].content[0].content[0].cache_control".to_string()),
        ]
    );

    // A list of tools alone has no request to mark.
    let translation = run(
        Source::Anthropic,
        Target::Anthropic,
        &json!({"tools": [{"name": "f", "input_schema": {}, "cache_control": hint}]}),
    )
    .unwrap();
    assert!(matches!(translation.payload, Payload::Tools(_)));
    assert_eq!(
        translation.notices,
        [Notice::CacheMark("$.tools[0].cache_control".to_string())]
    );
}

#[test]
fn tool_lists_of_all_three_protocols_become_one() {
    let schema = json!({"type": "object", "properties": {"q": {"type": "string"}}});
    let expected =
        json!({"tools": [{"name": "look", "description": "Look up.", "input_schema": schema}]});

    let (mcp, notices) = tools(
        Source::Mcp,
        &json!({"tools": [{"name": "look", "title": "Look", "description": "Look up.",
            "inputSchema": schema, "annotations": {"readOnlyHint": true}}]}),
    );
    assert_eq!(mcp, expected);
    assert_eq!(
        notices,
        [
            Notice::Dropped("$.tools[0].title".to_string()),
            Notice::Dropped("$.tools[0].annotations".to_string()),
        ]
    );

    let (anthropic, _) = tools(
        Source::Anthropic,
        &json!({"tools": [{"name": "look", "description": "Look up.", "input_schema": schema}]}),
    );
    assert_eq!(anthropic, expected);

    let (openai, _) = tools(
        Source::OpenAiCompat,
        &json!({"tools": [{"type": "function", "function":
            {"name": "look", "description": "Look up.", "parameters": schema, "strict": false}}]}),
    );
    assert_eq!(openai, expected);
}

/// What must be refused: the source, the target, the document and the start of
/// the message.
fn refusals() -> Vec<(Source, Target, Value, &'static str)> {
    use Source::{Anthropic, Mcp, OpenAiCompat};
    let to_anthropic = Target::Anthropic;
    let to_openai = Target::OpenAiCompat;

    let base = |extra: Value| {
        let mut document = json!({"model": "m", "messages": [{"role": "user", "content": "hi"}]});
        for (key, value) in extra.as_object().unwrap() {
            document[key] = value.clone();
        }
        document
    };
    let turn =
        |role: &str, block: Value| base(json!({"messages": [{"role": role, "content": [block]}]}));

    let mut cases = Vec::new();
    for (extra, message) in [
        (json!({"made_up": 1}), "unsupported: $.made_up"),
        (json!({"top_k": 5}), "unsupported: $.top_k"),
        (
            json!({"thinking": {"type": "enabled", "budget_tokens": 9}}),
            "unsupported: $.thinking",
        ),
        (
            json!({"inference_geo": "eu"}),
            "unsupported: $.inference_geo",
        ),
        (json!({"container": "c"}), "unsupported: $.container"),
        (
            json!({"metadata": {"made_up": "x"}}),
            "unsupported: $.metadata.made_up",
        ),
        (
            json!({"tools": [{"type": "web_search_1", "name": "s"}]}),
            "unsupported: $.tools[0].type",
        ),
        (json!({"temperature": 1.5}), "invalid: $.temperature"),
        (json!({"max_tokens": 0}), "invalid: $.max_tokens"),
        (json!({"model": ""}), "invalid: $.model"),
        (json!({"messages": []}), "invalid: $.messages"),
        (
            json!({"messages": [{"role": "system", "content": "s"}]}),
            "unsupported: $.messages[0].role",
        ),
        (
            json!({"messages": [{"role": "user", "content": []}]}),
            "invalid: $.messages[0].content",
        ),
    ] {
        cases.push((Anthropic, to_openai, base(extra), message));
    }
    for (role, block, message) in [
        (
            "user",
            json!({"type": "document", "source": {"type": "url", "url": "https://example.org/a.pdf"}}),
            "unsupported: $.messages[0].content[0].source.type",
        ),
        (
            "user",
            json!({"type": "document", "source": {"type": "text", "media_type": "text/plain", "data": "d"}}),
            "unsupported: $.messages[0].content[0].source.type",
        ),
        (
            "user",
            json!({"type": "document", "context": "c", "source":
                {"type": "base64", "media_type": "application/pdf", "data": "aGk="}}),
            "unsupported: $.messages[0].content[0].context",
        ),
        (
            "assistant",
            json!({"type": "redacted_thinking", "data": "d"}),
            "unsupported: $.messages[0].content[0].type (redacted_thinking)",
        ),
        (
            "user",
            json!({"type": "thinking", "thinking": "t", "signature": "s"}),
            "invalid: $.messages[0].content[0].type",
        ),
        (
            "user",
            json!({"type": "text", "text": "a", "made_up": 1}),
            "unsupported: $.messages[0].content[0].made_up",
        ),
        (
            "assistant",
            json!({"type": "thinking", "thinking": "t", "signature": "s"}),
            "unsupported: $.messages[0].content[0].type (thinking)",
        ),
        (
            "user",
            json!({"type": "image", "source": {"type": "file", "file_id": "f"}}),
            "unsupported: $.messages[0].content[0].source.type",
        ),
        (
            "user",
            json!({"type": "tool_result", "tool_use_id": "t", "is_error": true}),
            "unsupported: $.messages[0].content[0].is_error",
        ),
        (
            "user",
            json!({"type": "tool_use", "id": "t", "name": "n", "input": {}}),
            "invalid: $.messages[0].content[0].type",
        ),
        (
            "user",
            json!({"type": "tool_result", "tool_use_id": "t", "content": [
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "aGk="}}]}),
            "unsupported: $.messages[0].content[0].content[0]",
        ),
    ] {
        cases.push((Anthropic, to_openai, turn(role, block), message));
    }
    cases.push((
        Anthropic,
        to_openai,
        base(json!({"messages": [{"role": "user", "content": [
            {"type": "text", "text": "a"}, {"type": "tool_result", "tool_use_id": "t"}]}]})),
        "invalid: $.messages[0].content: expected tool results before any other block",
    ));

    for (extra, message) in [
        (json!({"n": 2}), "unsupported: $.n"),
        (
            json!({"response_format": {"type": "json_object"}}),
            "unsupported: $.response_format",
        ),
        (json!({"seed": 1}), "unsupported: $.seed"),
        (
            json!({"response_format": {"type": "json_schema", "json_schema":
                {"name": "n", "schema": {}}}}),
            "unsupported: $.response_format.json_schema.strict",
        ),
        (
            json!({"tool_choice": {"type": "allowed_tools"}}),
            "unsupported: $.tool_choice.type",
        ),
        (
            json!({"max_tokens": 1, "max_completion_tokens": 2}),
            "invalid: $.max_completion_tokens",
        ),
        (
            json!({"messages": [{"role": "user", "name": "n", "content": "hi"}]}),
            "unsupported: $.messages[0].name",
        ),
        (
            json!({"messages": [{"role": "user", "content": "hi"}, {"role": "system", "content": "s"}]}),
            "unsupported: $.messages[1].role",
        ),
        (
            json!({"messages": [{"role": "system", "content": "s"}]}),
            "invalid: $.messages",
        ),
        (
            json!({"messages": [{"role": "function", "content": "x"}]}),
            "unsupported: $.messages[0].role (function)",
        ),
        (
            json!({"messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "ftp://example.org/a.png"}}]}]}),
            "unsupported: $.messages[0].content[0].image_url.url",
        ),
        (
            json!({"messages": [{"role": "user", "content": [{"type": "file", "file": {"file_id": "f"}}]}]}),
            "unsupported: $.messages[0].content[0].file.file_id",
        ),
        (
            json!({"messages": [{"role": "user", "content": [{"type": "file", "file": {"file_data": "aGk="}}]}]}),
            "unsupported: $.messages[0].content[0].file.file_data",
        ),
        (
            json!({"messages": [{"role": "user", "content": [{"type": "input_audio", "input_audio": {}}]}]}),
            "unsupported: $.messages[0].content[0].type (input_audio)",
        ),
        (
            json!({"messages": [{"role": "assistant", "content": null}]}),
            "invalid: $.messages[0].content",
        ),
        (
            json!({"messages": [{"role": "assistant", "tool_calls": [{"id": "t", "type": "function", "function": {"name": "f", "arguments": "not json"}}]}]}),
            "invalid: $.messages[0].tool_calls[0].function.arguments",
        ),
    ] {
        cases.push((OpenAiCompat, to_anthropic, base(extra), message));
    }
    cases.push((
        OpenAiCompat,
        to_anthropic,
        base(json!({"temperature": 1.5})),
        "unsupported: $.temperature",
    ));
    cases.push((
        Mcp,
        to_openai,
        json!({"tools": [], "nextCursor": "c"}),
        "unsupported: $.nextCursor",
    ));
    cases.push((
        Mcp,
        to_openai,
        json!({"result": {"tools": []}}),
        "invalid: $.tools",
    ));
    cases.push((Mcp, to_openai, json!({"tools": null}), "invalid: $.tools"));
    cases.push((Mcp, to_openai, json!([]), "invalid: $"));
    cases
}

#[test]
fn what_would_be_lost_is_refused() {
    for (from, to, document, start) in refusals() {
        match run(from, to, &document) {
            Ok(translation) => panic!("accepted {document}: {translation:?}"),
            Err(error) => assert!(
                error.to_string().starts_with(start),
                "{document}: {error} is not {start}"
            ),
        }
    }
}

#[test]
fn defaults_that_clients_spell_out_say_nothing_new() {
    let document = json!({"model": "m", "messages": [{"role": "user", "content": "hi"}],
        "top_p": 1, "presence_penalty": 0, "frequency_penalty": 0.0, "logit_bias": {},
        "logprobs": false, "response_format": {"type": "text"}, "n": 1, "store": false,
        "stop": [], "tool_choice": "auto", "parallel_tool_calls": true, "seed": null,
        "prompt_cache_key": "k", "safety_identifier": "s"});
    let (request, notices) = request(Source::OpenAiCompat, Target::OpenAiCompat, &document);
    assert_eq!(
        openai_wire(&request),
        json!({"model": "m", "messages": [{"role": "user", "content": "hi"}], "stream": false,
            "user": "s"})
    );
    assert_eq!(notices, [Notice::Dropped("$.prompt_cache_key".to_string())]);
}

#[test]
fn a_higher_temperature_is_kept_for_an_openai_provider() {
    let document =
        json!({"model": "m", "temperature": 1.5, "messages": [{"role": "user", "content": "hi"}]});
    let (request, _) = request(Source::OpenAiCompat, Target::OpenAiCompat, &document);
    assert_eq!(
        request.temperature.map(|number| number.to_string()),
        Some("1.5".to_string())
    );
}

#[test]
fn a_refusal_never_repeats_a_value_or_a_secret_shaped_name() {
    // Assembled here so that no key-shaped literal stands in the source.
    let secret = ["sk", "ant", "0123456789abcdef"].join("-");
    let messages = json!([{"role": "user", "content": "hi"}]);
    for document in [
        json!({"model": "m", "messages": messages, "api_key": secret}),
        json!({"model": "m", "messages": messages, secret.clone(): 1}),
        json!({"model": "m", "messages": [{"role": secret, "content": "hi"}]}),
        json!({"model": "m", "messages": [{"role": "user", "content": [{"type": secret}]}]}),
    ] {
        for from in [Source::Anthropic, Source::OpenAiCompat] {
            let error = run(from, Target::Anthropic, &document).expect_err("refused");
            assert!(!error.to_string().contains("0123456789"), "{error}");
        }
    }
}

#[test]
fn input_that_is_not_json_is_invalid() {
    let error = translate(Source::Anthropic, Target::Anthropic, b"{not json").unwrap_err();
    assert_eq!(error.to_string(), "invalid: $: expected a JSON document");
}

/// The message a document given as text is refused with.
fn refused(from: Source, to: Target, document: &str) -> String {
    match translate(from, to, document.as_bytes()) {
        Ok(translation) => panic!("accepted {document}: {translation:?}"),
        Err(error) => error.to_string(),
    }
}

/// An Anthropic request whose one tool call has `input`, written as given.
fn call(input: &str) -> String {
    format!(
        r#"{{"model":"m","max_tokens":1,"messages":[{{"role":"assistant","content":[{{"type":"tool_use","id":"t","name":"f","input":{input}}}]}}]}}"#
    )
}

/// An OpenAI request whose one tool call has `arguments`, written as given.
fn called(arguments: &str) -> String {
    json!({"model": "m", "max_tokens": 1, "messages": [{"role": "assistant",
        "tool_calls": [{"id": "t", "function": {"name": "f", "arguments": arguments}}]}]})
    .to_string()
}

#[test]
fn numbers_go_through_as_written() {
    // None of these survives a read into a 64-bit integer or float.
    let input = r#"{"big":123456789012345678901234567890,"fine":0.12345678901234567890123,"low":-9223372036854775809,"same":1.10}"#;
    let kept = [
        r#""big":123456789012345678901234567890"#,
        r#""fine":0.12345678901234567890123"#,
        r#""low":-9223372036854775809"#,
        r#""same":1.10"#,
    ];
    let (request, notices) = {
        let translation =
            translate(Source::Anthropic, Target::Anthropic, call(input).as_bytes()).unwrap();
        match translation.payload {
            Payload::Request(request) => (request, translation.notices),
            Payload::Tools(_) => panic!("expected a request"),
        }
    };
    assert_eq!(notices, []);
    let wire = anthropic_wire(&request).to_string();
    let openai = translate(
        Source::OpenAiCompat,
        Target::OpenAiCompat,
        called(input).as_bytes(),
    )
    .unwrap();
    let arguments = openai.payload.to_json().unwrap();
    for number in kept {
        assert!(wire.contains(number), "{number} in {wire}");
        assert!(arguments.contains(number), "{number} in {arguments}");
    }

    let temperature =
        r#"{"model":"m","temperature":0.123456789,"messages":[{"role":"user","content":"hi"}]}"#;
    let out = translate(
        Source::OpenAiCompat,
        Target::OpenAiCompat,
        temperature.as_bytes(),
    )
    .unwrap();
    assert!(
        out.payload
            .to_json()
            .unwrap()
            .contains(r#""temperature":0.123456789"#)
    );
}

#[test]
fn a_key_the_json_reader_keeps_for_itself_is_refused() {
    // Read as it stands, this object would turn into a number.
    let input = r#"{"n":{"$serde_json::private::Number":"1"}}"#;
    assert_eq!(
        refused(Source::Anthropic, Target::Anthropic, &call(input)),
        "unsupported: $.messages[0].content[0].input.n (a key the JSON reader keeps for itself)"
    );
}

#[test]
fn a_repeated_key_is_refused_at_every_depth() {
    use Source::{Anthropic, OpenAiCompat};
    let twice = r#"{"model":"m","messages":[{"role":"user","content":"a"}],"messages":[{"role":"user","content":"b"}]}"#;
    let escaped = "{\"a\":1,\"\\u0061\":2}";
    for (from, document, place) in [
        (Anthropic, twice.to_string(), "$.messages"),
        (
            Anthropic,
            call(r#"{"q":[{"a":null,"a":2}]}"#),
            "$.messages[0].content[0].input.q[0].a",
        ),
        (Anthropic, call(escaped), "$.messages[0].content[0].input.a"),
        (
            OpenAiCompat,
            called(r#"{"a":1,"a":2}"#),
            "$.messages[0].tool_calls[0].function.arguments.a",
        ),
    ] {
        assert_eq!(
            refused(from, Target::Anthropic, &document),
            format!("invalid: {place}: expected each key once")
        );
    }
}

#[test]
fn a_text_after_a_tool_call_is_refused_where_it_would_move() {
    let document = json!({"model": "m", "max_tokens": 1, "messages": [{"role": "assistant",
    "content": [
        {"type": "tool_use", "id": "t", "name": "f", "input": {}},
        {"type": "text", "text": "after"}
    ]}]});
    let error = run(Source::Anthropic, Target::OpenAiCompat, &document).unwrap_err();
    assert_eq!(
        error.to_string(),
        "unsupported: $.messages[0].content[1] (text after a tool call)"
    );

    let (kept, notices) = request(Source::Anthropic, Target::Anthropic, &document);
    assert_eq!(notices, []);
    let wire = anthropic_wire(&kept);
    assert_eq!(wire["messages"][0]["content"][0]["type"], "tool_use");
    assert_eq!(wire["messages"][0]["content"][1]["text"], "after");
}

#[test]
fn a_cache_mark_is_no_content_so_marked_blocks_are_joined() {
    let marked = |first: Value, second: Value| {
        json!({"model": "m", "max_tokens": 1,
            "system": [
                {"type": "text", "text": "a", "cache_control": first},
                {"type": "text", "text": "b", "cache_control": second}
            ],
            "messages": [{"role": "user", "content": "hi"}]})
    };
    let hint = json!({"type": "ephemeral"});
    let long = json!({"type": "ephemeral", "ttl": "1h"});
    let mark = |index: usize| Notice::CacheMark(format!("$.system[{index}].cache_control"));
    let joined = || Notice::Joined("$.system".to_string());
    // The one string takes the mark of the last block: it ends where that does.
    for (document, kept, left) in [
        (
            marked(Value::Null, hint.clone()),
            Some(&hint),
            vec![joined()],
        ),
        (
            marked(hint.clone(), Value::Null),
            None,
            vec![mark(0), joined()],
        ),
        (
            marked(hint.clone(), long.clone()),
            Some(&long),
            vec![mark(0), joined()],
        ),
    ] {
        let (request, notices) = request(Source::Anthropic, Target::Anthropic, &document);
        assert_eq!(request.system.as_deref(), Some("a\n\nb"));
        assert_eq!(notices, left);
        let wire = anthropic_wire(&request);
        match kept {
            Some(kept) => assert_eq!(&wire["system"][0]["cache_control"], kept),
            None => assert_eq!(wire["system"], "a\n\nb"),
        }
    }
    assert_eq!(
        mark(1).to_string(),
        "dropped: $.system[1].cache_control (a cache mark is not carried: the request may cost more)"
    );
}

#[test]
fn what_clients_echo_back_for_nothing_is_accepted() {
    let document = |annotations: Value| {
        json!({"model": "m", "max_tokens": 1, "messages": [{"role": "assistant",
            "annotations": annotations,
            "tool_calls": [{"id": "t", "function": {"name": "f", "arguments": ""}}]}]})
    };
    let (echoed, notices) = request(
        Source::OpenAiCompat,
        Target::Anthropic,
        &document(json!([])),
    );
    assert_eq!(notices, []);
    assert_eq!(
        anthropic_wire(&echoed)["messages"][0]["content"][0]["input"],
        json!({})
    );

    let error = run(
        Source::OpenAiCompat,
        Target::Anthropic,
        &document(json!([{"type": "url_citation"}])),
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "unsupported: $.messages[0].annotations");
}

#[test]
fn translated_request_json_has_sorted_keys() {
    let document = json!({
        "model": "m",
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}],
        "tools": [{"name": "t", "description": "d", "input_schema": {"type": "object"}}]
    });
    let translation = run(Source::Anthropic, Target::Anthropic, &document).expect("translate");
    let json = translation.payload.to_json().expect("to_json");
    let messages_pos = json.find("\"messages\"").unwrap();
    let model_pos = json.find("\"model\"").unwrap();
    assert!(messages_pos < model_pos, "{json}");
    let content_pos = json.find("\"content\"").unwrap();
    let role_pos = json.find("\"role\"").unwrap();
    assert!(content_pos < role_pos, "{json}");
    let text_pos = json.find("\"text\"").unwrap();
    let type_pos = json.find("\"type\"").unwrap();
    assert!(text_pos < type_pos, "{json}");
    let desc_pos = json.find("\"description\"").unwrap();
    let schema_pos = json.find("\"input_schema\"").unwrap();
    let name_pos = json.find("\"name\"").unwrap();
    assert!(desc_pos < schema_pos && schema_pos < name_pos, "{json}");
}

#[test]
fn tool_list_with_null_sibling_fields_is_translated() {
    let anthropic =
        json!({"tools": [{"name": "t", "input_schema": {"type": "object"}}], "model": null});
    let (out, _) = tools(Source::Anthropic, &anthropic);
    assert_eq!(out["tools"][0]["name"], "t");

    let openai = json!({"tools": [{"type": "function", "function": {"name": "t"}}], "model": null});
    let (out, _) = tools(Source::OpenAiCompat, &openai);
    assert_eq!(out["tools"][0]["name"], "t");
}

#[test]
fn null_sibling_fields_in_default_objects_count_as_absent() {
    let thinking_doc = json!({
        "model": "m",
        "max_tokens": 1,
        "thinking": {"type": "disabled", "display": null},
        "messages": [{"role": "user", "content": "hi"}]
    });
    let (req, notices) = request(Source::Anthropic, Target::OpenAiCompat, &thinking_doc);
    assert!(req.thinking.is_none());
    assert_eq!(notices, [Notice::ThinkingNotOff("$.thinking".to_string())]);

    let doc_citations = json!({
        "model": "m",
        "max_tokens": 1,
        "messages": [{"role": "user", "content": [{
            "type": "document",
            "citations": {"enabled": false, "extra": null},
            "source": {"type": "base64", "media_type": "application/pdf", "data": "aGk="}
        }]}]
    });
    run(Source::Anthropic, Target::Anthropic, &doc_citations).expect("document citations");

    let caller_doc = json!({
        "model": "m",
        "max_tokens": 1,
        "messages": [{"role": "assistant", "content": [{
            "type": "tool_use",
            "id": "t",
            "name": "f",
            "input": {},
            "caller": {"type": "direct", "tool_id": null}
        }]}]
    });
    run(Source::Anthropic, Target::Anthropic, &caller_doc).expect("caller");

    let logit_bias_doc = json!({
        "model": "m",
        "logit_bias": {"1": null},
        "messages": [{"role": "user", "content": "hi"}]
    });
    run(Source::OpenAiCompat, Target::OpenAiCompat, &logit_bias_doc).expect("logit_bias");
}
