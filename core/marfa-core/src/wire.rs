use std::collections::HashMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

fn lenient_i64<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    let number = f64::deserialize(deserializer)?;
    Ok(number as i64)
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

fn lenient_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text),
        Some(other) => Some(other.to_string()),
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireItem {
    pub id: String,
    pub r#type: String,
    #[serde(default)]
    pub properties: Map<String, Value>,
    pub state: String,
    #[serde(default)]
    pub tier: Option<String>,
    #[serde(deserialize_with = "lenient_i64")]
    pub version: i64,
    #[serde(deserialize_with = "lenient_i64")]
    pub schema_version: i64,
    pub source: String,
    #[serde(default)]
    pub source_id: Option<String>,
    pub occurred_at: String,
    pub created_at: String,
    pub updated_at: String,
    pub last_activity_at: String,
    #[serde(default)]
    pub capture_latitude: Option<f64>,
    #[serde(default)]
    pub capture_longitude: Option<f64>,
    #[serde(default)]
    pub trashed_at: Option<String>,
    #[serde(default)]
    pub restored_at: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub read_only_reason: Option<String>,
    #[serde(default)]
    pub edges: Option<HashMap<String, WireEdgeBlock>>,
    /// `None` where the answer carries no `fingerprint` member, `Some(None)` where it carries `null`.
    #[serde(default, deserialize_with = "present")]
    pub fingerprint: Option<Option<String>>,
}

/// What an answered row says of `read_only`, and the source and type that
/// decide it. `read_only` is absent in an answer from a server that does not
/// send it, which says nothing about the rows of that source and type.
#[derive(Debug, Clone, Deserialize)]
pub struct WireReadOnly {
    pub r#type: String,
    pub source: String,
    #[serde(default)]
    pub read_only: Option<bool>,
    #[serde(default)]
    pub read_only_reason: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WireEdge {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    pub edge_type: String,
    #[serde(default)]
    pub properties: Map<String, Value>,
    #[serde(deserialize_with = "lenient_i64")]
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
}

pub type WireEdgeBlock = WirePage<WireEdge>;

#[derive(Debug, Clone, Deserialize)]
pub struct WireMetadata {
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireItemWithMetadata {
    #[serde(default)]
    pub listed: Option<bool>,
    pub item: WireItem,
    pub metadata: WireMetadata,
}

/// A page can be short or empty with a cursor still to follow, so a walk
/// stops on `None`, never on a short page. The key is required, `null`
/// included: serde would otherwise read a page that dropped it as the last.
#[derive(Debug, Clone, Deserialize)]
pub struct WirePage<T> {
    pub data: Vec<T>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub next_cursor: Option<String>,
}

/// One snapshot of `GET /items/{id}/versions`.
#[derive(Debug, Clone, Deserialize)]
pub struct WireSnapshot {
    #[serde(deserialize_with = "lenient_i64")]
    pub version: i64,
    #[serde(default)]
    pub fingerprint: Option<String>,
    pub r#type: String,
    #[serde(default)]
    pub tier: Option<String>,
    pub occurred_at: String,
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub properties: Map<String, Value>,
}

pub type WireVersionPage = WirePage<WireSnapshot>;

#[derive(Debug, Clone, Deserialize)]
pub struct WireErrorBody {
    pub code: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub details: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireErrorEnvelope {
    pub error: WireErrorBody,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct EventPayload {
    #[serde(default)]
    pub listed: Option<bool>,
    #[serde(default)]
    pub instance_id: Option<String>,
    #[serde(default)]
    pub reach: Option<String>,
    pub event_type: String,
    #[serde(default)]
    pub item: Option<WireItem>,
    #[serde(default)]
    pub metadata: Option<WireMetadata>,
    #[serde(default)]
    pub edge: Option<WireEdge>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default, deserialize_with = "lenient_string")]
    pub min_retained_id: Option<String>,
    #[serde(default, deserialize_with = "lenient_string")]
    pub head: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub event_fingerprint: Option<String>,
    #[serde(default)]
    pub cursor_fingerprint: Option<String>,
    #[serde(default)]
    pub resume_checked: Option<bool>,
    /// A `rows.changed`, read by its own shape rather than these fields.
    #[serde(skip)]
    pub rows: Option<RowsEvent>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RowsEvent {
    pub item: RowsItem,
    pub table: String,
    pub batch: String,
    pub last_activity_at: String,
    pub rows: Vec<RowChange>,
    #[serde(default = "included")]
    pub values_included: bool,
    #[serde(default)]
    pub event_fingerprint: Option<String>,
}

impl RowsEvent {
    pub(crate) fn without_values(&self) -> Self {
        let mut event = self.clone();
        for row in &mut event.rows {
            row.values = None;
        }
        event
    }
}

fn included() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
pub struct RowsItem {
    pub id: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RowChange {
    pub id: String,
    #[serde(default)]
    pub values: Option<Map<String, Value>>,
    /// `None` on an event the server logged before rows had versions.
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub withheld: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireConflictResolution {
    #[serde(default)]
    pub fields: Vec<String>,
    #[serde(default)]
    pub strategy: Map<String, Value>,
    #[serde(default)]
    pub conflicted_copy_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireWriteAnswer {
    pub item: WireItem,
    #[serde(default)]
    pub conflict_resolution: Option<WireConflictResolution>,
    #[serde(default)]
    pub acknowledged: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WireEdgeAnswer {
    pub edge: WireEdge,
    #[serde(default)]
    pub acknowledged: bool,
}

#[cfg(test)]
mod tests {
    use super::WirePage;

    #[test]
    fn a_page_without_a_cursor_key_is_refused_and_a_null_one_is_the_last() {
        assert!(serde_json::from_str::<WirePage<u32>>(r#"{"data":[1]}"#).is_err());
        let last: WirePage<u32> =
            serde_json::from_str(r#"{"data":[1],"next_cursor":null}"#).unwrap();
        assert_eq!(last.next_cursor, None);
        let more: WirePage<u32> =
            serde_json::from_str(r#"{"data":[],"next_cursor":"c1"}"#).unwrap();
        assert_eq!(more.next_cursor.as_deref(), Some("c1"));
    }
}
