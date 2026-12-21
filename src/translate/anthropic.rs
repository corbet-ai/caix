// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Reading an Anthropic Messages request.
//!
//! A user message that answers tool calls becomes a `tool` message holding the
//! results, followed by a `user` message with whatever else it said. `caig`
//! sends a result to an OpenAI-compatible provider only from a `tool` message.

use std::collections::BTreeMap;

use caig::{ContentPart, Message, Request, Role, ToolDef};
use serde_json::{Value, json};

use super::object::{self, Object, invalid, items, printable};
use super::{Context, Error, Notice, Target};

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
    choice_left_to_the_model(&mut top)?;
    top.only_default("thinking", |value| *value == json!({ "type": "disabled" }))?;
    top.only_default("stop_sequences", |value| *value == json!([]))?;
    top.discard("metadata", context);
    top.discard("cache_control", context);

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
    })
}

/// `tool_choice` may only say what is true without it.
fn choice_left_to_the_model(top: &mut Object) -> Result<(), Error> {
    let Some(value) = top.take("tool_choice") else {
        return Ok(());
    };
    let mut choice = Object::new(value, top.at("tool_choice"))?;
    choice.only_default("type", |value| value == "auto")?;
    choice.only_default("disable_parallel_tool_use", |value| *value == json!(false))?;
    choice.finish()
}

fn system_blocks(value: Value, path: &str, context: &mut Context) -> Result<Option<String>, Error> {
    let mut texts = Vec::new();
    let mut first_marking = None;
    for (value, block_path) in items(value, path)? {
        let mut block = Object::new(value, block_path)?;
        if block.string("type")? != "text" {
            return Err(Error::Unsupported(block.at("type")));
        }
        texts.push(block.string("text")?);
        // One string can bear one marking only.
        let marking = block.take("cache_control");
        if *first_marking.get_or_insert_with(|| marking.clone()) != marking {
            return Err(Error::Unsupported(format!(
                "{} (differs between the blocks to be joined)",
                block.at("cache_control")
            )));
        }
        if marking.is_some() {
            context
                .notices
                .push(Notice::Dropped(block.at("cache_control")));
        }
        block.finish()?;
    }
    if texts.len() > 1 {
        context.notices.push(Notice::Joined(path.to_string()));
    }
    Ok((!texts.is_empty()).then(|| texts.join("\n\n")))
}

pub(super) fn tool(mut tool: Object, context: &mut Context) -> Result<ToolDef, Error> {
    // Tools the provider runs itself carry another type and cannot be moved.
    tool.only_default("type", |value| value == "custom")?;
    let name = tool.name("name")?;
    let description = tool.optional_string("description")?.unwrap_or_default();
    let input_schema = tool
        .schema("input_schema")?
        .ok_or_else(|| invalid(tool.at("input_schema"), "a JSON schema object"))?;
    tool.discard("cache_control", context);
    tool.finish()?;
    Ok(ToolDef {
        name,
        description,
        input_schema,
    })
}

/// Who a content block stands in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holder {
    User,
    Assistant,
    ToolResult,
}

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
        let content = context.keep_apart(parts, true, &path);
        messages.push(Message {
            role: Role::Assistant,
            content,
        });
        return Ok(());
    }

    let is_result = |part: &ContentPart| matches!(part, ContentPart::ToolResult { .. });
    let mut results = parts;
    let answers = results.iter().take_while(|part| is_result(part)).count();
    let rest = results.split_off(answers);
    if rest.iter().any(is_result) {
        return Err(invalid(path, "tool results before any other block"));
    }
    if !results.is_empty() {
        messages.push(Message {
            role: Role::Tool,
            content: results,
        });
    }
    if !rest.is_empty() {
        let content = context.keep_apart(rest, false, &path);
        messages.push(Message {
            role: Role::User,
            content,
        });
    }
    Ok(())
}

/// An OpenAI-compatible message holds its text apart from its tool calls, so
/// a text after a call would move in front of it.
fn no_text_after_a_call(parts: &[ContentPart], path: &str) -> Result<(), Error> {
    let mut called = false;
    for (index, part) in parts.iter().enumerate() {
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
) -> Result<Vec<ContentPart>, Error> {
    match content {
        Value::String(text) => Ok(vec![ContentPart::Text { text }]),
        blocks => items(blocks, path)?
            .into_iter()
            .map(|(value, path)| block(Object::new(value, path)?, holder, context))
            .collect(),
    }
}

fn block(mut block: Object, holder: Holder, context: &mut Context) -> Result<ContentPart, Error> {
    let kind = block.string("type")?;
    let belongs = match kind.as_str() {
        "text" => true,
        "image" => holder != Holder::Assistant,
        "tool_use" => holder == Holder::Assistant,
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
    let part = match kind.as_str() {
        "text" => {
            block.only_default("citations", |value| *value == json!([]))?;
            ContentPart::Text {
                text: block.string("text")?,
            }
        }
        "image" => {
            if holder == Holder::ToolResult && context.target == Target::OpenAiCompat {
                // `caig` sends only the text of a result there.
                return Err(Error::Unsupported(block.path().to_string()));
            }
            let mut source = block.object("source")?;
            if source.string("type")? != "base64" {
                return Err(Error::Unsupported(source.at("type")));
            }
            let media_type = source.name("media_type")?;
            let data_b64 = source.name("data")?;
            source.finish()?;
            ContentPart::Image {
                media_type,
                data_b64,
            }
        }
        "tool_use" => {
            block.only_default("caller", |value| *value == json!({ "type": "direct" }))?;
            let id = block.name("id")?;
            let name = block.name("name")?;
            let input = block.required("input", "an object")?;
            if !input.is_object() {
                return Err(invalid(block.at("input"), "an object"));
            }
            ContentPart::ToolUse { id, name, input }
        }
        _ => {
            // A failed call has no mark in `caig`'s result.
            block.only_default("is_error", |value| *value == json!(false))?;
            let tool_use_id = block.name("tool_use_id")?;
            let path = block.at("content");
            let content = match block.take("content") {
                None => Vec::new(),
                Some(content) => content_parts(content, &path, Holder::ToolResult, context)?,
            };
            ContentPart::ToolResult {
                tool_use_id,
                content: context.keep_apart(content, false, &path),
            }
        }
    };
    block.discard("cache_control", context);
    block.finish()?;
    Ok(part)
}
