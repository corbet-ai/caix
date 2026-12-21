// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The `caix` command. Exit codes: `0` done, `1` the document is unsupported
//! or invalid, `2` usage, or the input or output could not be used.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};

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

fn main() -> ExitCode {
    let Command::Translate { from, to, input } = Cli::parse().command;
    let Ok(document) = read(input) else {
        eprintln!("caix: cannot read the input");
        return ExitCode::from(2);
    };
    let from = match from {
        Protocol::Anthropic => Source::Anthropic,
        Protocol::OpenaiCompat => Source::OpenAiCompat,
        Protocol::Mcp => Source::Mcp,
    };
    let to = match to {
        Provider::Anthropic => Target::Anthropic,
        Provider::OpenaiCompat => Target::OpenAiCompat,
    };
    let translation = match translate(from, to, &document) {
        Ok(translation) => translation,
        Err(error) => {
            eprintln!("caix: {error}");
            return ExitCode::FAILURE;
        }
    };
    for notice in &translation.notices {
        eprintln!("caix: {notice}");
    }
    let Ok(json) = translation.payload.to_json() else {
        eprintln!("caix: cannot write the result");
        return ExitCode::from(2);
    };
    if writeln!(io::stdout(), "{json}").is_err() {
        eprintln!("caix: cannot write the result");
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}
