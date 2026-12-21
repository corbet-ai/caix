// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Translate a provider's request, or a tool list, into what `caig` takes.
//!
//! The output is always `caig`'s own type: `caig` writes the provider's wire
//! format when it sends, so there is one encoder in the family and this module
//! has none. [`Target`] names the provider the request is going to, so that
//! nothing is handed over which `caig` would lose on the way there.
//!
//! Every field of the document is carried, named in a [`Notice`], or refused.
//! Errors name the place that is wrong and never repeat a value.

use std::error::Error as StdError;
use std::fmt;

use caig::{ContentPart, Request, ToolDef};
use serde_json::json;

mod anthropic;
mod mcp;
mod object;
mod openai;
mod strict;

use object::Object;

/// The protocol the input document is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Anthropic Messages.
    Anthropic,
    /// OpenAI Chat Completions.
    OpenAiCompat,
    /// An MCP `tools/list` result.
    Mcp,
}

/// The `caig` provider the result is going to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// `caig --provider anthropic`.
    Anthropic,
    /// `caig --provider openai-compat`.
    OpenAiCompat,
}

/// What a translation produced.
#[derive(Debug, Clone, PartialEq)]
pub enum Payload {
    /// A whole request.
    Request(Box<Request>),
    /// Tool definitions alone, from a document that held nothing else.
    Tools(Vec<ToolDef>),
}

impl Payload {
    /// The JSON document: a `caig` request, or `{"tools":[...]}`.
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        match self {
            Payload::Request(request) => serde_json::to_string(request),
            Payload::Tools(tools) => serde_json::to_string(&json!({ "tools": tools })),
        }
    }
}

/// A change that does not alter what the model is asked, and is still told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// A field with no place in the result: a display hint or a caller's
    /// label.
    Dropped(String),
    /// A cache mark that is not carried. It tells the provider nothing about
    /// what to say, only what it may keep, so the request may cost more.
    CacheMark(String),
    /// Text blocks joined with a blank line, because `caig` holds the
    /// instructions as one string, or would send the blocks to this provider
    /// with nothing between them.
    Joined(String),
    /// The request sets no token limit, so `caig` sets one of its own for
    /// Anthropic.
    DefaultLimit,
}

impl fmt::Display for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Notice::Dropped(path) => write!(f, "dropped: {path}"),
            Notice::CacheMark(path) => write!(
                f,
                "dropped: {path} (a cache mark is not carried: the request may cost more)"
            ),
            Notice::Joined(path) => write!(f, "joined text blocks: {path}"),
            Notice::DefaultLimit => f.write_str("no token limit: caig sends 4096 to anthropic"),
        }
    }
}

/// A finished translation.
#[derive(Debug, Clone, PartialEq)]
pub struct Translation {
    /// The result.
    pub payload: Payload,
    /// What changed on the way, in the order it was met.
    pub notices: Vec<Notice>,
}

/// Why a document is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The document says something the result cannot say, or would be lost on
    /// the way to the target.
    Unsupported(String),
    /// The document is not a valid document of its protocol.
    Invalid {
        /// Where.
        path: String,
        /// What belongs there.
        expected: &'static str,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unsupported(path) => write!(f, "unsupported: {path}"),
            Error::Invalid { path, expected } => write!(f, "invalid: {path}: expected {expected}"),
        }
    }
}

impl StdError for Error {}

/// What the decoders share.
struct Context {
    target: Target,
    notices: Vec<Notice>,
}

impl Context {
    /// Join the text parts of one message or tool result where `caig` would
    /// otherwise run them together. `always` is for assistant messages, whose
    /// texts `caig` joins even when tool calls stand beside them.
    fn keep_apart(
        &mut self,
        parts: Vec<ContentPart>,
        always: bool,
        path: &str,
    ) -> Vec<ContentPart> {
        let is_text = |part: &ContentPart| matches!(part, ContentPart::Text { .. });
        let texts = parts.iter().filter(|part| is_text(part)).count();
        let run_together = always || texts == parts.len();
        if self.target != Target::OpenAiCompat || texts < 2 || !run_together {
            return parts;
        }
        let joined: Vec<&str> = parts
            .iter()
            .filter_map(|part| match part {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        let mut joined = Some(ContentPart::Text {
            text: joined.join("\n\n"),
        });
        self.notices.push(Notice::Joined(path.to_string()));
        parts
            .into_iter()
            .filter_map(|part| {
                if is_text(&part) {
                    joined.take()
                } else {
                    Some(part)
                }
            })
            .collect()
    }
}

/// Translate one JSON document.
pub fn translate(from: Source, to: Target, document: &[u8]) -> Result<Translation, Error> {
    let value = strict::parse(document, "$", "a JSON document")?;
    let top = Object::new(value, "$".to_string())?;
    let mut context = Context {
        target: to,
        notices: Vec::new(),
    };
    let payload = match from {
        Source::Mcp => Payload::Tools(mcp::tools(top, &mut context)?),
        Source::Anthropic if top.holds_only("tools") => {
            Payload::Tools(object::tool_list(top, &mut context, anthropic::tool)?)
        }
        Source::OpenAiCompat if top.holds_only("tools") => {
            Payload::Tools(object::tool_list(top, &mut context, openai::tool)?)
        }
        Source::Anthropic => Payload::Request(Box::new(anthropic::request(top, &mut context)?)),
        Source::OpenAiCompat => Payload::Request(Box::new(openai::request(top, &mut context)?)),
    };
    if let Payload::Request(request) = &payload
        && request.max_tokens.is_none()
        && to == Target::Anthropic
    {
        context.notices.push(Notice::DefaultLimit);
    }
    Ok(Translation {
        payload,
        notices: context.notices,
    })
}
