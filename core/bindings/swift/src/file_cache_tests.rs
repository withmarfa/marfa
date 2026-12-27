use super::*;
use crate::test_support::object;

/// Swift waits for the answer on another thread, so the bytes are held until the answer is released, not until the call returns.
#[test]
fn a_blob_answered_stays_until_its_answer_is_released() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let core = Core::open(path.display().to_string(), None, None, None).unwrap();
    let bytes = b"held while the answer is";
    let hex = "2f63a37d2ed539e29e938b4460bed85e6e7152782affa23f1c34d273fa9c0bb5";
    let blobs = dir.path().join("core.sqlite.blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    std::fs::write(blobs.join(hex), bytes).unwrap();

    let held = core.blob(format!("sha256:{hex}")).unwrap();
    core.set_file_budget(FileBudget::Bytes { bytes: 0 })
        .unwrap();
    assert_eq!(
        std::fs::read(held.path()).ok().as_deref(),
        Some(&bytes[..]),
        "a trim took the bytes of an answer still held"
    );

    // The witness: once the answer is released, a trim takes them.
    drop(held);
    assert_eq!(core.trim_files().unwrap(), bytes.len() as u64);
    assert!(!blobs.join(hex).exists());
}

#[test]
fn fetched_files_are_removed_keeping_an_unsent_upload_and_the_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let core = Core::open(path.display().to_string(), None, None, None).unwrap();
    core.set_file_budget(FileBudget::KeepAll).unwrap();
    let bytes = b"held while the answer is";
    let hex = "2f63a37d2ed539e29e938b4460bed85e6e7152782affa23f1c34d273fa9c0bb5";
    let blobs = dir.path().join("core.sqlite.blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    std::fs::write(blobs.join(hex), bytes).unwrap();
    let source = dir.path().join("unsent.txt");
    std::fs::write(&source, b"not yet sent").unwrap();
    core.put_blob(source.display().to_string(), Some("text/plain".into()))
        .unwrap();
    let unsent = core.queue().unwrap();

    let removable = core.file_cache().unwrap().removable;
    assert_eq!(removable, Some(bytes.len() as u64));
    assert_eq!(core.remove_fetched_files().unwrap(), bytes.len() as u64);
    assert!(!blobs.join(hex).exists());
    assert_eq!(core.queue().unwrap().len(), unsent.len());
    assert_eq!(
        core.file_cache().unwrap().held,
        Some(b"not yet sent".len() as u64),
        "the only copy of an unsent upload was removed"
    );
    assert!(matches!(
        core.file_cache().unwrap().setting,
        FileBudget::KeepAll
    ));
}

#[test]
fn an_attached_file_crosses_with_its_embed_and_reads_back_from_the_body() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    let core = Core::open(path, None, None, None).unwrap();
    let host = core
        .create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            r#type: "core.note".into(),
            properties: object(serde_json::json!({ "title": "Host", "body": "" })),
            id: None,
            tags: Vec::new(),
            tier: None,
            source: None,
            source_id: None,
            occurred_at: None,
            base_version: None,
        })
        .unwrap()
        .item_id
        .unwrap();
    let file = dir.path().join("clip.mov");
    std::fs::write(&file, b"not really a video").unwrap();
    let file = file.display().to_string();
    let attached = core
        .attach(host.clone(), file.clone(), Attachment::default())
        .unwrap();
    let embed = attached.embed.clone().expect("no embed text");
    assert_eq!(embed, "![[clip.mov]]");
    let file_id = attached.item.item_id.clone().unwrap();
    assert_eq!(
        core.embed_text(host.clone(), file_id.clone()).unwrap(),
        embed
    );
    let version = core.get(host.clone()).unwrap().unwrap().version;
    core.update_item(
        host.clone(),
        Edit {
            occurred_at: None,
            clear_occurred_at: false,
            properties: object(serde_json::json!({ "body": format!("{embed} and [[Elsewhere]]") })),
            base_version: version,
            source_id: None,
            replace_properties: false,
            clear_properties: Vec::new(),
            r#type: None,
            tier: None,
            exact: false,
        },
    )
    .unwrap();
    let links = core.body_links(host).unwrap();
    assert_eq!(
        links.embeds,
        vec![BodyName {
            text: embed,
            name: "clip.mov".into(),
            target: BodyTarget::Item { id: file_id },
        }]
    );
    assert_eq!(links.links[0].target, BodyTarget::Pending);
    let added = core
        .add_file(file, Attachment::default(), vec!["kept".into()])
        .unwrap();
    assert!(added.item.item_id.is_some());
}

#[test]
fn attachments_cross_in_the_file_cache_and_a_fetch_of_them() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite").display().to_string();
    // Nothing listens there: a fetch with nothing to fetch asks nothing.
    let core = Core::open(
        path.clone(),
        Some("http://127.0.0.1:9".into()),
        Some("k".into()),
        None,
    )
    .unwrap();
    let none = Attachments {
        held: 0,
        held_bytes: 0,
        partial_bytes: 0,
        not_held: 0,
        not_held_bytes: 0,
        not_held_by_reason: Vec::new(),
    };
    assert_eq!(core.file_cache().unwrap().attachments, Some(none));
    let host = core
        .create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            r#type: "core.note".into(),
            properties: object(serde_json::json!({ "title": "Host", "body": "" })),
            id: None,
            tags: Vec::new(),
            tier: None,
            source: None,
            source_id: None,
            occurred_at: None,
            base_version: None,
        })
        .unwrap()
        .item_id
        .unwrap();
    let file = dir.path().join("photo.png");
    std::fs::write(&file, b"a photo").unwrap();
    core.attach(host, file.display().to_string(), Attachment::default())
        .unwrap();

    let fetched = core.fetch_kept(None).unwrap();
    assert_eq!((fetched.fetched, fetched.fetched_bytes), (0, 0));
    let attachments = fetched.attachments.expect("no attachments");
    assert_eq!((attachments.held, attachments.held_bytes), (1, 7));
    assert_eq!(
        core.set_file_budget(FileBudget::Bytes { bytes: 0 })
            .unwrap(),
        0
    );

    let reader = Core::open_reader(path).unwrap();
    assert!(matches!(
        reader.fetch_kept(None),
        Err(MarfaError::ReadingHandle { .. })
    ));
}
