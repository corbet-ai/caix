// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The `caix` command. Exit codes: `0` done, `1` the document is unsupported
//! or invalid, `2` usage, or the input or output could not be used.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};

use caih::HarnessCard;
use cait::registry::Registry;
use caix::render::{Order, render};
use caix::translate::{Source, Target, translate};

/// Translation at the border: protocols, and briefs per harness and tier.
#[derive(Parser)]
#[command(name = "caix", version, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Render one brief for a harness and a tier.
    Render(RenderArgs),
    /// Turn a provider's request, or a tool list, into what `caig` takes.
    Translate {
        /// The protocol of the input.
        #[arg(long)]
        from: Protocol,
        /// The `caig` provider the result is for.
        #[arg(long)]
        to: Provider,
        /// The JSON document; standard input when absent.
        #[arg(long, value_name = "FILE")]
        input: Option<PathBuf>,
    },
}

#[derive(Args)]
struct RenderArgs {
    /// The harness, as its card names it.
    #[arg(long)]
    harness: String,
    /// The kind of work, which has its own ladder of tiers.
    #[arg(long)]
    kind: String,
    /// A tier of that ladder.
    #[arg(long)]
    tier: String,
    /// The brief; it is read and never written.
    #[arg(long, value_name = "FILE")]
    brief: PathBuf,
    /// The directory of `caih` harness cards.
    #[arg(long, value_name = "DIR")]
    cards_dir: PathBuf,
    /// The directory of `caip` profiles (`order.toml`, `kinds/`).
    #[arg(long, value_name = "DIR")]
    profiles_dir: PathBuf,
    /// The `cait` tool registry; no tool servers without it.
    #[arg(long, value_name = "FILE")]
    tools: Option<PathBuf>,
    /// Print the whole rendering as JSON instead of the brief alone.
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum Protocol {
    Anthropic,
    OpenaiCompat,
    Mcp,
}

#[derive(Clone, Copy, ValueEnum)]
enum Provider {
    Anthropic,
    OpenaiCompat,
}

fn read(input: Option<PathBuf>) -> io::Result<Vec<u8>> {
    match input {
        Some(path) => std::fs::read(path),
        None => {
            let mut bytes = Vec::new();
            io::stdin().read_to_end(&mut bytes)?;
            Ok(bytes)
        }
    }
}

/// A failure: the line for standard error and the exit code.
struct Failure(String, u8);

/// Something given cannot be read or written.
fn unusable(what: &str) -> Failure {
    Failure(what.to_owned(), 2)
}

/// Something given is unsupported or invalid.
fn refused(what: impl ToString) -> Failure {
    Failure(what.to_string(), 1)
}

fn print(bytes: &[u8]) -> Result<(), Failure> {
    let mut output = io::stdout();
    output
        .write_all(bytes)
        .and_then(|()| output.flush())
        .map_err(|_| unusable("cannot write the result"))
}

/// The card of `harness` and the paths of its fields this version does not
/// know; no card when the directory has none of that name. No other card is
/// read, so none can stop the rendering.
fn card(dir: &Path, harness: &str) -> Result<(Option<HarnessCard>, Vec<String>), Failure> {
    let error = match caih::read_card(dir, harness) {
        Ok((card, added)) => return Ok((Some(card), added)),
        Err(error) => error,
    };
    let absent = error.chain().any(|cause| {
        cause
            .downcast_ref::<io::Error>()
            .is_some_and(|cause| cause.kind() == io::ErrorKind::NotFound)
    });
    if absent {
        return Ok((None, Vec::new()));
    }
    // The outermost message alone, since a cause below it can quote the file.
    // The one cause told is a schema of another major version, which quotes
    // nothing but two numbers.
    let schema = error
        .chain()
        .map(ToString::to_string)
        .find(|cause| cause.starts_with("card schema ") && cause.ends_with("(1.x)"))
        .map_or_else(String::new, |cause| format!(": {cause}"));
    Err(refused(format_args!("invalid cards: {error}{schema}")))
}

fn run_render(arguments: &RenderArgs) -> Result<(), Failure> {
    let brief = std::fs::read(&arguments.brief).map_err(|_| unusable("cannot read the brief"))?;
    let brief =
        String::from_utf8(brief).map_err(|_| refused("invalid: brief: expected UTF-8 text"))?;
    std::fs::read_dir(&arguments.cards_dir)
        .map_err(|_| unusable("cannot read the cards directory"))?;
    let (card, added) = card(&arguments.cards_dir, &arguments.harness)?;
    std::fs::read_dir(&arguments.profiles_dir)
        .map_err(|_| unusable("cannot read the profiles directory"))?;
    let profiles = caip::load_profiles(&arguments.profiles_dir)
        .map_err(|error| refused(format_args!("invalid profiles: {error}")))?;
    let tools = arguments.tools.as_deref().map(registry).transpose()?;
    let order = Order {
        harness: &arguments.harness,
        kind: &arguments.kind,
        tier: &arguments.tier,
        brief: &brief,
    };
    let mut rendering =
        render(order, card.as_slice(), &profiles, tools.as_ref()).map_err(refused)?;
    if !added.is_empty() {
        let harness = &arguments.harness;
        let notices = added.iter().map(|field| {
            format!("harness {harness}: card field {field} is unknown here and passed over")
        });
        rendering
            .protocol_warnings
            .get_or_insert_default()
            .extend(notices);
    }
    for warning in rendering.protocol_warnings.iter().flatten() {
        eprintln!("caix: {warning}");
    }
    if !arguments.json {
        return print(rendering.rendered_brief.as_bytes());
    }
    let mut json =
        serde_json::to_string(&rendering).map_err(|_| unusable("cannot write the result"))?;
    json.push('\n');
    print(json.as_bytes())
}

fn registry(path: &Path) -> Result<Registry, Failure> {
    let text =
        std::fs::read_to_string(path).map_err(|_| unusable("cannot read the tool registry"))?;
    Registry::parse(&text).map_err(|error| refused(format_args!("invalid tool registry: {error}")))
}

fn run_translate(from: Protocol, to: Provider, input: Option<PathBuf>) -> Result<(), Failure> {
    let document = read(input).map_err(|_| unusable("cannot read the input"))?;
    let from = match from {
        Protocol::Anthropic => Source::Anthropic,
        Protocol::OpenaiCompat => Source::OpenAiCompat,
        Protocol::Mcp => Source::Mcp,
    };
    let to = match to {
        Provider::Anthropic => Target::Anthropic,
        Provider::OpenaiCompat => Target::OpenAiCompat,
    };
    let translation = translate(from, to, &document).map_err(refused)?;
    for notice in &translation.notices {
        eprintln!("caix: {notice}");
    }
    let mut json = translation
        .payload
        .to_json()
        .map_err(|_| unusable("cannot write the result"))?;
    json.push('\n');
    print(json.as_bytes())
}

fn main() -> ExitCode {
    let done = match Cli::parse().command {
        Command::Render(arguments) => run_render(&arguments),
        Command::Translate { from, to, input } => run_translate(from, to, input),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure(message, code)) => {
            eprintln!("caix: {message}");
            ExitCode::from(code)
        }
    }
}
