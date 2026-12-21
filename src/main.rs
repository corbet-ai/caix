// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The `caix` command.

use clap::Parser;

/// Translation at the border: protocols, and briefs per harness and tier.
#[derive(Parser)]
#[command(name = "caix", version, arg_required_else_help = true)]
struct Cli {}

fn main() {
    Cli::parse();
}
