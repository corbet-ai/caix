// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Reading an Anthropic Messages request.
//!
//! A user message that answers tool calls becomes a `tool` message holding the
//! results, followed by a `user` message with whatever else it said. `caig`
//! sends a result to an OpenAI-compatible provider only from a `tool` message.

use std::collections::BTreeMap;

use caig::{ContentPart, Message, Request, Role, Thinking, ToolChoice, ToolDef};
use serde_json::{Value, json};

use super::object::{self, Mark, Object, invalid, items, printable};
use super::{Context, Error, Notice, Place, Target, address};

pub(super) fn request(mut top: Object, context: &mut Context) -> Result<Request, Error> {
    let model = top.name("model")?;
    let max_tokens = top.count("max_tokens")?;
    let temperature = top.temperature(1.0, context)?;
    let stream = top.boolean("stream")?;
    let system = match top.take("system") {
        None => None,
        Some(Value::String(text)) => Some(text),
        Some(blocks) => system_blocks(blocks, &top.at("system"), context)?,
    };
    let tools = object::tools(&mut top, context, tool)?;
    let tool_choice = tool_choice(&mut top, !tools.is_empty())?;
    let thinking = thinking(&mut top, context)?;
    let (effort, output_schema) = output_config(&mut top)?;
    let stop_sequences = match top.take("stop_sequences") {
        None => Vec::new(),
        Some(value) => object::strings(value, &top.at("stop_sequences"))?,
    };
    let top_p = top.share("top_p")?;
    let top_k = match top.for_anthropic("top_k", context)? {
        None => None,
        Some(value) => Some(
            value
                .as_u64()
                .and_then(|top_k| u32::try_from(top_k).ok())
                .ok_or_else(|| invalid(top.at("top_k"), "a whole number"))?,
        ),
    };
    let user_id = user_id(&mut top)?;
    let service_tier = top.optional_string("service_tier")?;
    let inference_geo = match top.for_anthropic("inference_geo", context)? {
        None => None,
        Some(Value::String(geo)) => Some(geo),
        Some(_) => return Err(invalid(top.at("inference_geo"), "a string")),
    };
    let container = top.for_anthropic("container", context)?;
    // Automatic caching marks no block, so there is nowhere to keep it.
    let automatic = top.mark();
    context.cache(automatic, None);

    let path = top.at("messages");
    let mut messages = Vec::new();
    for (value, path) in items(top.required("messages", "an array")?, &path)? {
        message(Object::new(value, path)?, context, &mut messages)?;
    }
    if messages.is_empty() {
        return Err(invalid(path, "at least one message"));
    }
    top.finish()?;

    Ok(Request {
        model,
        system,
        messages,
        max_tokens,
        temperature,
        tools,
        stream,
        metadata: BTreeMap::new(),
        user_id,
        stop_sequences,
        top_p,
        top_k,
        tool_choice,
        thinking,
        effort,
        output_schema,
        service_tier,
        inference_geo,
        container,
        cache: Vec::new(),
    })
}

/// How the tools may be used; `None` where the document says what would happen
/// anyway.
fn tool_choice(top: &mut Object, offered: bool) -> Result<Option<ToolChoice>, Error> {
    let Some(value) = top.take("tool_choice") else {
        return Ok(None);
    };
    let mut choice = Object::new(value, top.at("tool_choice"))?;
    let kind = choice.string("type")?;
    let disable_parallel_tool_use =
        kind != "none" && choice.boolean("disable_parallel_tool_use")?;
    let choice_made = match kind.as_str() {
        "auto" => disable_parallel_tool_use.then_some(ToolChoice::Auto {
            disable_parallel_tool_use,
        }),
        "any" => Some(ToolChoice::Any {
            disable_parallel_tool_use,
        }),
        "tool" => Some(ToolChoice::Tool {
            name: choice.name("name")?,
            disable_parallel_tool_use,
        }),
        "none" => offered.then_some(ToolChoice::None),
        _ => return Err(Error::Unsupported(choice.at("type"))),
    };
    choice.finish()?;
    Ok(choice_made)
}

fn is_object_with(value: &Value, key: &str, expected: Value) -> bool {
    value.as_object().is_some_and(|fields| {
        fields.get(key) == Some(&expected) && fields.iter().all(|(k, v)| k == key || v.is_null())
    })
}

fn thinking(top: &mut Object, context: &mut Context) -> Result<Option<Thinking>, Error> {
    let Some(value) = top.take("thinking") else {
        return Ok(None);
    };
    let mut setting = Object::new(value, top.at("thinking"))?;
    if context.target == Target::OpenAiCompat {
        if setting.string("type")? != "disabled" {
            return Err(Error::Unsupported(top.at("thinking")));
        }
        setting.finish()?;
        context
            .notices
            .push(Notice::ThinkingNotOff(top.at("thinking")));
        return Ok(None);
    }
    let thinking = match setting.string("type")?.as_str() {
        "enabled" => Thinking::Enabled {
            budget_tokens: setting
                .count("budget_tokens")?
                .ok_or_else(|| invalid(setting.at("budget_tokens"), "a positive whole number"))?,
            display: setting.optional_string("display")?,
        },
        "disabled" => Thinking::Disabled,
        "adaptive" => Thinking::Adaptive {
            display: setting.optional_string("display")?,
        },
        "between_tools" => Thinking::BetweenTools,
        _ => return Err(Error::Unsupported(setting.at("type"))),
    };
    setting.finish()?;
    Ok(Some(thinking))
}

/// The effort and the output schema.
fn output_config(top: &mut Object) -> Result<(Option<String>, Option<Value>), Error> {
    let Some(value) = top.take("output_config") else {
        return Ok((None, None));
    };
    let mut config = Object::new(value, top.at("output_config"))?;
    let effort = config.optional_string("effort")?;
    let schema = match config.take("format") {
        None => None,
        Some(value) => {
            let mut format = Object::new(value, config.at("format"))?;
            if format.string("type")? != "json_schema" {
                return Err(Error::Unsupported(format.at("type")));
            }
            let schema = format
                .schema("schema")?
                .ok_or_else(|| invalid(format.at("schema"), "a JSON schema object"))?;
            format.finish()?;
            Some(schema)
        }
    };
    config.finish()?;
    Ok((effort, schema))
}

fn user_id(top: &mut Object) -> Result<Option<String>, Error> {
    let Some(value) = top.take("metadata") else {
        return Ok(None);
    };
    let mut metadata = Object::new(value, top.at("metadata"))?;
    let user_id = metadata.optional_string("user_id")?;
    metadata.finish()?;
    Ok(user_id)
}

fn system_blocks(value: Value, path: &str, context: &mut Context) -> Result<Option<String>, Error> {
    let mut texts = Vec::new();
    // Only a mark on the last block says what a mark on the one string says.
    let mut last = None;
    for (value, block_path) in items(value, path)? {
        let mut block = Object::new(value, block_path)?;
        if block.string("type")? != "text" {
            return Err(Error::Unsupported(block.at("type")));
        }
        texts.push(block.string("text")?);
        context.cache(last.take(), None);
        last = block.mark();
        block.finish()?;
    }
    if texts.len() > 1 {
        context.notices.push(Notice::Joined(path.to_string()));
    }
    let system = (!texts.is_empty()).then(|| texts.join("\n\n"));
    // `caig` sends no empty instruction, so there would be nothing to mark.
    let marked = system.as_deref().filter(|text| !text.is_empty());
    context.cache(last, marked.map(|_| Place::System));
    Ok(system)
}

pub(super) fn tool(
    mut tool: Object,
    context: &mut Context,
    index: usize,
) -> Result<ToolDef, Error> {
    // Tools the provider runs itself carry another type and cannot be moved.
    tool.only_default("type", |value| value == "custom")?;
    let name = tool.name("name")?;
    let description = tool.optional_string("description")?.unwrap_or_default();
    let input_schema = tool
        .schema("input_schema")?
        .ok_or_else(|| invalid(tool.at("input_schema"), "a JSON schema object"))?;
    let strict = tool.boolean("strict")?.then_some(true);
    let mark = tool.mark();
    context.cache(mark, Some(Place::Tool(index)));
    tool.finish()?;
    Ok(ToolDef {
        name,
        description,
        input_schema,
        strict,
    })
}

/// Who a content block stands in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holder {
    User,
    Assistant,
    ToolResult,
}

/// A content part and the cache mark it carried.
type Marked = (ContentPart, Option<Mark>);

fn message(
    mut message: Object,
    context: &mut Context,
    messages: &mut Vec<Message>,
) -> Result<(), Error> {
    let holder = match message.string("role")?.as_str() {
        "user" => Holder::User,
        "assistant" => Holder::Assistant,
        _ => return Err(Error::Unsupported(message.at("role"))),
    };
    let content = message.required("content", "a string or an array of blocks")?;
    let path = message.at("content");
    message.finish()?;

    let parts = content_parts(content, &path, holder, context)?;
    if parts.is_empty() {
        return Err(invalid(path, "at least one block"));
    }
    if holder == Holder::Assistant {
        if context.target == Target::OpenAiCompat {
            no_text_after_a_call(&parts, &path)?;
        }
        push(Role::Assistant, parts, context, messages);
        return Ok(());
    }

    let is_result = |(part, _): &Marked| matches!(part, ContentPart::ToolResult { .. });
    let mut results = parts;
    let answers = results.iter().take_while(|part| is_result(part)).count();
    let rest = results.split_off(answers);
    if rest.iter().any(is_result) {
        return Err(invalid(path, "tool results before any other block"));
    }
    if !results.is_empty() {
        push(Role::Tool, results, context, messages);
    }
    if !rest.is_empty() {
        push(Role::User, rest, context, messages);
    }
    Ok(())
}

/// Add one message, placing the marks of its parts.
fn push(role: Role, parts: Vec<Marked>, context: &mut Context, messages: &mut Vec<Message>) {
    let message = messages.len();
    let content = parts
        .into_iter()
        .enumerate()
        .map(|(index, (part, mark))| {
            // A thinking block takes no mark.
            let markable = !matches!(
                part,
                ContentPart::Thinking { .. } | ContentPart::RedactedThinking { .. }
            );
            context.cache(mark, markable.then_some(Place::Part(message, index)));
            part
        })
        .collect();
    messages.push(Message { role, content });
}

/// An OpenAI-compatible message holds its text apart from its tool calls, so
/// a text after a call would move in front of it.
fn no_text_after_a_call(parts: &[Marked], path: &str) -> Result<(), Error> {
    let mut called = false;
    for (index, (part, _)) in parts.iter().enumerate() {
        match part {
            ContentPart::ToolUse { .. } => called = true,
            ContentPart::Text { text } if called && !text.is_empty() => {
                return Err(Error::Unsupported(format!(
                    "{path}[{index}] (text after a tool call)"
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

fn content_parts(
    content: Value,
    path: &str,
    holder: Holder,
    context: &mut Context,
) -> Result<Vec<Marked>, Error> {
    match content {
        Value::String(text) => Ok(vec![(ContentPart::Text { text }, None)]),
        blocks => items(blocks, path)?
            .into_iter()
            .map(|(value, path)| block(Object::new(value, path)?, holder, context))
            .collect(),
    }
}

fn block(mut block: Object, holder: Holder, context: &mut Context) -> Result<Marked, Error> {
    let kind = block.string("type")?;
    let belongs = match kind.as_str() {
        "text" => true,
        "image" | "document" => holder != Holder::Assistant,
        "thinking" | "redacted_thinking" | "tool_use" => holder == Holder::Assistant,
        "tool_result" => holder == Holder::User,
        other => {
            let place = block.at("type");
            return Err(Error::Unsupported(format!(
                "{place} ({})",
                printable(other)
            )));
        }
    };
    if !belongs {
        return Err(invalid(block.at("type"), "a block this place may hold"));
    }
    if context.target == Target::OpenAiCompat {
        match kind.as_str() {
            "thinking" | "redacted_thinking" => {
                return Err(Error::Unsupported(format!("{} ({kind})", block.at("type"))));
            }
            // `caig` sends only the text of a result there.
            "image" | "document" if holder == Holder::ToolResult => {
                return Err(Error::Unsupported(block.path().to_string()));
            }
            _ => {}
        }
    }
    let part = match kind.as_str() {
        "text" => {
            block.only_default("citations", |value| *value == json!([]))?;
            ContentPart::Text {
                text: block.string("text")?,
            }
        }
        "image" => {
            let mut source = block.object("source")?;
            let part = match source.string("type")?.as_str() {
                "base64" => ContentPart::Image {
                    media_type: source.name("media_type")?,
                    data_b64: source.name("data")?,
                },
                "url" => ContentPart::ImageUrl {
                    url: address(source.name("url")?, source.at("url"))?,
                },
                _ => return Err(Error::Unsupported(source.at("type"))),
            };
            source.finish()?;
            part
        }
        "document" => {
            block.only_default("citations", |value| {
                is_object_with(value, "enabled", json!(false))
            })?;
            let title = block.optional_string("title")?;
            let mut source = block.object("source")?;
            let part = match source.string("type")?.as_str() {
                "base64" => ContentPart::Document {
                    media_type: source.name("media_type")?,
                    data_b64: source.name("data")?,
                    title,
                },
                "url" if context.target == Target::Anthropic => ContentPart::DocumentUrl {
                    url: address(source.name("url")?, source.at("url"))?,
                    title,
                },
                _ => return Err(Error::Unsupported(source.at("type"))),
            };
            source.finish()?;
            part
        }
        "thinking" => ContentPart::Thinking {
            thinking: block.string("thinking")?,
            signature: block.string("signature")?,
        },
        "redacted_thinking" => ContentPart::RedactedThinking {
            data: block.name("data")?,
        },
        "tool_use" => {
            block.only_default("caller", |value| {
                is_object_with(value, "type", json!("direct"))
            })?;
            let id = block.name("id")?;
            let name = block.name("name")?;
            let input = block.required("input", "an object")?;
            if !input.is_object() {
                return Err(invalid(block.at("input"), "an object"));
            }
            ContentPart::ToolUse { id, name, input }
        }
        _ => {
            let is_error = block.boolean("is_error")?;
            if is_error && context.target == Target::OpenAiCompat {
                // That protocol cannot say that a call failed.
                return Err(Error::Unsupported(block.at("is_error")));
            }
            let tool_use_id = block.name("tool_use_id")?;
            let path = block.at("content");
            let inner = match block.take("content") {
                None => Vec::new(),
                Some(content) => content_parts(content, &path, Holder::ToolResult, context)?,
            };
            // A breakpoint names a part of a message, not one inside a result.
            let content = inner
                .into_iter()
                .map(|(part, mark)| {
                    context.cache(mark, None);
                    part
                })
                .collect();
            ContentPart::ToolResult {
                tool_use_id,
                content,
                is_error,
            }
        }
    };
    let mark = block.mark();
    block.finish()?;
    Ok((part, mark))
}
