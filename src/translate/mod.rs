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

use caig::{CacheBreakpoint, ContentPart, Message, Request, Role, ToolDef};
use serde_json::json;

mod anthropic;
mod mcp;
mod object;
mod openai;
mod strict;

use object::{Mark, Object};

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
            Payload::Request(request) => {
                serde_json::to_value(request).and_then(|value| serde_json::to_string(&value))
            }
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
    /// Thinking was turned off, which this target cannot be told: a reasoning
    /// model there thinks unless it is.
    ThinkingNotOff(String),
    /// A cache mark that is not carried. It tells the provider nothing about
    /// what to say, only what it may keep, so the request may cost more.
    CacheMark(String),
    /// Instruction blocks joined with a blank line, because `caig` holds the
    /// instructions as one string.
    Joined(String),
    /// The request sets no token limit, so `caig` sets one of its own for
    /// Anthropic.
    DefaultLimit,
}

impl fmt::Display for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Notice::Dropped(path) => write!(f, "dropped: {path}"),
            Notice::ThinkingNotOff(path) => write!(
                f,
                "dropped: {path} (the target is not told to not think: a reasoning model may)"
            ),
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
    /// Whether the result can hold cache breakpoints: a request for Anthropic.
    holds_marks: bool,
    cache: Vec<CacheBreakpoint>,
    notices: Vec<Notice>,
}

/// A place in a request that a cache breakpoint can name.
#[derive(Clone, Copy)]
enum Place {
    System,
    Tool(usize),
    Part(usize, usize),
}

impl Context {
    /// Keep a cache mark as a breakpoint at `place`, or name it as left
    /// behind.
    fn cache(&mut self, mark: Option<Mark>, place: Option<Place>) {
        let Some(mark) = mark else {
            return;
        };
        let place = place.filter(|_| self.holds_marks);
        match place.zip(mark.lifetime()) {
            Some((place, ttl)) => self.cache.push(match place {
                Place::System => CacheBreakpoint::System { ttl },
                Place::Tool(index) => CacheBreakpoint::Tool { index, ttl },
                Place::Part(message, part) => CacheBreakpoint::Part { message, part, ttl },
            }),
            None => self.notices.push(Notice::CacheMark(mark.path)),
        }
    }
}

/// `url`, if `caig` passes it on to a provider: `http` or `https` with a host
/// and no login details. The rule is `caig`'s, so its encoder is asked.
fn address(url: String, place: String) -> Result<String, Error> {
    let probe = Request {
        messages: vec![Message {
            role: Role::User,
            content: vec![ContentPart::ImageUrl { url: url.clone() }],
        }],
        ..Request::default()
    };
    match caig::anthropic::request_body(&probe, false) {
        Ok(_) => Ok(url),
        Err(_) => Err(Error::Unsupported(format!(
            "{place} (not an http address without login details)"
        ))),
    }
}

/// Translate one JSON document.
pub fn translate(from: Source, to: Target, document: &[u8]) -> Result<Translation, Error> {
    let value = strict::parse(document, "$", "a JSON document")?;
    let top = Object::new(value, "$".to_string())?;
    let mut context = Context {
        target: to,
        holds_marks: to == Target::Anthropic && !top.holds_only("tools"),
        cache: Vec::new(),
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
        Source::Anthropic => {
            let mut request = anthropic::request(top, &mut context)?;
            request.cache = std::mem::take(&mut context.cache);
            Payload::Request(Box::new(request))
        }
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
