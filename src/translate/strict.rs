// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Reading JSON without losing any of it. `serde_json` keeps the last of two
//! equal keys without a word, and reads an object under one of the keys it
//! reserves for itself as something else. `caig` reads with the same rules, so
//! either is refused here. Numbers need no such care: they are kept as they
//! are written.

use std::collections::HashSet;
use std::fmt;

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::Value;
use serde_json::value::RawValue;

use super::Error;
use super::object::{invalid, printable};

/// The start of the keys `serde_json` reserves.
const RESERVED: &str = "$serde_json::private::";

/// The document at `path`, refused unless every key and value in it survives.
pub(super) fn parse(text: &[u8], path: &str, expected: &'static str) -> Result<Value, Error> {
    let value: Value = serde_json::from_slice(text).map_err(|_| invalid(path, expected))?;
    // That read bounds the depth, so the text can be walked again.
    let raw: &RawValue = serde_json::from_slice(text).map_err(|_| invalid(path, expected))?;
    walk(raw.get(), path)?;
    Ok(value)
}

/// The entries of an object as they are written, repeats included.
struct Entries<'a>(Vec<(String, &'a RawValue)>);

impl<'de> Deserialize<'de> for Entries<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Read;
        impl<'de> Visitor<'de> for Read {
            type Value = Entries<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    entries.push(entry);
                }
                Ok(Entries(entries))
            }
        }
        deserializer.deserialize_map(Read)
    }
}

fn walk(text: &str, path: &str) -> Result<(), Error> {
    let unread = |_| invalid(path, "a JSON document");
    match text.as_bytes().first() {
        Some(b'{') => {
            let Entries(entries) = serde_json::from_str(text).map_err(unread)?;
            let mut keys = HashSet::new();
            for (key, value) in entries {
                if key.starts_with(RESERVED) {
                    return Err(Error::Unsupported(format!(
                        "{path} (a key the JSON reader keeps for itself)"
                    )));
                }
                let place = format!("{path}.{}", printable(&key));
                if !keys.insert(key) {
                    return Err(invalid(place, "each key once"));
                }
                walk(value.get(), &place)?;
            }
        }
        Some(b'[') => {
            let items: Vec<&RawValue> = serde_json::from_str(text).map_err(unread)?;
            for (index, value) in items.into_iter().enumerate() {
                walk(value.get(), &format!("{path}[{index}]"))?;
            }
        }
        _ => {}
    }
    Ok(())
}
