// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Reading a JSON object so that nothing in it is passed over: each field is
//! taken out as it is used, and whatever is left at the end is refused. A
//! `null` counts as absent.

use serde_json::{Map, Value};

use super::{Context, Error, Notice, strict};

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
        self.fields.len() == 1 && self.holds(field)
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

    /// Take the cache mark of this object, which is a hint about cost.
    pub(super) fn uncached(&mut self, context: &mut Context) {
        if self.take("cache_control").is_some() {
            context
                .notices
                .push(Notice::CacheMark(self.at("cache_control")));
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
    ) -> Result<Option<f32>, Error> {
        let Some(value) = self.take("temperature") else {
            return Ok(None);
        };
        let value = value
            .as_f64()
            .filter(|value| (0.0..=limit).contains(value))
            .ok_or_else(|| invalid(self.at("temperature"), "a number in the protocol's range"))?;
        if context.target == super::Target::Anthropic && value > 1.0 {
            return Err(Error::Unsupported(self.at("temperature")));
        }
        // `caig` holds a temperature in single precision.
        let single = value as f32;
        if !strict::same_value(&single.to_string(), &value.to_string()) {
            return Err(strict::changed(&self.at("temperature")));
        }
        Ok(Some(single))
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
    tool: fn(Object, &mut Context) -> Result<caig::ToolDef, Error>,
) -> Result<Vec<caig::ToolDef>, Error> {
    let tools = tools(&mut top, context, tool)?;
    top.finish()?;
    Ok(tools)
}

/// The `tools` field, in the shape `tool` reads; absent means none.
pub(super) fn tools(
    top: &mut Object,
    context: &mut Context,
    tool: fn(Object, &mut Context) -> Result<caig::ToolDef, Error>,
) -> Result<Vec<caig::ToolDef>, Error> {
    let Some(value) = top.take("tools") else {
        return Ok(Vec::new());
    };
    items(value, &top.at("tools"))?
        .into_iter()
        .map(|(value, path)| tool(Object::new(value, path)?, context))
        .collect()
}
