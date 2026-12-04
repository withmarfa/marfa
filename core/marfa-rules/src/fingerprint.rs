//! The fingerprint of a version: a SHA-256 digest of scheme 1's canonical encoding of what the version counts.

use serde_json::{Map, Number, Value};
use sha2::{Digest as _, Sha256};

use crate::number;

pub type Digest = [u8; 32];

const SCHEME: &str = "1:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Item,
    Edge,
    Row,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Item => "item",
            Kind::Edge => "edge",
            Kind::Row => "row",
        }
    }
}

/// The digest of a version's content, which is the object of exactly the members its kind counts.
pub fn digest(kind: Kind, content: &Map<String, Value>) -> Digest {
    let mut hash = Sha256::new();
    string(&mut hash, kind.name());
    object(&mut hash, content);
    hash.finalize().into()
}

/// An item's content: `occurred_at` is the UTC string of the stored time.
pub fn item(
    type_id: &str,
    tier: &str,
    occurred_at: Option<&str>,
    source_id: Option<&str>,
    properties: Value,
) -> Digest {
    let text = |value: Option<&str>| value.map_or(Value::Null, |text| Value::String(text.into()));
    let content = Map::from_iter([
        ("type".to_string(), Value::String(type_id.into())),
        ("tier".to_string(), Value::String(tier.into())),
        ("occurred_at".to_string(), text(occurred_at)),
        ("source_id".to_string(), text(source_id)),
        ("properties".to_string(), properties),
    ]);
    digest(Kind::Item, &content)
}

pub fn edge(edge_type: &str, from_id: &str, to_id: &str, properties: Value) -> Digest {
    let content = Map::from_iter([
        ("edge_type".to_string(), Value::String(edge_type.into())),
        ("from_id".to_string(), Value::String(from_id.into())),
        ("to_id".to_string(), Value::String(to_id.into())),
        ("properties".to_string(), properties),
    ]);
    digest(Kind::Edge, &content)
}

pub fn row(values: &Map<String, Value>) -> Digest {
    digest(Kind::Row, values)
}

/// The answered form: the scheme number, a colon and the digest in lowercase hexadecimal.
pub fn text(digest: &Digest) -> String {
    let mut text = String::with_capacity(SCHEME.len() + 64);
    text.push_str(SCHEME);
    text.push_str(&hex::encode(digest));
    text
}

/// The digest a fingerprint in the answered form names, or `None` for any other text, another scheme included.
pub fn parse(text: &str) -> Option<Digest> {
    let digits = text.strip_prefix(SCHEME)?;
    if digits.len() != 64
        || !digits
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let mut digest = [0u8; 32];
    hex::decode_to_slice(digits, &mut digest).ok()?;
    Some(digest)
}

fn length(hash: &mut Sha256, tag: u8, count: usize) {
    hash.update([tag]);
    hash.update((count as u64).to_be_bytes());
}

fn string(hash: &mut Sha256, text: &str) {
    length(hash, b's', text.len());
    hash.update(text.as_bytes());
}

fn object(hash: &mut Sha256, members: &Map<String, Value>) {
    length(hash, b'o', members.len());
    let mut sorted: Vec<(&String, &Value)> = members.iter().collect();
    sorted.sort_unstable_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    for (key, value) in sorted {
        string(hash, key);
        encode(hash, value);
    }
}

fn number_text(number: &Number) -> String {
    match (number.as_u64(), number.as_i64(), number.as_f64()) {
        (Some(whole), _, _) => whole.to_string(),
        (None, Some(whole), _) => whole.to_string(),
        (None, None, Some(double)) => number::text(double),
        (None, None, None) => number.to_string(),
    }
}

fn encode(hash: &mut Sha256, value: &Value) {
    match value {
        Value::Null => hash.update(b"n"),
        Value::Bool(true) => hash.update(b"t"),
        Value::Bool(false) => hash.update(b"f"),
        Value::Number(number) => {
            let text = number_text(number);
            length(hash, b'd', text.len());
            hash.update(text.as_bytes());
        }
        Value::String(text) => string(hash, text),
        Value::Array(elements) => {
            length(hash, b'a', elements.len());
            for element in elements {
                encode(hash, element);
            }
        }
        Value::Object(members) => object(hash, members),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const FIRST: &str = "1:58cb06534ed2f0fee3f796191606d9513db90c27024542e775cd19a94d5d5124";

    fn item_of(content: &str) -> String {
        let Value::Object(content) = serde_json::from_str(content).unwrap() else {
            panic!("not an object");
        };
        text(&digest(Kind::Item, &content))
    }

    fn note(source_id: Option<&str>, properties: Value) -> String {
        text(&item(
            "core.note",
            "library",
            Some("2026-01-02T03:04:05.006Z"),
            source_id,
            properties,
        ))
    }

    #[test]
    fn the_contract_vectors_hold_byte_for_byte() {
        let cases = [
            (json!({"title": "Hello", "body": ""}), None, FIRST),
            (json!({"body": "", "title": "Hello"}), None, FIRST),
            (
                json!({"title": "Hello", "body": "", "due": null}),
                None,
                "1:899aa9be176f1efb6f499a0bb4bb65e66caaec24efcbbc8b28ca70cb0ece1057",
            ),
            (
                json!({"count": 1}),
                None,
                "1:57a159015f6593250733c867fd042b0c3dc8d3cec26a94041556e7c116e2b94c",
            ),
            (
                serde_json::from_str(r#"{"count":9007199254740993}"#).unwrap(),
                None,
                "1:42b002934b6df48b5467ce4fd44b5aae168411fb64a088f1af6b1e68f1319eef",
            ),
            (
                json!({"count": 9007199254740992_u64}),
                None,
                "1:800c9283617289d29b8d4ba31f5302203333e32fa768e461de4564e7823a3e16",
            ),
            (
                json!({"title": "Caf\u{e9}", "tags": ["b", "a"]}),
                Some("ext-1"),
                "1:ae6e6597c3f540c3777634176bd1a6f2accd2cd3e87897d90afd33dfc35e38f5",
            ),
            (
                json!({"title": "Cafe\u{301}", "tags": ["b", "a"]}),
                Some("ext-1"),
                "1:f745c958d90ff16f427c0b92036af999503ae03ba2943df8987a1fae64465d0d",
            ),
            (
                json!({"count": -42, "ratio": -0.5}),
                None,
                "1:f97c12834d7345020a72f1b6b0e4a218469e91d86c91f83bc579a0383b24e128",
            ),
            (
                json!({"meta": {"list": [[1, "x"], {"k": null}], "flag": false}}),
                None,
                "1:7e6b13e996bf57d05568d56de097c3912025f1408d4f85da1b8cb14a4496a731",
            ),
            (
                json!({"list": [], "map": {}, "text": ""}),
                None,
                "1:58d5aa769baf7bb09cbca2eedc2a5301c87931586933bf1a583ac9fa1a8796dd",
            ),
            (
                json!({"title": "\u{1F600} note"}),
                None,
                "1:488753d6dd3d955224f29c15076c0c48fb8e0d1aefb47d5b00b9df4da8699044",
            ),
        ];
        for (properties, source_id, expected) in cases {
            assert_eq!(
                note(source_id, properties.clone()),
                expected,
                "{properties}"
            );
        }
        assert_eq!(
            text(&edge(
                "parent-of",
                "0190a5b0-0000-7000-8000-000000000001",
                "0190a5b0-0000-7000-8000-000000000002",
                json!({}),
            )),
            "1:b0fb33a9b05c20b738473318f5ea20040feef5a4dfcbcb36f20f96786d0d97a9",
        );
        let Value::Object(values) =
            serde_json::from_str(r#"{"name":"Ada","score":1e+21,"ok":true}"#).unwrap()
        else {
            panic!("not an object");
        };
        assert_eq!(
            text(&row(&values)),
            "1:576129bc5d8db19c1c3ab8a712e5588b056930f485324f05ca1093aabff9ed42",
        );
    }

    #[test]
    fn an_item_written_as_json_hashes_as_its_fields() {
        let content = r#"{"type":"core.note","tier":"library","occurred_at":"2026-01-02T03:04:05.006Z","source_id":null,"properties":{"title":"Hello","body":""}}"#;
        assert_eq!(item_of(content), FIRST);
    }

    #[test]
    fn spellings_of_one_stored_number_hash_alike() {
        let first = note(None, json!({"count": 1}));
        for spelling in ["1", "1.0", "1e0", "10E-1", "1.000"] {
            let properties = serde_json::from_str(&format!(r#"{{"count":{spelling}}}"#)).unwrap();
            assert_eq!(note(None, properties), first, "{spelling}");
        }
        let beyond: Value = serde_json::from_str(r#"{"count":9007199254740993}"#).unwrap();
        let rounded: Value = serde_json::from_str(r#"{"count":9007199254740993.0}"#).unwrap();
        assert_ne!(note(None, beyond), note(None, rounded.clone()));
        assert_eq!(
            note(None, rounded),
            note(None, json!({"count": 9007199254740992_u64}))
        );
        assert_eq!(
            note(None, json!({"count": -0.0})),
            note(None, json!({"count": 0}))
        );
    }

    #[test]
    fn only_the_answered_form_of_scheme_1_parses() {
        let digest = row(&Map::new());
        assert_eq!(parse(&text(&digest)), Some(digest));
        let digits = &text(&digest)[2..];
        for refused in [
            digits.to_string(),
            format!("2:{digits}"),
            format!("1:{}", digits.to_uppercase()),
            format!("1:{}", &digits[1..]),
            format!("1:{digits}0"),
            format!(" 1:{digits}"),
            format!("1:{}g", &digits[1..]),
        ] {
            assert_eq!(parse(&refused), None, "{refused}");
        }
    }
}
