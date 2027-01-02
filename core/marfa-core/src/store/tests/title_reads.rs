use super::testing::*;
use super::*;
use crate::store::reads::split_properties;
use serde_json::json;

fn read_whole(text: &str) -> std::result::Result<Option<String>, String> {
    let (properties, why) = split_properties(text);
    let title = properties.get("title").and_then(Value::as_str);
    why.map_or(Ok(title.map(str::to_string)), Err)
}

#[test]
fn a_string_read_alone_is_the_one_a_read_of_the_whole_text_gives() {
    for (text, title) in [
        (r#"{"title":"Plan","body":"text"}"#, Some("Plan")),
        (r#"{"body":"text","title":"Plan"}"#, Some("Plan")),
        (r#"{"title":""}"#, Some("")),
        (r#"{"title":"  "}"#, Some("  ")),
        (
            r#"{"title":"a \"b\" \\ \n \u00e9"}"#,
            Some("a \"b\" \\ \n é"),
        ),
        (r#"{"title":"\ud83d\ude00"}"#, Some("😀")),
        (r#"{"title":"one","title":"two"}"#, Some("two")),
        (r#"{"ti\u0074le":"Plan"}"#, Some("Plan")),
        (r#"{"title":"one","title":2}"#, None),
        (r#"{"title":null}"#, None),
        (r#"{"title":4}"#, None),
        (r#"{"title":["Plan"]}"#, None),
        (r#"{"title":{"title":"Plan"}}"#, None),
        (r#"{"body":{"title":"Plan"}}"#, None),
        ("{}", None),
    ] {
        assert_eq!(
            string_at(text, "title"),
            Ok(title.map(str::to_string)),
            "{text}"
        );
        assert_eq!(string_at(text, "title"), read_whole(text), "{text}");
    }
    for text in [
        "",
        "not json",
        "null",
        r#""title""#,
        r#"["title"]"#,
        r#"{"title":"Plan""#,
        r#"{"title":"Plan"} more"#,
        r#"{"title":"\ud83d"}"#,
        r#"{"title":"Plan","body":"#,
        r#"{"title":"Plan","body":"\x"}"#,
    ] {
        assert!(string_at(text, "title").is_err(), "{text}");
        assert_eq!(string_at(text, "title"), read_whole(text), "{text}");
    }
}

#[test]
fn a_held_title_is_read_at_the_property_its_type_names() {
    let conn = conn();
    let types = json!([
        { "id": "entity", "display_hints": { "title_field": "name" } },
        { "id": "entity.person", "parent": "entity" },
        { "id": "acme.book", "display_hints": { "title_field": "label" } },
        { "id": "acme.plain" },
    ]);
    replace_catalog(
        &conn,
        &WireCatalog {
            types: serde_json::from_value(types).unwrap(),
            edge_types: Vec::new(),
        },
    )
    .unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let all = json!({ "title": "title", "name": "name", "label": "label" });
    let put = |id: &str, r#type: &str, state: &str, properties: Value| {
        let item = wire_item(id, r#type, state, "2026-01-01T00:00:00Z", properties);
        put_server_item(&conn, &item, Some(&[]), &catalog).unwrap();
    };
    for r#type in ["entity.person", "acme.book", "acme.plain"] {
        put(r#type, r#type, "active", all.clone());
    }
    put("untitled", "acme.plain", "archived", json!({}));
    put("binned", "acme.plain", "trashed", all.clone());
    let title = |id: &str| title_held(&conn, &catalog, id).unwrap();
    assert_eq!(title("entity.person"), Some(Some("name".into())));
    assert_eq!(title("acme.book"), Some(Some("label".into())));
    assert_eq!(title("acme.plain"), Some(Some("title".into())));
    assert_eq!(title("untitled"), Some(None));
    assert_eq!(title("binned"), None);
    assert_eq!(title("absent"), None);

    conn.execute(
        "UPDATE items SET properties = 'not json' WHERE id = 'acme.plain'",
        [],
    )
    .unwrap();
    let refused = title_held(&conn, &catalog, "acme.plain").unwrap_err();
    let whole = item_by_id(&conn, "acme.plain").unwrap_err();
    assert!(unreadable(&refused), "{refused}");
    assert_eq!(refused.to_string(), whole.to_string());
}
