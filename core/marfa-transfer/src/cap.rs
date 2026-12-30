use serde::Serialize;
use serde_json::Value;

use crate::import::Import;

pub(crate) const TOO_LARGE: &str = "request_too_large";

// The bytes a value takes in the body of a request, which `serde_json` writes.
pub(crate) fn body_bytes(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |bytes| bytes.len())
}

struct Limit {
    bytes: usize,
    setting: Option<String>,
}

// The most bytes the import puts in a request of one kind, and the limit Marfa named when it last refused one.
pub(crate) struct Cap {
    pub(crate) most: usize,
    limit: Option<Limit>,
    finds_again: bool,
}

impl Cap {
    pub(crate) fn new(most: usize, import: &Import) -> Cap {
        Cap {
            most,
            limit: None,
            finds_again: import.finds_again(),
        }
    }

    // After a refusal of a request of `sent` bytes. `most` always falls, so a page is never cut the same way twice.
    pub(crate) fn lower(&mut self, sent: usize, details: &Value) {
        self.limit = details
            .get("limit_bytes")
            .and_then(Value::as_u64)
            .and_then(|bytes| usize::try_from(bytes).ok())
            .filter(|bytes| *bytes < sent)
            .map(|bytes| Limit {
                bytes,
                setting: details
                    .get("setting")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        self.most = match &self.limit {
            Some(limit) if limit.bytes < self.most => limit.bytes,
            _ => self.most.min(sent) / 2,
        };
    }

    // Why a request of so many bytes is known to be refused.
    pub(crate) fn refuses(&self, bytes: usize) -> Option<String> {
        let limit = self.limit.as_ref().filter(|limit| bytes > limit.bytes)?;
        let held = format!("larger than the {} bytes a request may hold", limit.bytes);
        let Some(setting) = &limit.setting else {
            return Some(format!("{held}."));
        };
        let then = if self.finds_again {
            " Raise the setting, then import the file again."
        } else {
            ""
        };
        Some(format!("{held}, which `{setting}` sets.{then}"))
    }
}
