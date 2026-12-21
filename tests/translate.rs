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
    caig::openai_compat::request_body(request, false)
}

fn anthropic_wire(request: &Request) -> Value {
    caig::anthropic::request_body(request, false)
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
fn texts_that_caig_would_run_together_are_kept_apart() {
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
    let (openai, notices) = request(Source::Anthropic, Target::OpenAiCompat, &document);
    let wire = openai_wire(&openai);
    assert_eq!(wire["messages"][0]["content"], "a\n\nb");
    assert_eq!(wire["messages"][1]["content"], "c\n\nd");
    assert_eq!(wire["messages"][2]["content"], "e\n\nf");
    assert_eq!(
        notices,
        [
            Notice::Joined("$.messages[0].content".to_string()),
            Notice::Joined("$.messages[1].content".to_string()),
            Notice::Joined("$.messages[2].content[0].content".to_string()),
        ]
    );

    let (anthropic, notices) = request(Source::Anthropic, Target::Anthropic, &document);
    assert_eq!(notices, [Notice::DefaultLimit]);
    assert_eq!(anthropic.messages[0].content.len(), 2);
}

#[test]
fn hints_are_dropped_and_said_so() {
    let hint = json!({"type": "ephemeral"});
    let (request, notices) = request(
        Source::Anthropic,
        Target::Anthropic,
        &json!({
            "model": "m",
            "metadata": {"user_id": "u"},
            "system": [{"type": "text", "text": "s", "cache_control": hint}],
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hi", "cache_control": hint}]}]
        }),
    );
    assert_eq!(
        notices,
        [
            Notice::CacheMark("$.system[0].cache_control".to_string()),
            Notice::Dropped("$.metadata".to_string()),
            Notice::CacheMark("$.messages[0].content[0].cache_control".to_string()),
            Notice::DefaultLimit,
        ]
    );
    assert!(request.metadata.is_empty());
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
        (json!({"top_p": 0.5}), "unsupported: $.top_p"),
        (json!({"top_k": 5}), "unsupported: $.top_k"),
        (
            json!({"stop_sequences": ["x"]}),
            "unsupported: $.stop_sequences",
        ),
        (
            json!({"tool_choice": {"type": "any"}}),
            "unsupported: $.tool_choice.type",
        ),
        (
            json!({"tool_choice": {"type": "auto", "disable_parallel_tool_use": true}}),
            "unsupported: $.tool_choice.disable_parallel_tool_use",
        ),
        (
            json!({"thinking": {"type": "enabled", "budget_tokens": 9}}),
            "unsupported: $.thinking",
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
            json!({"type": "document", "source": {}}),
            "unsupported: $.messages[0].content[0].type (document)",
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
            json!({"type": "image", "source": {"type": "url", "url": "https://example.org/a.png"}}),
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
            json!({"tool_choice": "required"}),
            "unsupported: $.tool_choice",
        ),
        (
            json!({"parallel_tool_calls": false}),
            "unsupported: $.parallel_tool_calls",
        ),
        (
            json!({"max_tokens": 1, "max_completion_tokens": 2}),
            "invalid: $.max_completion_tokens",
        ),
        (
            json!({"tools": [{"type": "function", "function": {"name": "f", "strict": true}}]}),
            "unsupported: $.tools[0].function.strict",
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
            json!({"messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": "https://example.org/a.png"}}]}]}),
            "unsupported: $.messages[0].content[0].image_url.url",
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
        json!({"model": "m", "messages": [{"role": "user", "content": "hi"}], "stream": false})
    );
    assert_eq!(
        notices,
        [
            Notice::Dropped("$.safety_identifier".to_string()),
            Notice::Dropped("$.prompt_cache_key".to_string()),
        ]
    );
}

#[test]
fn a_higher_temperature_is_kept_for_an_openai_provider() {
    let document =
        json!({"model": "m", "temperature": 1.5, "messages": [{"role": "user", "content": "hi"}]});
    let (request, _) = request(Source::OpenAiCompat, Target::OpenAiCompat, &document);
    assert_eq!(request.temperature, Some(1.5));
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
fn a_number_that_would_come_out_changed_is_refused_where_it_stands() {
    use Source::{Anthropic, Mcp, OpenAiCompat};
    let in_input = "$.messages[0].content[0].input";
    let in_arguments = "$.messages[0].tool_calls[0].function.arguments";
    let schema = r#"{"tools":[{"name":"f","inputSchema":{"maximum":115792089237316195423570985008687907853269984665640564039457584007913129639935}}]}"#;
    for (from, document, place) in [
        (
            Anthropic,
            call(r#"{"id":123456789012345678901234567890}"#),
            format!("{in_input}.id"),
        ),
        (
            Anthropic,
            call(r#"{"of":[1,100000000000000000000.5]}"#),
            format!("{in_input}.of[1]"),
        ),
        (
            OpenAiCompat,
            called(r#"{"n":-9223372036854775809}"#),
            format!("{in_arguments}.n"),
        ),
        (
            OpenAiCompat,
            called(r#"{"d":0.12345678901234567890123}"#),
            format!("{in_arguments}.d"),
        ),
        (
            Mcp,
            schema.to_string(),
            "$.tools[0].inputSchema.maximum".to_string(),
        ),
        // `caig` holds a temperature in single precision.
        (
            OpenAiCompat,
            r#"{"model":"m","temperature":0.123456789,"messages":[{"role":"user","content":"hi"}]}"#
                .to_string(),
            "$.temperature".to_string(),
        ),
    ] {
        assert_eq!(
            refused(from, Target::OpenAiCompat, &document),
            format!("unsupported: {place} (a number that would come out changed)")
        );
    }
}

#[test]
fn a_number_that_survives_is_carried() {
    let input = r#"{"a":18446744073709551615,"b":-9223372036854775808,"c":1.10,"d":-0,"e":1E2,"f":0.1,"g":2.5e-3,"h":0.0e9,"i":0.30000000000000004}"#;
    let translation =
        translate(Source::Anthropic, Target::Anthropic, call(input).as_bytes()).unwrap();
    let out = translation.payload.to_json().unwrap();
    for kept in [
        r#""a":18446744073709551615"#,
        r#""b":-9223372036854775808"#,
        r#""c":1.1,"#,
        r#""e":100.0"#,
        r#""g":0.0025"#,
        r#""i":0.30000000000000004"#,
    ] {
        assert!(out.contains(kept), "{kept} in {out}");
    }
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
fn a_cache_mark_is_no_content_so_marked_blocks_are_joined_and_named() {
    let marked = |first: Value, second: Value| {
        json!({"model": "m", "max_tokens": 1,
            "system": [
                {"type": "text", "text": "a", "cache_control": first},
                {"type": "text", "text": "b", "cache_control": second}
            ],
            "messages": [{"role": "user", "content": "hi"}]})
    };
    let hint = json!({"type": "ephemeral"});
    let mark = |index: usize| Notice::CacheMark(format!("$.system[{index}].cache_control"));
    let joined = || Notice::Joined("$.system".to_string());
    for (document, expected) in [
        (marked(Value::Null, hint.clone()), vec![mark(1), joined()]),
        (marked(hint.clone(), Value::Null), vec![mark(0), joined()]),
        (
            marked(hint.clone(), json!({"type": "ephemeral", "ttl": "1h"})),
            vec![mark(0), mark(1), joined()],
        ),
    ] {
        for to in [Target::OpenAiCompat, Target::Anthropic] {
            let (request, notices) = request(Source::Anthropic, to, &document);
            assert_eq!(request.system.as_deref(), Some("a\n\nb"));
            assert_eq!(notices, expected);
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
