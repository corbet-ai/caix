// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Reading an OpenAI Chat Completions request.

use std::collections::BTreeMap;

use caig::{ContentPart, Message, Request, Role, ToolDef};
use serde_json::{Value, json};

use super::object::{self, Object, invalid, items, printable};
use super::{Context, Error, Notice, strict};

pub(super) fn request(mut top: Object, context: &mut Context) -> Result<Request, Error> {
    let model = top.name("model")?;
    let older = top.count("max_tokens")?;
    let newer = top.count("max_completion_tokens")?;
    if older.is_some() && newer.is_some() && older != newer {
        return Err(invalid(top.at("max_completion_tokens"), "one token limit"));
    }
    let temperature = top.temperature(2.0, context)?;
    let stream = top.boolean("stream")?;
    if let Some(value) = top.take("stream_options") {
        // `caig` always asks for usage when it streams.
        let mut options = Object::new(value, top.at("stream_options"))?;
        options.boolean("include_usage")?;
        options.finish()?;
    }
    let tools = object::tools(&mut top, context, tool)?;
    top.only_default("tool_choice", |value| value == "auto")?;
    top.only_default("parallel_tool_calls", |value| *value == json!(true))?;
    top.only_default("n", |value| *value == json!(1))?;
    top.only_default("stop", |value| *value == json!([]))?;
    top.only_default("store", |value| *value == json!(false))?;
    // Defaults that clients spell out.
    top.only_default("top_p", |value| value.as_f64() == Some(1.0))?;
    top.only_default("presence_penalty", |value| value.as_f64() == Some(0.0))?;
    top.only_default("frequency_penalty", |value| value.as_f64() == Some(0.0))?;
    top.only_default("logit_bias", |value| *value == json!({}))?;
    top.only_default("logprobs", |value| *value == json!(false))?;
    top.only_default("response_format", |value| {
        *value == json!({ "type": "text" })
    })?;
    for label in ["user", "safety_identifier", "prompt_cache_key", "metadata"] {
        top.discard(label, context);
    }

    let path = top.at("messages");
    let mut system: Vec<String> = Vec::new();
    let mut messages: Vec<Message> = Vec::new();
    for (value, path) in items(top.required("messages", "an array")?, &path)? {
        let mut message = Object::new(value, path)?;
        match message.string("role")?.as_str() {
            "system" | "developer" => {
                // `caig` moves instructions to the front, so a later one
                // would change its place.
                if !messages.is_empty() {
                    return Err(Error::Unsupported(message.at("role")));
                }
                system.extend(texts(&mut message)?);
            }
            "user" => messages.push(user(&mut message, context)?),
            "assistant" => messages.push(assistant(&mut message, context)?),
            "tool" => {
                let result = tool_result(&mut message, context)?;
                match messages.last_mut() {
                    Some(last) if last.role == Role::Tool => last.content.push(result),
                    _ => messages.push(Message {
                        role: Role::Tool,
                        content: vec![result],
                    }),
                }
            }
            other => {
                let place = message.at("role");
                return Err(Error::Unsupported(format!(
                    "{place} ({})",
                    printable(other)
                )));
            }
        }
        message.finish()?;
    }
    if messages.is_empty() {
        return Err(invalid(path, "a message besides the instructions"));
    }
    top.finish()?;
    if system.len() > 1 {
        context.notices.push(Notice::Joined(path));
    }

    Ok(Request {
        model,
        system: (!system.is_empty()).then(|| system.join("\n\n")),
        messages,
        max_tokens: newer.or(older),
        temperature,
        tools,
        stream,
        metadata: BTreeMap::new(),
    })
}

pub(super) fn tool(mut tool: Object, _context: &mut Context) -> Result<ToolDef, Error> {
    if tool.string("type")? != "function" {
        return Err(Error::Unsupported(tool.at("type")));
    }
    let mut function = tool.object("function")?;
    tool.finish()?;
    let name = function.name("name")?;
    let description = function.optional_string("description")?.unwrap_or_default();
    // A function without parameters takes an empty object.
    let input_schema = function
        .schema("parameters")?
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));
    function.only_default("strict", |value| *value == json!(false))?;
    function.finish()?;
    Ok(ToolDef {
        name,
        description,
        input_schema,
    })
}

/// The content of a message as its parts, each read by `part`.
fn parts(
    content: Value,
    path: &str,
    part: impl Fn(Object) -> Result<ContentPart, Error>,
) -> Result<Vec<ContentPart>, Error> {
    match content {
        Value::String(text) => Ok(vec![ContentPart::Text { text }]),
        array => items(array, path)?
            .into_iter()
            .map(|(value, path)| part(Object::new(value, path)?))
            .collect(),
    }
}

fn text_part(mut part: Object) -> Result<ContentPart, Error> {
    let kind = part.string("type")?;
    if kind != "text" {
        let place = part.at("type");
        return Err(Error::Unsupported(format!(
            "{place} ({})",
            printable(&kind)
        )));
    }
    let text = part.string("text")?;
    part.finish()?;
    Ok(ContentPart::Text { text })
}

/// The text content an instruction or a tool message must have.
fn text_content(message: &mut Object) -> Result<Vec<ContentPart>, Error> {
    let content = message.required("content", "a string or an array of text parts")?;
    let path = message.at("content");
    let parts = parts(content, &path, text_part)?;
    if parts.is_empty() {
        return Err(invalid(path, "at least one part"));
    }
    Ok(parts)
}

fn texts(message: &mut Object) -> Result<Vec<String>, Error> {
    Ok(text_content(message)?
        .into_iter()
        .filter_map(|part| match part {
            ContentPart::Text { text } => Some(text),
            _ => None,
        })
        .collect())
}

fn user_part(mut part: Object) -> Result<ContentPart, Error> {
    if !part.is("type", "image_url") {
        return text_part(part);
    }
    part.string("type")?;
    let mut image = part.object("image_url")?;
    part.finish()?;
    let url = image.string("url")?;
    image.only_default("detail", |value| value == "auto")?;
    let place = image.at("url");
    image.finish()?;
    // Only an image that travels in the request: `caig` holds no address.
    url.strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .filter(|(media, data)| !media.is_empty() && !media.contains(';') && !data.is_empty())
        .map(|(media, data)| ContentPart::Image {
            media_type: media.to_string(),
            data_b64: data.to_string(),
        })
        .ok_or(Error::Unsupported(place))
}

fn user(message: &mut Object, context: &mut Context) -> Result<Message, Error> {
    let content = message.required("content", "a string or an array of parts")?;
    let path = message.at("content");
    let content = parts(content, &path, user_part)?;
    if content.is_empty() {
        return Err(invalid(path, "at least one part"));
    }
    Ok(Message {
        role: Role::User,
        content: context.keep_apart(content, false, &path),
    })
}

fn assistant(message: &mut Object, context: &mut Context) -> Result<Message, Error> {
    // Echoed back with a reply that cites nothing.
    message.only_default("annotations", |value| *value == json!([]))?;
    let path = message.at("content");
    let mut content = match message.take("content") {
        None => Vec::new(),
        Some(content) => parts(content, &path, text_part)?,
    };
    let calls = match message.take("tool_calls") {
        None => Vec::new(),
        Some(calls) => items(calls, &message.at("tool_calls"))?,
    };
    if !calls.is_empty() {
        // An empty text beside a call says nothing, and Anthropic refuses it.
        content.retain(|part| !matches!(part, ContentPart::Text { text } if text.is_empty()));
    }
    for (value, path) in calls {
        content.push(tool_call(Object::new(value, path)?, context)?);
    }
    if content.is_empty() {
        return Err(invalid(path, "content or tool calls"));
    }
    Ok(Message {
        role: Role::Assistant,
        content: context.keep_apart(content, true, &path),
    })
}

fn tool_call(mut call: Object, context: &mut Context) -> Result<ContentPart, Error> {
    call.only_default("type", |value| value == "function")?;
    // A position in a streamed reply, echoed back by some clients.
    call.discard("index", context);
    let id = call.name("id")?;
    let mut function = call.object("function")?;
    call.finish()?;
    let name = function.name("name")?;
    let arguments = function.string("arguments")?;
    let path = function.at("arguments");
    let expected = "a JSON object in a string";
    // Some clients send nothing for a call without arguments.
    let input = if arguments.is_empty() {
        json!({})
    } else {
        strict::parse(arguments.as_bytes(), &path, expected)?
    };
    if !input.is_object() {
        return Err(invalid(path, expected));
    }
    function.finish()?;
    Ok(ContentPart::ToolUse { id, name, input })
}

fn tool_result(message: &mut Object, context: &mut Context) -> Result<ContentPart, Error> {
    let tool_use_id = message.name("tool_call_id")?;
    let path = message.at("content");
    let content = text_content(message)?;
    Ok(ContentPart::ToolResult {
        tool_use_id,
        content: context.keep_apart(content, false, &path),
    })
}
