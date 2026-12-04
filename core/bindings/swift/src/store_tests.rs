use super::*;
use crate::test_support::object;

/// The stamp is seeded where a pull would write it, since no server is reachable here; the device suite asserts what writes it.
#[test]
fn synced_at_crosses_the_swift_boundary_and_survives_a_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path.clone(), None, None, None).unwrap();
    assert_eq!(
        core.status().unwrap().synced_at,
        None,
        "a store that never pulled says it synced"
    );

    let stamp = "2026-10-31T09:15:02.123Z";
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO meta VALUES ('synced_at', ?1)",
            [stamp],
        )
        .unwrap();
    assert_eq!(core.status().unwrap().synced_at.as_deref(), Some(stamp));

    drop(core);
    let reopened = Core::open(path, None, None, None).unwrap();
    assert_eq!(
        reopened.status().unwrap().synced_at.as_deref(),
        Some(stamp),
        "the stamp was lost when the store was opened again"
    );
}

fn queue_note(path: &str, title: &str) -> String {
    let core = Core::open(path.to_string(), None, None, None).unwrap();
    core.create_item(Draft {
        state: None,
        capture_latitude: None,
        capture_longitude: None,
        edges: HashMap::new(),
        r#type: "core.note".into(),
        properties: object(serde_json::json!({ "title": title })),
        id: None,
        tags: Vec::new(),
        tier: None,
        source: None,
        source_id: None,
        occurred_at: None,
        base_version: None,
    })
    .unwrap()
    .id
}

#[test]
fn a_store_is_removed_only_with_the_confirmation_of_the_writes_it_holds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let first = queue_note(&path, "first");
    let shown = read_unsent(path.clone()).unwrap();
    assert_eq!(shown.writes.len(), 1);
    assert_eq!(shown.writes[0].id, first);
    let late = queue_note(&path, "late");

    for agreed in [shown.confirmation.clone(), String::new()] {
        assert!(matches!(
            remove_store(path.clone(), agreed),
            Err(MarfaError::UnsentDiffers {
                unsent: Some(2),
                ..
            })
        ));
        assert_eq!(read_unsent(path.clone()).unwrap().writes.len(), 2);
    }

    let both = read_unsent(path.clone()).unwrap();
    assert!(both.writes.iter().any(|write| write.id == late));
    remove_store(path.clone(), both.confirmation).unwrap();
    assert!(!std::path::Path::new(&path).exists());
    let nothing = read_unsent(path.clone()).unwrap();
    assert!(nothing.writes.is_empty());
    remove_store(path.clone(), nothing.confirmation).unwrap();
}
