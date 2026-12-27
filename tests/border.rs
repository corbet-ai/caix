// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The border render types against their schema and examples.

use caix::border::{BorderError, BorderRender, BriefVia};
use serde_json::{Value, json};

const SCHEMA: &str = include_str!("../schemas/border-translate.schema.json");
const VALID: &str = include_str!("fixtures/border-translate.valid.json");
const INVALID: &str = include_str!("fixtures/border-translate.invalid.json");

fn valid() -> BorderRender {
    BorderRender::from_json(VALID).expect("the valid example")
}

#[test]
fn the_valid_example_round_trips() {
    let render = valid();
    assert_eq!(render.brief_via, BriefVia::FileArg);
    assert_eq!(
        serde_json::to_value(&render).unwrap(),
        serde_json::from_str::<Value>(VALID).unwrap()
    );
}

#[test]
fn the_invalid_example_is_refused() {
    assert!(BorderRender::from_json(INVALID).is_err());
}

#[test]
fn each_rule_names_its_field() {
    for (field, value) in [
        ("harness", String::new()),
        ("kind", String::new()),
        ("tier", String::new()),
        ("brief_sha256", "A".repeat(64)),
        ("brief_sha256", "a".repeat(63)),
        ("rendered_brief", String::new()),
    ] {
        let mut document: Value = serde_json::from_str(VALID).unwrap();
        document[field] = json!(value);
        assert_eq!(
            BorderRender::from_json(&document.to_string()),
            Err(BorderError(field))
        );
    }
    let mut document: Value = serde_json::from_str(VALID).unwrap();
    document["extra"] = json!(1);
    assert_eq!(
        BorderRender::from_json(&document.to_string()),
        Err(BorderError("document"))
    );
}

#[test]
fn the_types_match_the_schema() {
    let schema: Value = serde_json::from_str(SCHEMA).unwrap();
    let properties = schema["properties"].as_object().unwrap();

    let full = serde_json::to_value(valid()).unwrap();
    let mut written: Vec<&String> = full.as_object().unwrap().keys().collect();
    let mut declared: Vec<&String> = properties.keys().collect();
    written.sort();
    declared.sort();
    assert_eq!(written, declared);

    let mut bare = valid();
    bare.mcp_servers = None;
    bare.requires_env = None;
    bare.protocol_warnings = None;
    let bare = serde_json::to_value(bare).unwrap();
    let mut required: Vec<&str> = schema["required"]
        .as_array()
        .unwrap()
        .iter()
        .map(|name| name.as_str().unwrap())
        .collect();
    required.sort_unstable();
    let mut least: Vec<&str> = bare
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    least.sort_unstable();
    assert_eq!(least, required);

    let ways: Vec<Value> = [BriefVia::Stdin, BriefVia::FileArg]
        .iter()
        .map(|way| serde_json::to_value(way).unwrap())
        .collect();
    assert_eq!(properties["brief_via"]["enum"], json!(ways));
}

#[test]
fn debug_does_not_print_the_brief() {
    let shown = format!("{:?}", valid());
    assert!(!shown.contains("Carry out"), "{shown}");
}

#[test]
fn invalid_requires_env_names_are_refused() {
    for bad in ["", "bad-var", "123", "lower", "_LEAD", "A B"] {
        let mut document: Value = serde_json::from_str(VALID).unwrap();
        document["requires_env"] = json!({"srv": [bad]});
        assert_eq!(
            BorderRender::from_json(&document.to_string()),
            Err(BorderError("requires_env")),
            "name: {bad:?}"
        );
    }
    let mut document: Value = serde_json::from_str(VALID).unwrap();
    document["requires_env"] = json!({"srv": ["VALID_1", "A"]});
    BorderRender::from_json(&document.to_string()).expect("valid env names");
}
