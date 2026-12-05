//! The fingerprint of a version a device holds, computed from its content with the encoding the server uses (`versions/fingerprint-bytes`), so a version the server answered with none still has one.

use marfa_rules::fingerprint;
use serde_json::{Map, Value};

use crate::model::{Edge, Item};
use crate::wire::{WireEdge, WireItem, WireSnapshot};

pub(crate) fn of_item(
    r#type: &str,
    tier: Option<&str>,
    occurred_at: &str,
    source_id: Option<&str>,
    properties: &Map<String, Value>,
) -> Option<String> {
    Some(fingerprint::text(&fingerprint::item(
        r#type,
        tier?,
        Some(occurred_at),
        source_id,
        Value::Object(properties.clone()),
    )))
}

pub(crate) fn of_edge(
    edge_type: &str,
    from_id: &str,
    to_id: &str,
    properties: &Map<String, Value>,
) -> String {
    fingerprint::text(&fingerprint::edge(
        edge_type,
        from_id,
        to_id,
        Value::Object(properties.clone()),
    ))
}

pub(crate) fn of_row(values: &Map<String, Value>) -> String {
    fingerprint::text(&fingerprint::row(values))
}

impl Item {
    pub(crate) fn fingerprint(&self) -> Option<String> {
        of_item(
            &self.r#type,
            self.tier.map(|tier| tier.as_str()),
            &self.occurred_at,
            self.source_id.as_deref(),
            &self.properties,
        )
    }
}

impl WireItem {
    pub(crate) fn fingerprint(&self) -> Option<String> {
        of_item(
            &self.r#type,
            self.tier.as_deref(),
            &self.occurred_at,
            self.source_id.as_deref(),
            &self.properties,
        )
    }
}

impl WireSnapshot {
    /// Computed from the snapshot's content as the copy's is, or as answered where the content holds no tier.
    pub(crate) fn fingerprint(&self) -> Option<String> {
        of_item(
            &self.r#type,
            self.tier.as_deref(),
            &self.occurred_at,
            self.source_id.as_deref(),
            &self.properties,
        )
        .or_else(|| self.fingerprint.clone())
    }
}

impl Edge {
    pub(crate) fn fingerprint(&self) -> String {
        of_edge(
            &self.edge_type,
            &self.from_id,
            &self.to_id,
            &self.properties,
        )
    }
}

impl WireEdge {
    pub(crate) fn fingerprint(&self) -> String {
        of_edge(
            &self.edge_type,
            &self.from_id,
            &self.to_id,
            &self.properties,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_holds_the_fingerprint_the_contract_vector_gives() {
        let serde_json::Value::Object(properties) =
            serde_json::json!({"body": "", "title": "Hello"})
        else {
            unreachable!()
        };
        assert_eq!(
            of_item(
                "core.note",
                Some("library"),
                "2026-01-02T03:04:05.006Z",
                None,
                &properties
            )
            .as_deref(),
            Some("1:58cb06534ed2f0fee3f796191606d9513db90c27024542e775cd19a94d5d5124")
        );
        assert_eq!(
            of_item(
                "core.note",
                None,
                "2026-01-02T03:04:05.006Z",
                None,
                &properties
            ),
            None
        );
    }
}
