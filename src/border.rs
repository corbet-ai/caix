// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `border-translate`: what `caix render` hands to a harness, in the shape of
//! `schemas/border-translate.schema.json`.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// How the rendered brief reaches the harness. Never as an argument value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BriefVia {
    /// Written to the harness's standard input.
    Stdin,
    /// Written to a file whose path is passed to the harness.
    FileArg,
}

/// One brief rendered for one harness and tier.
///
/// `Debug` prints the brief as a length: a brief is private text.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BorderRender {
    /// The harness the brief was rendered for.
    pub harness: String,
    /// The kind of work whose ladder the tier was checked against.
    pub kind: String,
    /// The tier the brief was rendered for.
    pub tier: String,
    /// How the brief reaches the harness.
    pub brief_via: BriefVia,
    /// SHA-256 of the source brief, 64 lowercase hex digits.
    pub brief_sha256: String,
    /// The text the harness receives.
    pub rendered_brief: String,
    /// The tool servers rendered for the harness, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<Map<String, Value>>,
    /// The names of the environment variables each of those servers needs.
    /// Whoever starts the harness sets them, and refuses when one is not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_env: Option<BTreeMap<String, Vec<String>>>,
    /// What was left out, and limits the harness card declares.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_warnings: Option<Vec<String>>,
}

impl fmt::Debug for BorderRender {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BorderRender")
            .field("harness", &self.harness)
            .field("kind", &self.kind)
            .field("tier", &self.tier)
            .field("brief_via", &self.brief_via)
            .field("brief_sha256", &self.brief_sha256)
            .field("rendered_brief_len", &self.rendered_brief.len())
            .field("mcp_servers", &self.mcp_servers.as_ref().map(Map::len))
            .field("requires_env", &self.requires_env)
            .field("protocol_warnings", &self.protocol_warnings)
            .finish()
    }
}

/// Why a render document is refused: the field that is wrong, never its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BorderError(pub &'static str);

impl fmt::Display for BorderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid border render: {}", self.0)
    }
}

impl Error for BorderError {}

impl BorderRender {
    /// Parse one render document and check it.
    pub fn from_json(text: &str) -> Result<Self, BorderError> {
        let render: Self = serde_json::from_str(text).map_err(|_| BorderError("document"))?;
        render.check()?;
        Ok(render)
    }

    /// The rules of the schema that the types alone do not hold.
    pub fn check(&self) -> Result<(), BorderError> {
        let hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        if self.harness.is_empty() {
            return Err(BorderError("harness"));
        }
        if self.kind.is_empty() {
            return Err(BorderError("kind"));
        }
        if self.tier.is_empty() {
            return Err(BorderError("tier"));
        }
        if self.brief_sha256.len() != 64 || !self.brief_sha256.bytes().all(hex) {
            return Err(BorderError("brief_sha256"));
        }
        if self.rendered_brief.is_empty() {
            return Err(BorderError("rendered_brief"));
        }
        let is_env_name = |name: &str| {
            let mut bytes = name.bytes();
            bytes.next().is_some_and(|byte| byte.is_ascii_uppercase())
                && bytes
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
        };
        if self
            .requires_env
            .iter()
            .flat_map(BTreeMap::values)
            .flatten()
            .any(|name| !is_env_name(name))
        {
            return Err(BorderError("requires_env"));
        }
        Ok(())
    }
}
