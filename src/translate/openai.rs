// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Reading an OpenAI Chat Completions request.

use std::collections::BTreeMap;

use caig::{ContentPart, Message, Request, Role, ToolChoice, ToolDef};
use serde_json::{Value, json};

use super::object::{self, Object, invalid, items, printable};
use super::{Context, Error, Notice, address, strict};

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
    let tool_choice = tool_choice(&mut top, !tools.is_empty())?;
    top.only_default("n", |value| *value == json!(1))?;
    top.only_default("store", |value| *value == json!(false))?;
    // Defaults that clients spell out.
    top.only_default("presence_penalty", |value| value.as_f64() == Some(0.0))?;
    top.only_default("frequency_penalty", |value| value.as_f64() == Some(0.0))?;
    top.only_default("logit_bias", |value| {
        value
            .as_object()
            .is_some_and(|fields| fields.values().all(Value::is_null))
    })?;
    top.only_default("logprobs", |value| *value == json!(false))?;
    // Clients spell out 1, which says nothing and which some providers refuse
    // beside a temperature.
    let top_p = top
        .share("top_p")?
        .filter(|share| share.as_f64() != Some(1.0));
    let stop_sequences = match top.take("stop") {
        None => Vec::new(),
        Some(Value::String(stop)) => vec![stop],
        Some(value) => object::strings(value, &top.at("stop"))?,
    };
    let effort = top.optional_string("reasoning_effort")?;
    let output_schema = output_schema(&mut top, context)?;
    let service_tier = top.optional_string("service_tier")?;
    let user_id = user_id(&mut top, context)?;
    for label in ["prompt_cache_key", "metadata"] {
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
            "user" => messages.push(user(&mut message)?),
            "assistant" => messages.push(assistant(&mut message, context)?),
            "tool" => {
                let result = tool_result(&mut message)?;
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
        user_id,
        stop_sequences,
        top_p,
        top_k: None,
        tool_choice,
        thinking: None,
        effort,
        output_schema,
        service_tier,
        inference_geo: None,
        container: None,
        cache: Vec::new(),
    })
}

/// How the tools may be used; `None` where the document says what would happen
/// anyway.
fn tool_choice(top: &mut Object, offered: bool) -> Result<Option<ToolChoice>, Error> {
    let disable_parallel_tool_use = match top.take("parallel_tool_calls") {
        None => false,
        Some(Value::Bool(parallel)) => !parallel,
        Some(_) => return Err(invalid(top.at("parallel_tool_calls"), "true or false")),
    };
    let auto = || {
        disable_parallel_tool_use.then_some(ToolChoice::Auto {
            disable_parallel_tool_use,
        })
    };
    Ok(match top.take("tool_choice") {
        None => auto().filter(|_| offered),
        Some(Value::String(word)) => match word.as_str() {
            "auto" => auto().filter(|_| offered),
            "required" => Some(ToolChoice::Any {
                disable_parallel_tool_use,
            }),
            "none" => offered.then_some(ToolChoice::None),
            _ => return Err(Error::Unsupported(top.at("tool_choice"))),
        },
        Some(value) => {
            let mut choice = Object::new(value, top.at("tool_choice"))?;
            if choice.string("type")? != "function" {
                return Err(Error::Unsupported(choice.at("type")));
            }
            let mut function = choice.object("function")?;
            choice.finish()?;
            let name = function.name("name")?;
            function.finish()?;
            Some(ToolChoice::Tool {
                name,
                disable_parallel_tool_use,
            })
        }
    })
}

/// The schema of `response_format`, if it asks for one.
fn output_schema(top: &mut Object, context: &mut Context) -> Result<Option<Value>, Error> {
    let Some(value) = top.take("response_format") else {
        return Ok(None);
    };
    let mut format = Object::new(value, top.at("response_format"))?;
    let schema = match format.string("type")?.as_str() {
        "text" => None,
        "json_schema" => {
            let mut wanted = format.object("json_schema")?;
            wanted.discard("name", context);
            // `caig` always asks for the schema to be held, so only a request
            // that asks for the same can be passed on.
            if !wanted.boolean("strict")? {
                return Err(Error::Unsupported(wanted.at("strict")));
            }
            let schema = wanted
                .schema("schema")?
                .ok_or_else(|| invalid(wanted.at("schema"), "a JSON schema object"))?;
            wanted.finish()?;
            Some(schema)
        }
        _ => return Err(Error::Unsupported(format.at("type"))),
    };
    format.finish()?;
    Ok(schema)
}

/// The end user the call is made for, under its newer name or its older one.
fn user_id(top: &mut Object, context: &mut Context) -> Result<Option<String>, Error> {
    let older = top.optional_string("user")?;
    let newer = top.optional_string("safety_identifier")?;
    if newer.is_some() && older.is_some() && newer != older {
        context.notices.push(Notice::Dropped(top.at("user")));
    }
    Ok(newer.or(older))
}

pub(super) fn tool(
    mut tool: Object,
    _context: &mut Context,
    _index: usize,
) -> Result<ToolDef, Error> {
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
    let strict = function.boolean("strict")?.then_some(true);
    function.finish()?;
    Ok(ToolDef {
        name,
        description,
        input_schema,
        strict,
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
    if part.is("type", "file") {
        return file_part(part);
    }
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
    match url.strip_prefix("data:") {
        Some(data) => inline(data)
            .map(|(media_type, data_b64)| ContentPart::Image {
                media_type,
                data_b64,
            })
            .ok_or(Error::Unsupported(place)),
        None => Ok(ContentPart::ImageUrl {
            url: address(url, place)?,
        }),
    }
}

/// A file that travels in the request; one named by an id stays where it is.
fn file_part(mut part: Object) -> Result<ContentPart, Error> {
    part.string("type")?;
    let mut file = part.object("file")?;
    part.finish()?;
    if file.holds("file_id") {
        return Err(Error::Unsupported(file.at("file_id")));
    }
    let title = file.optional_string("filename")?;
    let url = file.string("file_data")?;
    let place = file.at("file_data");
    file.finish()?;
    url.strip_prefix("data:")
        .and_then(inline)
        .map(|(media_type, data_b64)| ContentPart::Document {
            media_type,
            data_b64,
            title,
        })
        .ok_or(Error::Unsupported(place))
}

/// The media type and the bytes of a `data:` URL, after its scheme.
fn inline(url: &str) -> Option<(String, String)> {
    url.split_once(";base64,")
        .filter(|(media, data)| !media.is_empty() && !media.contains(';') && !data.is_empty())
        .map(|(media, data)| (media.to_string(), data.to_string()))
}

fn user(message: &mut Object) -> Result<Message, Error> {
    let content = message.required("content", "a string or an array of parts")?;
    let path = message.at("content");
    let content = parts(content, &path, user_part)?;
    if content.is_empty() {
        return Err(invalid(path, "at least one part"));
    }
    Ok(Message {
        role: Role::User,
        content,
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
        content,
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

fn tool_result(message: &mut Object) -> Result<ContentPart, Error> {
    let tool_use_id = message.name("tool_call_id")?;
    let content = text_content(message)?;
    Ok(ContentPart::ToolResult {
        tool_use_id,
        content,
        is_error: false,
    })
}
