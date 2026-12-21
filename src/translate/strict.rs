// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Reading JSON without losing any of it. `serde_json` keeps the last of two
//! equal keys and holds a number it cannot keep exactly as the nearest one it
//! can, both without a word. `caig` reads with the same rules, so either is
//! refused here.

use std::collections::HashSet;
use std::fmt;

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;
use serde_json::{Number, Value};

use super::Error;
use super::object::{invalid, printable};

/// The refusal of a number at `path` whose value would not survive.
pub(super) fn changed(path: &str) -> Error {
    Error::Unsupported(format!("{path} (a number that would come out changed)"))
}

/// The document at `path`, refused unless every key and number in it survives.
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
        Some(b'-' | b'0'..=b'9') if !survives(text) => return Err(changed(path)),
        _ => {}
    }
    Ok(())
}

/// Whether the number `text` keeps its value when it is read and written here
/// and then again by `caig`.
fn survives(text: &str) -> bool {
    let rewrite = |text: &str| serde_json::from_str::<Number>(text).map(|n| n.to_string());
    rewrite(text)
        .and_then(|once| rewrite(&once))
        .is_ok_and(|twice| same_value(&twice, text))
}

/// Whether two numbers, written as JSON writes them, have one value.
pub(super) fn same_value(one: &str, other: &str) -> bool {
    decimal(one) == decimal(other)
}

/// The sign, the significant digits and the power of ten of the last of them.
fn decimal(text: &str) -> (bool, String, i64) {
    let unsigned = text.strip_prefix('-');
    let (mantissa, exponent) = unsigned
        .unwrap_or(text)
        .split_once(['e', 'E'])
        .unwrap_or((unsigned.unwrap_or(text), "0"));
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    let trailing = digits.len() - digits.trim_end_matches('0').len();
    let significant = digits.trim_matches('0');
    let power = if significant.is_empty() {
        0
    } else {
        // An exponent beyond `i64` belongs to a number that reads as zero.
        exponent
            .parse()
            .unwrap_or(i64::MIN)
            .saturating_sub(fraction.len() as i64)
            .saturating_add(trailing as i64)
    };
    (unsigned.is_some(), significant.to_string(), power)
}
