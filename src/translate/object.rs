// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Reading a JSON object so that nothing in it is passed over: each field is
//! taken out as it is used, and whatever is left at the end is refused. A
//! `null` counts as absent.

use serde_json::{Map, Number, Value};

use super::{Context, Error, Notice};

/// A `cache_control` taken from the document: a hint about cost, and no part
/// of what the model reads.
pub(super) struct Mark {
    pub(super) path: String,
    value: Value,
}

impl Mark {
    /// The lifetime of a mark in the one form `caig` writes; `None` for any
    /// other form.
    pub(super) fn lifetime(&self) -> Option<Option<String>> {
        let fields = self.value.as_object()?;
        let other =
            |(key, value): (&String, &Value)| !value.is_null() && key != "type" && key != "ttl";
        if fields.get("type")? != "ephemeral" || fields.iter().any(other) {
            return None;
        }
        match fields.get("ttl") {
            None | Some(Value::Null) => Some(None),
            Some(Value::String(ttl)) => Some(Some(ttl.clone())),
            Some(_) => None,
        }
    }
}

/// One JSON object and its place in the document.
pub(super) struct Object {
    path: String,
    fields: Map<String, Value>,
}

/// A name from the document, fit to print: a word, or a placeholder. Anything
/// longer or with digits could be a pasted secret.
pub(super) fn printable(name: &str) -> &str {
    let word = |c: char| c.is_ascii_alphabetic() || c == '_' || c == '-';
    if !name.is_empty() && name.len() <= 40 && name.chars().all(word) {
        name
    } else {
        "<name>"
    }
}

/// An error for a value that is not what belongs at `path`.
pub(super) fn invalid(path: impl Into<String>, expected: &'static str) -> Error {
    Error::Invalid {
        path: path.into(),
        expected,
    }
}

/// The items of an array, each with its place.
pub(super) fn items(value: Value, path: &str) -> Result<Vec<(Value, String)>, Error> {
    match value {
        Value::Array(values) => Ok(values
            .into_iter()
            .enumerate()
            .map(|(index, value)| (value, format!("{path}[{index}]")))
            .collect()),
        _ => Err(invalid(path, "an array")),
    }
}

impl Object {
    pub(super) fn new(value: Value, path: String) -> Result<Self, Error> {
        match value {
            Value::Object(fields) => Ok(Self { path, fields }),
            _ => Err(invalid(path, "an object")),
        }
    }

    pub(super) fn path(&self) -> &str {
        &self.path
    }

    /// The place of `field` in the document.
    pub(super) fn at(&self, field: &str) -> String {
        format!("{}.{field}", self.path)
    }

    /// Whether `field` is there and says something.
    pub(super) fn holds(&self, field: &str) -> bool {
        self.fields.get(field).is_some_and(|value| !value.is_null())
    }

    pub(super) fn holds_only(&self, field: &str) -> bool {
        self.holds(field)
            && self
                .fields
                .iter()
                .all(|(key, value)| key == field || value.is_null())
    }

    /// Whether `field` is the string `text`, leaving it in place.
    pub(super) fn is(&self, field: &str, text: &str) -> bool {
        self.fields.get(field).is_some_and(|value| value == text)
    }

    pub(super) fn take(&mut self, field: &str) -> Option<Value> {
        self.fields.remove(field).filter(|value| !value.is_null())
    }

    pub(super) fn required(&mut self, field: &str, expected: &'static str) -> Result<Value, Error> {
        self.take(field)
            .ok_or_else(|| invalid(self.at(field), expected))
    }

    pub(super) fn optional_string(&mut self, field: &str) -> Result<Option<String>, Error> {
        match self.take(field) {
            None => Ok(None),
            Some(Value::String(text)) => Ok(Some(text)),
            Some(_) => Err(invalid(self.at(field), "a string")),
        }
    }

    pub(super) fn string(&mut self, field: &str) -> Result<String, Error> {
        self.optional_string(field)?
            .ok_or_else(|| invalid(self.at(field), "a string"))
    }

    /// A string that names something, so it cannot be empty.
    pub(super) fn name(&mut self, field: &str) -> Result<String, Error> {
        let name = self.string(field)?;
        if name.is_empty() {
            return Err(invalid(self.at(field), "a non-empty string"));
        }
        Ok(name)
    }

    pub(super) fn object(&mut self, field: &str) -> Result<Object, Error> {
        let value = self.required(field, "an object")?;
        Object::new(value, self.at(field))
    }

    /// Take a field the result has no place for and that does not change what
    /// the model is asked.
    pub(super) fn discard(&mut self, field: &str, context: &mut Context) {
        if self.take(field).is_some() {
            context.notices.push(Notice::Dropped(self.at(field)));
        }
    }

    /// Take the cache mark of this object.
    pub(super) fn mark(&mut self) -> Option<Mark> {
        let value = self.take("cache_control")?;
        Some(Mark {
            path: self.at("cache_control"),
            value,
        })
    }

    /// Take a field that `caig` has a place for only towards Anthropic.
    pub(super) fn for_anthropic(
        &mut self,
        field: &str,
        context: &Context,
    ) -> Result<Option<Value>, Error> {
        match self.take(field) {
            Some(_) if context.target != super::Target::Anthropic => {
                Err(Error::Unsupported(self.at(field)))
            }
            value => Ok(value),
        }
    }

    /// A number from 0 to 1, as written.
    pub(super) fn share(&mut self, field: &str) -> Result<Option<Number>, Error> {
        self.take(field)
            .map(|value| self.in_range(field, value, 1.0))
            .transpose()
    }

    fn in_range(&self, field: &str, value: Value, limit: f64) -> Result<Number, Error> {
        match value {
            Value::Number(number)
                if number
                    .as_f64()
                    .is_some_and(|value| (0.0..=limit).contains(&value)) =>
            {
                Ok(number)
            }
            _ => Err(invalid(self.at(field), "a number in the protocol's range")),
        }
    }

    /// Accept a field only while it says what would happen anyway.
    pub(super) fn only_default(
        &mut self,
        field: &str,
        is_default: impl Fn(&Value) -> bool,
    ) -> Result<(), Error> {
        match self.take(field) {
            Some(value) if !is_default(&value) => Err(Error::Unsupported(self.at(field))),
            _ => Ok(()),
        }
    }

    pub(super) fn boolean(&mut self, field: &str) -> Result<bool, Error> {
        match self.take(field) {
            None => Ok(false),
            Some(Value::Bool(flag)) => Ok(flag),
            Some(_) => Err(invalid(self.at(field), "true or false")),
        }
    }

    pub(super) fn count(&mut self, field: &str) -> Result<Option<u32>, Error> {
        let Some(value) = self.take(field) else {
            return Ok(None);
        };
        value
            .as_u64()
            .and_then(|count| u32::try_from(count).ok())
            .filter(|count| *count > 0)
            .map(Some)
            .ok_or_else(|| invalid(self.at(field), "a positive whole number"))
    }

    /// The temperature, checked against the range of the source protocol
    /// (`0..=limit`) and of the target.
    pub(super) fn temperature(
        &mut self,
        limit: f64,
        context: &Context,
    ) -> Result<Option<Number>, Error> {
        let Some(value) = self.take("temperature") else {
            return Ok(None);
        };
        let number = self.in_range("temperature", value, limit)?;
        if context.target == super::Target::Anthropic
            && number.as_f64().is_some_and(|value| value > 1.0)
        {
            return Err(Error::Unsupported(self.at("temperature")));
        }
        Ok(Some(number))
    }

    /// A JSON schema for a tool's input.
    pub(super) fn schema(&mut self, field: &str) -> Result<Option<Value>, Error> {
        match self.take(field) {
            None => Ok(None),
            Some(schema @ Value::Object(_)) => Ok(Some(schema)),
            Some(_) => Err(invalid(self.at(field), "a JSON schema object")),
        }
    }

    /// Refuse whatever was not taken.
    pub(super) fn finish(self) -> Result<(), Error> {
        match self.fields.iter().find(|(_, value)| !value.is_null()) {
            None => Ok(()),
            Some((field, _)) => Err(Error::Unsupported(format!(
                "{}.{}",
                self.path,
                printable(field)
            ))),
        }
    }
}

/// A document that holds tool definitions and nothing else.
pub(super) fn tool_list(
    mut top: Object,
    context: &mut Context,
    tool: fn(Object, &mut Context, usize) -> Result<caig::ToolDef, Error>,
) -> Result<Vec<caig::ToolDef>, Error> {
    let tools = tools(&mut top, context, tool)?;
    top.finish()?;
    Ok(tools)
}

/// An array of strings.
pub(super) fn strings(value: Value, path: &str) -> Result<Vec<String>, Error> {
    items(value, path)?
        .into_iter()
        .map(|(value, path)| match value {
            Value::String(text) => Ok(text),
            _ => Err(invalid(path, "a string")),
        })
        .collect()
}

/// The `tools` field, in the shape `tool` reads; absent means none. `tool` is
/// told the position of each.
pub(super) fn tools(
    top: &mut Object,
    context: &mut Context,
    tool: fn(Object, &mut Context, usize) -> Result<caig::ToolDef, Error>,
) -> Result<Vec<caig::ToolDef>, Error> {
    let Some(value) = top.take("tools") else {
        return Ok(Vec::new());
    };
    items(value, &top.at("tools"))?
        .into_iter()
        .enumerate()
        .map(|(index, (value, path))| tool(Object::new(value, path)?, context, index))
        .collect()
}
