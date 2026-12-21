// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! One brief, rendered for one harness and tier.
//!
//! The harness card (`caih`) says how a brief reaches the harness, the tier is
//! one of the ladder `caip` declares for the kind of work, and `cait` renders
//! the tool connections. The brief itself is handed on unchanged. Nothing here
//! reads a file or the environment.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use caih::{BriefViaCard, HarnessCard};
use caip::Profiles;
use cait::registry::{Registry, ToolKind};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::border::{BorderError, BorderRender, BriefVia};

/// What is asked for. `Debug` is absent on purpose: a brief is private text.
#[derive(Clone, Copy)]
pub struct Order<'a> {
    /// The harness, as its card names it.
    pub harness: &'a str,
    /// The kind of work, which has its own ladder of tiers.
    pub kind: &'a str,
    /// A tier of that ladder.
    pub tier: &'a str,
    /// The source brief.
    pub brief: &'a str,
}

/// Why a brief is not rendered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// No card declares the harness.
    UnknownHarness(String),
    /// The card has no launch, so it does not say how a brief reaches it.
    NoLaunch(String),
    /// The launches of the card take the brief in different ways.
    MixedLaunches(String),
    /// No ladder is declared for the kind of work.
    UnknownKind(String),
    /// The ladder of the kind has no such tier.
    UnknownTier {
        /// The kind of work.
        kind: String,
        /// The tier asked for.
        tier: String,
        /// The tiers the ladder has.
        ladder: Vec<String>,
    },
    /// `cait` could not render the registry.
    Tools,
    /// The result would not have the border shape.
    Border(BorderError),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownHarness(harness) => write!(f, "no card declares harness {harness:?}"),
            Self::NoLaunch(harness) => write!(f, "the card of {harness:?} declares no launch"),
            Self::MixedLaunches(harness) => write!(
                f,
                "the launches of {harness:?} take the brief in different ways"
            ),
            Self::UnknownKind(kind) => write!(f, "no ladder is declared for kind {kind:?}"),
            Self::UnknownTier { kind, tier, ladder } => write!(
                f,
                "the ladder of kind {kind:?} has no tier {tier:?} (it has {})",
                ladder.join(", ")
            ),
            Self::Tools => f.write_str("the tool registry cannot be rendered"),
            Self::Border(error) => error.fmt(f),
        }
    }
}

impl Error for RenderError {}

/// The way every launch of `card` takes a brief.
fn brief_via(card: &HarnessCard) -> Result<BriefVia, RenderError> {
    let mut found = None;
    for launch in &card.launches {
        let via = match launch.brief_via {
            BriefViaCard::Stdin => BriefVia::Stdin,
            BriefViaCard::FileArg => BriefVia::FileArg,
        };
        if found.is_some_and(|other| other != via) {
            return Err(RenderError::MixedLaunches(card.harness.clone()));
        }
        found = Some(via);
    }
    found.ok_or_else(|| RenderError::NoLaunch(card.harness.clone()))
}

/// Refuse a tier that is not on the ladder of the kind of work.
fn on_the_ladder(order: Order<'_>, profiles: &Profiles) -> Result<(), RenderError> {
    let tiers = &profiles
        .kinds
        .get(order.kind)
        .ok_or_else(|| RenderError::UnknownKind(order.kind.to_owned()))?
        .tiers;
    if tiers.iter().any(|tier| tier.id == order.tier) {
        return Ok(());
    }
    Err(RenderError::UnknownTier {
        kind: order.kind.to_owned(),
        tier: order.tier.to_owned(),
        ladder: tiers.iter().map(|tier| tier.id.clone()).collect(),
    })
}

/// What `cait` renders of a registry: the servers, and the variables each needs.
type Servers = (Map<String, Value>, BTreeMap<String, Vec<String>>);

/// The MCP servers of `registry` in `cait`'s rendering, noting in `warnings`
/// every declared tool that is left out.
fn servers(registry: &Registry, warnings: &mut Vec<String>) -> Result<Servers, RenderError> {
    for tool in &registry.tools {
        if tool.kind != ToolKind::Mcp {
            warnings.push(format!("left out {}: not an MCP server", tool.id));
        }
    }
    let mut notes = Vec::new();
    let document = cait::cli::build_render_document(registry, Some(ToolKind::Mcp), &[], &mut notes)
        .map_err(|_| RenderError::Tools)?;
    warnings.extend(String::from_utf8_lossy(&notes).lines().map(str::to_owned));
    let required = document
        .requires_env
        .into_iter()
        .map(|(id, names)| {
            let names = names.into_iter().map(str::to_owned).collect();
            (id.to_owned(), names)
        })
        .collect();
    let servers = document
        .mcp_servers
        .into_iter()
        .map(|(id, server)| {
            let server = serde_json::to_value(server).map_err(|_| RenderError::Tools)?;
            Ok((id.to_owned(), server))
        })
        .collect::<Result<_, _>>()?;
    Ok((servers, required))
}

/// Render `order` against the loaded `cards` and `profiles` and, when given, a
/// tool registry.
pub fn render(
    order: Order<'_>,
    cards: &[HarnessCard],
    profiles: &Profiles,
    tools: Option<&Registry>,
) -> Result<BorderRender, RenderError> {
    let card = cards
        .iter()
        .find(|card| card.harness == order.harness)
        .ok_or_else(|| RenderError::UnknownHarness(order.harness.to_owned()))?;
    let brief_via = brief_via(card)?;
    on_the_ladder(order, profiles)?;
    let mut warnings = Vec::new();
    if card.review_only {
        warnings.push(format!("harness {}: declared review-only", card.harness));
    }
    if card.rare {
        warnings.push(format!("harness {}: declared rare", card.harness));
    }
    let (mcp_servers, requires_env) = tools
        .map(|registry| servers(registry, &mut warnings))
        .transpose()?
        .unzip();
    let render = BorderRender {
        harness: card.harness.clone(),
        kind: order.kind.to_owned(),
        tier: order.tier.to_owned(),
        brief_via,
        brief_sha256: Sha256::digest(order.brief.as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        rendered_brief: order.brief.to_owned(),
        mcp_servers,
        requires_env,
        protocol_warnings: (!warnings.is_empty()).then_some(warnings),
    };
    render.check().map_err(RenderError::Border)?;
    Ok(render)
}
