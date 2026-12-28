// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The `caix` command, run as a program.

use std::io::Write;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

fn caix(arguments: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_caix"))
        .args(arguments)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("caix starts");
    // A command that refuses its arguments may close the pipe first.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

const HI: &str =
    r#"{"model":"m","messages":[{"role":"user","content":[{"type":"text","text":"hi"}]}]}"#;
const TO_OPENAI: [&str; 5] = ["translate", "--from", "anthropic", "--to", "openai-compat"];

#[test]
fn a_request_in_a_file_becomes_a_caig_request() {
    let input = json!({
        "model": "m",
        "stop_sequences": ["END"],
        "messages": [{"role": "user", "content": [{"type": "text", "text": "hi"}]}]
    });
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("hi.json");
    std::fs::write(&path, input.to_string()).unwrap();
    let mut arguments = TO_OPENAI.to_vec();
    arguments.extend(["--input", path.to_str().unwrap()]);

    let output = caix(&arguments, "");

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let request: caig::Request = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(request.model, "m");
    assert_eq!(request.stop_sequences, vec!["END"]);
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        input
    );
    assert_eq!(output.stderr, b"");
}

#[test]
fn an_mcp_tool_list_becomes_caig_tools() {
    let schema = json!({"type": "object", "properties": {"q": {"type": "string"}}});
    let input = json!({
        "tools": [{
            "name": "look",
            "description": "Look up.",
            "inputSchema": schema
        }]
    });

    let output = caix(
        &["translate", "--from", "mcp", "--to", "openai-compat"],
        &input.to_string(),
    );

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stderr, b"");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({
            "tools": [{
                "name": "look",
                "description": "Look up.",
                "input_schema": schema
            }]
        })
    );
}

#[test]
fn standard_input_is_read_and_notices_go_to_standard_error() {
    let input = json!({"model": "m", "temperature": 0.7, "prompt_cache_key": "k",
        "messages": [{"role": "user", "content": "hi"}]});

    let output = caix(
        &["translate", "--from", "openai-compat", "--to", "anthropic"],
        &input.to_string(),
    );

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        "caix: dropped: $.prompt_cache_key\ncaix: no token limit: caig sends 4096 to anthropic\n"
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains(r#""temperature":0.7"#), "{text}");
}

#[test]
fn a_refused_document_exits_one_and_prints_nothing() {
    // Assembled here so that no key-shaped literal stands in the source.
    let secret = ["sk", "ant", "0123456789abcdef"].join("-");
    let mut input: Value = serde_json::from_str(HI).unwrap();
    input["api_key"] = json!(secret);

    let output = caix(&TO_OPENAI, &input.to_string());

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(output.stdout, b"");
    assert_eq!(output.stderr, b"caix: unsupported: $.api_key\n");
}

#[test]
fn usage_and_unreadable_input_exit_two() {
    for arguments in [
        &[] as &[&str],
        &["translate", "--from", "anthropic"],
        &["translate", "--from", "soap", "--to", "anthropic"],
        &["translate", "--from", "anthropic", "--to", "mcp"],
        &[
            "translate",
            "--from",
            "anthropic",
            "--to",
            "anthropic",
            "--input",
            "no-such-file",
        ],
    ] {
        let output = caix(arguments, HI);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {output:?}");
        assert_eq!(output.stdout, b"", "{arguments:?}");
    }
}

#[test]
fn the_version_is_the_package_version() {
    let output = caix(&["--version"], "");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("caix {}\n", env!("CARGO_PKG_VERSION"))
    );
}
