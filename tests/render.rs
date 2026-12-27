// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `caix render`, on the test cards and registry under `fixtures/`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use caix::border::{BorderRender, BriefVia};
use caix::render::{Order, RenderError, render};
use serde_json::{Value, json};

/// `sha256sum` of `fixtures/brief.md`.
const BRIEF_SHA256: &str = "be17b3cc2bfba57c7021fcc7af8955899aad3c876216b92a781515ef6666666c";

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn scratch(name: &str, content: &[u8]) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    path
}

fn caix(arguments: &[(&str, &str)], flags: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_caix"));
    command.arg("render").env_clear();
    for (name, value) in arguments {
        command.args([name, value]);
    }
    command.args(flags).output().expect("caix runs")
}

/// The arguments of a rendering that works, with `changes` in place of some.
fn arguments<'a>(changes: &[(&'a str, &'a str)]) -> Vec<(&'a str, String)> {
    let mut arguments = vec![
        ("--harness", "claude".to_owned()),
        ("--kind", "act".to_owned()),
        ("--tier", "standard".to_owned()),
        ("--brief", fixture("brief.md")),
        ("--cards-dir", fixture("cards")),
        ("--profiles-dir", fixture("profiles")),
        ("--tools", fixture("tools.toml")),
    ];
    for (name, value) in changes {
        match arguments.iter_mut().find(|(known, _)| known == name) {
            Some(argument) => argument.1 = (*value).to_owned(),
            None => arguments.push((name, (*value).to_owned())),
        }
    }
    arguments
}

fn run(arguments: &[(&str, String)], flags: &[&str]) -> Output {
    let arguments: Vec<_> = arguments
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    caix(&arguments, flags)
}

fn rendering(output: &Output) -> BorderRender {
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    BorderRender::from_json(std::str::from_utf8(&output.stdout).unwrap()).unwrap()
}

#[test]
fn a_brief_is_rendered_unchanged_with_the_tool_servers_of_the_registry() {
    let source = std::fs::read_to_string(fixture("brief.md")).unwrap();

    let output = run(&arguments(&[]), &["--json"]);
    let render = rendering(&output);

    assert_eq!(render.harness, "claude");
    assert_eq!(render.kind, "act");
    assert_eq!(render.tier, "standard");
    assert_eq!(render.brief_via, BriefVia::Stdin);
    assert_eq!(render.brief_sha256, BRIEF_SHA256);
    assert_eq!(render.rendered_brief, source);
    assert_eq!(
        Value::Object(render.mcp_servers.unwrap()),
        json!({"librarian": {"command": "librarian", "args": ["mcp"]}})
    );
    assert_eq!(
        serde_json::to_value(render.requires_env).unwrap(),
        json!({"librarian": ["LIBRARIAN_PROFILE"]})
    );
    let warnings = [
        "left out shell: not an MCP server",
        "cait: skipped remote (transport http is not stdio)",
    ];
    assert_eq!(render.protocol_warnings.unwrap(), warnings);
    assert_eq!(
        String::from_utf8(output.stderr).unwrap(),
        format!("caix: {}\ncaix: {}\n", warnings[0], warnings[1])
    );
    assert_eq!(
        std::fs::read_to_string(fixture("brief.md")).unwrap(),
        source
    );
}

#[test]
fn the_card_says_how_the_brief_arrives_and_no_registry_means_no_servers() {
    let output = caix(
        &[
            ("--harness", "agy"),
            ("--kind", "act"),
            ("--tier", "fast"),
            ("--brief", &fixture("brief.md")),
            ("--cards-dir", &fixture("cards")),
            ("--profiles-dir", &fixture("profiles")),
        ],
        &["--json"],
    );
    let render = rendering(&output);

    assert_eq!(render.brief_via, BriefVia::FileArg);
    assert_eq!(render.mcp_servers, None);
    assert_eq!(render.requires_env, None);
    assert_eq!(render.protocol_warnings, None);
    assert_eq!(output.stderr, b"");
}

#[test]
fn without_json_the_brief_alone_is_printed_byte_for_byte() {
    let output = run(&arguments(&[("--harness", "codex")]), &[]);

    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, std::fs::read(fixture("brief.md")).unwrap());
    let told = String::from_utf8(output.stderr).unwrap();
    assert!(
        told.starts_with(
            "caix: harness codex: declared review-only\ncaix: harness codex: declared rare\n"
        ),
        "{told}"
    );
}

/// A directory of the test cards, with `change` made to the text of one.
fn cards_with(directory: &str, changed: &str, change: impl Fn(String) -> String) -> String {
    let mut written = PathBuf::new();
    for name in ["agy", "claude", "codex"] {
        let mut text = std::fs::read_to_string(fixture(&format!("cards/{name}.toml"))).unwrap();
        if name == changed {
            text = change(text);
        }
        let file = format!("{directory}/{name}.toml");
        let left = Path::new(env!("CARGO_TARGET_TMPDIR")).join(&file);
        if left.is_symlink() {
            std::fs::remove_file(left).unwrap();
        }
        written = scratch(&file, text.as_bytes());
    }
    written.parent().unwrap().to_str().unwrap().to_owned()
}

#[test]
fn a_field_added_to_the_card_is_passed_over_and_named() {
    let cards = cards_with("added", "claude", |text| {
        let launch = "brief_via = \"stdin\"\n";
        assert!(text.contains(launch));
        let text = text.replace(launch, &format!("{launch}new_in_a_launch = true\n"));
        format!("schema = \"1.7\"\nnew_at_the_top = 1\n{text}")
    });
    let output = run(&arguments(&[("--cards-dir", &cards)]), &["--json"]);
    let told = String::from_utf8(output.stderr.clone()).unwrap();
    let render = rendering(&output);

    assert_eq!(render.brief_via, BriefVia::Stdin);
    let warnings = render.protocol_warnings.unwrap();
    for field in ["new_at_the_top", "launches.0.new_in_a_launch"] {
        let notice = format!("harness claude: card field {field} is unknown here and passed over");
        assert_eq!(
            warnings.iter().filter(|line| **line == notice).count(),
            1,
            "{warnings:?}"
        );
        assert!(told.contains(&format!("caix: {notice}\n")), "{told}");
    }
}

#[test]
fn no_other_card_can_stop_a_rendering() {
    let cards = cards_with("other", "codex", |_| "not a card [".to_owned());
    let output = run(&arguments(&[("--cards-dir", &cards)]), &["--json"]);

    rendering(&output);
    let output = run(
        &arguments(&[("--cards-dir", &cards), ("--harness", "codex")]),
        &["--json"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

#[test]
fn a_card_of_another_major_schema_is_refused_by_its_schema() {
    let cards = cards_with("major", "claude", |text| {
        format!("schema = \"2.0\"\n{text}")
    });
    let output = run(&arguments(&[("--cards-dir", &cards)]), &["--json"]);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(output.stdout, b"");
    let told = String::from_utf8(output.stderr).unwrap();
    assert!(
        told.ends_with("claude.toml: card schema \"2.0\" is not one this version reads (1.x)\n"),
        "{told}"
    );
}

#[test]
fn a_refused_card_says_why_in_words_of_its_own() {
    let reason = "claude.toml: broken TOML, a missing field, an unknown value, \
                  or a schema that is not \"major.minor\"\n";
    let stdin = "brief_via = \"stdin\"";
    for (directory, from, to) in [
        ("why-schema", "harness =", "schema = \"quince\"\nharness ="),
        ("why-value", stdin, "brief_via = \"quince\""),
        ("why-toml", stdin, "brief_via = quince"),
    ] {
        let cards = cards_with(directory, "claude", |text| {
            assert!(text.contains(from), "{from}");
            text.replace(from, to)
        });
        let output = run(&arguments(&[("--cards-dir", &cards)]), &["--json"]);

        assert_eq!(output.status.code(), Some(1), "{directory} {output:?}");
        let told = String::from_utf8(output.stderr).unwrap();
        assert!(told.ends_with(reason), "{directory} {told}");
        assert!(!told.contains("quince"), "{directory} {told}");
    }
}

#[test]
fn a_profile_that_cannot_be_parsed_says_why_without_quoting_it() {
    let [order, ..] = ["order.toml", "kinds/act.toml", "kinds/planning.toml"].map(|name| {
        let mut text = std::fs::read_to_string(fixture(&format!("profiles/{name}"))).unwrap();
        if name == "kinds/act.toml" {
            text = format!("quince = \"medlar\"\n{text}");
        }
        scratch(&format!("why-profile/{name}"), text.as_bytes())
    });
    let profiles = order.parent().unwrap().to_str().unwrap();
    let output = run(&arguments(&[("--profiles-dir", profiles)]), &["--json"]);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let told = String::from_utf8(output.stderr).unwrap();
    assert!(
        told.ends_with(
            "act.toml: broken TOML, a missing field, or a field or value that is not known here\n"
        ),
        "{told}"
    );
    assert!(
        !told.contains("quince") && !told.contains("medlar"),
        "{told}"
    );
}

#[test]
fn a_field_name_is_told_without_its_control_characters() {
    let cards = cards_with("escaped", "claude", |text| {
        format!("\"odd\\n\\u001b[31m\" = 1\n{text}")
    });
    let output = run(&arguments(&[("--cards-dir", &cards)]), &["--json"]);
    let told = String::from_utf8(output.stderr.clone()).unwrap();
    rendering(&output);

    assert!(!told.contains('\u{1b}'), "{told:?}");
    assert!(
        told.contains("card field odd\\n\\u{1b}[31m is unknown here"),
        "{told:?}"
    );
}

#[test]
fn a_card_link_that_leads_nowhere_is_not_no_card() {
    let cards = cards_with("dangling", "", |text| text);
    let claude = Path::new(&cards).join("claude.toml");
    std::fs::remove_file(&claude).unwrap();
    std::os::unix::fs::symlink("nowhere", &claude).unwrap();
    let output = run(&arguments(&[("--cards-dir", &cards)]), &["--json"]);

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let told = String::from_utf8(output.stderr).unwrap();
    assert!(
        told.starts_with("caix: invalid cards: cannot read "),
        "{told}"
    );
}

#[test]
fn a_card_that_does_not_say_how_a_brief_reaches_it_is_refused() {
    let cards = caih::load_cards(Path::new(&fixture("cards"))).unwrap();
    let claude = cards.iter().find(|card| card.harness == "claude").unwrap();
    let profiles = caip::load_profiles(Path::new(&fixture("profiles"))).unwrap();
    let order = Order {
        harness: "claude",
        kind: "act",
        tier: "standard",
        brief: "b",
    };
    let refusal = |change: &dyn Fn(&mut caih::HarnessCard)| {
        let mut card = claude.clone();
        change(&mut card);
        render(order, &[card], &profiles, None).unwrap_err()
    };

    assert_eq!(
        refusal(&|card| card.launches.clear()),
        RenderError::NoLaunch("claude".into())
    );
    assert_eq!(
        refusal(&|card| {
            let mut other = card.launches[0].clone();
            other.brief_via = caih::BriefViaCard::FileArg;
            card.launches.push(other);
        }),
        RenderError::MixedLaunches("claude".into())
    );
}

#[test]
fn a_tier_is_one_of_the_ladder_of_its_kind() {
    let refusal = |changes: &[(&str, &str)]| {
        let output = run(&arguments(changes), &["--json"]);
        assert_eq!(output.status.code(), Some(1), "{changes:?} {output:?}");
        assert_eq!(output.stdout, b"", "{changes:?}");
        String::from_utf8(output.stderr).unwrap()
    };

    // `frontier` is a tier of another kind's ladder.
    assert_eq!(
        refusal(&[("--tier", "frontier")]),
        "caix: the ladder of kind \"act\" has no tier \"frontier\" (it has fast, standard)\n"
    );
    assert_eq!(
        refusal(&[("--kind", "nothing")]),
        "caix: no ladder is declared for kind \"nothing\"\n"
    );
    let other = run(
        &arguments(&[("--kind", "planning"), ("--tier", "frontier")]),
        &["--json"],
    );
    let other = rendering(&other);
    assert_eq!(
        (other.kind.as_str(), other.tier.as_str()),
        ("planning", "frontier")
    );

    // Without a kind there is nothing to check a tier against.
    for name in ["--kind", "--profiles-dir"] {
        let mut without = arguments(&[]);
        without.retain(|(known, _)| *known != name);
        let output = run(&without, &["--json"]);
        assert_eq!(output.status.code(), Some(2), "{name} {output:?}");
        assert_eq!(output.stdout, b"", "{name}");
    }
}

#[test]
fn what_is_invalid_exits_one_without_quoting_it() {
    // Assembled here so that no key-shaped literal stands in the source.
    let secret = ["sk", "live", "0123456789abcdef"].join("-");
    let registry = scratch(
        "secret.toml",
        format!(
            "[[tools]]\nid = \"a\"\nkind = \"mcp\"\ntransport = \"stdio\"\ncommand = \"a\"\nargs = [\"{secret}\"]\n"
        )
        .as_bytes(),
    );
    let card = scratch(
        "badcards/claude.toml",
        format!("harness = {secret}\n").as_bytes(),
    );
    let bad_cards = card.parent().unwrap().to_str().unwrap().to_owned();
    let order = scratch(
        "badprofiles/order.toml",
        format!("account_order = {secret}\n").as_bytes(),
    );
    let bad_profiles = order.parent().unwrap().to_str().unwrap().to_owned();
    let empty = scratch("empty.md", b"");
    let binary = scratch("binary.md", &[0xff, 0xfe]);

    for (change, told) in [
        (("--harness", "nobody"), "no card declares harness"),
        (("--tier", ""), "has no tier"),
        (("--brief", empty.to_str().unwrap()), "rendered_brief"),
        (("--brief", binary.to_str().unwrap()), "expected UTF-8"),
        (
            ("--tools", registry.to_str().unwrap()),
            "invalid tool registry: secret-shaped",
        ),
        (("--cards-dir", bad_cards.as_str()), "invalid cards: parse"),
        (
            ("--profiles-dir", bad_profiles.as_str()),
            "invalid profiles: parse",
        ),
    ] {
        let output = run(&arguments(&[change]), &["--json"]);

        assert_eq!(output.status.code(), Some(1), "{change:?} {output:?}");
        assert_eq!(output.stdout, b"", "{change:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(told), "{change:?} {error}");
        assert!(!error.contains(&secret), "{change:?} {error}");
    }
}

#[test]
fn what_cannot_be_read_and_wrong_usage_exit_two() {
    for name in ["--brief", "--cards-dir", "--profiles-dir", "--tools"] {
        let output = run(&arguments(&[(name, "/nonexistent/x")]), &[]);

        assert_eq!(output.status.code(), Some(2), "{name} {output:?}");
        assert_eq!(output.stdout, b"", "{name}");
    }
    let mut without_cards = arguments(&[]);
    without_cards.retain(|(name, _)| *name != "--cards-dir");

    assert_eq!(run(&without_cards, &[]).status.code(), Some(2));
}

#[test]
fn non_utf8_tool_registry_exits_one() {
    let binary = scratch("binary-tools.toml", &[0xff, 0xfe]);
    let output = run(
        &arguments(&[("--tools", binary.to_str().unwrap())]),
        &["--json"],
    );
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.contains("invalid tool registry"), "{stderr}");
}
