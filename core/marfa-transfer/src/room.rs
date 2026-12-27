use std::sync::Arc;

use serde_json::Value;

use crate::error::Refusal;
use crate::import::Prepared;
use crate::link::HeldEdge;

// The most an import holds once its file is read, together with the previews that are open.
pub const MAX_KEPT_BYTES: u64 = 2 * 1024 * 1024 * 1024;

// A record, its place in every list of a run, and what the report says of it.
pub(crate) const RECORD: u64 = 512 + size_of::<Prepared>() as u64;

// A value beside what it points at: its name, itself, and its place in the changes.
pub(crate) const VALUE: u64 = size_of::<(Arc<str>, Value)>() as u64 + 8;

// A link beside its text: its name, its write and that write's id, which the report holds once more as JSON and once as text.
pub(crate) const LINK: u64 = 1024;

// An item that a link's name finds.
pub(crate) const CANDIDATE: u64 = 256;

pub(crate) const EDGE: u64 = 160 + size_of::<HeldEdge>() as u64;

pub(crate) fn text(bytes: usize) -> u64 {
    (bytes as u64).next_multiple_of(16)
}

// What a value points at. `serde_json` keeps an object's order in a list of entries, each with its hash, beside a table of their places.
pub(crate) fn heap(value: &Value) -> u64 {
    match value {
        Value::String(held) => text(held.len()),
        Value::Array(values) => values
            .iter()
            .map(|value| size_of::<Value>() as u64 + heap(value))
            .sum(),
        Value::Object(values) => {
            const ENTRY: u64 = size_of::<(usize, String, Value)>() as u64;
            let places = (values.len().max(3) * 8 / 7 + 1).next_power_of_two() as u64;
            let entries: u64 = values
                .iter()
                .map(|(name, value)| ENTRY + text(name.len()) + heap(value))
                .sum();
            places * 9 + 16 + entries
        }
        _ => 0,
    }
}

// A value in the room it needs, where one read from Marfa has up to three times that.
pub(crate) fn fitted(value: Value) -> Value {
    match value {
        Value::Array(mut values) => {
            values.shrink_to_fit();
            values.into_iter().map(fitted).collect()
        }
        Value::Object(values) => values
            .into_iter()
            .map(|(name, value)| (name, fitted(value)))
            .collect(),
        other => other,
    }
}

// How many values one holds, itself among them.
pub(crate) fn count(value: &Value) -> usize {
    match value {
        Value::Array(values) => 1 + values.iter().map(count).sum::<usize>(),
        Value::Object(values) => 1 + values.values().map(count).sum::<usize>(),
        _ => 1,
    }
}

#[derive(Debug)]
pub(crate) struct Room {
    left: u64,
    pub(crate) spent: u64,
    shared: bool,
}

impl Room {
    pub(crate) fn beside(others: u64) -> Room {
        Room {
            left: MAX_KEPT_BYTES.saturating_sub(others),
            spent: 0,
            shared: others > 0,
        }
    }

    pub(crate) fn spend(&mut self, bytes: u64) -> Result<(), Refusal> {
        self.left = self.left.checked_sub(bytes).ok_or(Refusal::TooMuchKept {
            limit: MAX_KEPT_BYTES,
            shared: self.shared,
        })?;
        self.spent += bytes;
        Ok(())
    }
}
