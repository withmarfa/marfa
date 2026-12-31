use super::*;

thread_local! {
    pub(super) static DOCUMENTS_READ: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

pub(super) fn documents_read() -> usize {
    DOCUMENTS_READ.with(std::cell::Cell::get)
}

thread_local! {
    pub(super) static DISK_LOOKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn disk_looks() -> usize {
    DISK_LOOKS.with(std::cell::Cell::get)
}

thread_local! {
    pub(super) static FILES_CAPTURED: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    pub(super) static FILES_READ: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

thread_local! {
    pub(super) static RENDERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn rendered() -> usize {
    RENDERED_ITEMS.with(|rendered| rendered.borrow_mut().clear());
    RENDERED.with(|rendered| rendered.replace(0))
}

thread_local! {
    pub(super) static RENDERED_ITEMS: RefCell<std::collections::BTreeSet<String>> =
        const { RefCell::new(std::collections::BTreeSet::new()) };
}

pub(super) fn rendered_items() -> std::collections::BTreeSet<String> {
    RENDERED.with(|rendered| rendered.set(0));
    RENDERED_ITEMS.with(|rendered| std::mem::take(&mut *rendered.borrow_mut()))
}

thread_local! {
    pub(super) static PEERS_WALKED: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

pub(super) fn peers_walked() -> usize {
    PEERS_WALKED.with(|walked| walked.replace(0))
}

thread_local! {
    static UNSYNCED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) struct Unsynced(());

impl Drop for Unsynced {
    fn drop(&mut self) {
        UNSYNCED.set(false);
    }
}

pub(super) fn unsynced_fixtures() -> Unsynced {
    UNSYNCED.set(true);
    Unsynced(())
}

fn opened_for_fixture(folder: Folder) -> Folder {
    if UNSYNCED.get() {
        let conn = folder.core.conn().unwrap();
        conn.execute_batch("PRAGMA synchronous = OFF").unwrap();
    }
    folder
}

pub(super) fn scanned_folder() -> (ScannedDir, Folder) {
    scanned_folder_with(serde_json::json!({ "query": {} }), None)
}

pub(super) struct ScannedDir {
    pub(super) dir: tempfile::TempDir,
    pub(super) _registry: registry::tests::OwnRegistry,
}

impl std::ops::Deref for ScannedDir {
    type Target = tempfile::TempDir;

    fn deref(&self) -> &tempfile::TempDir {
        &self.dir
    }
}

pub(super) fn scanned_folder_with(settings: Value, types: Option<Value>) -> (ScannedDir, Folder) {
    let (_, registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with("01a00000-0000-7000-8000-000000000001", settings, types);
    (
        ScannedDir {
            dir,
            _registry: registry,
        },
        folder,
    )
}

pub(super) fn folder_with(
    id: &str,
    settings: Value,
    types: Option<Value>,
) -> (tempfile::TempDir, Folder) {
    let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
    let folder = folder_over(dir.path(), id, settings, types);
    (dir, folder)
}

pub(super) fn folder_over(dir: &Path, id: &str, settings: Value, types: Option<Value>) -> Folder {
    let state = dir.join(STATE_DIR);
    std::fs::create_dir_all(&state).unwrap();
    let core = Core::open(state.join("core.sqlite"), None).unwrap();
    if let Some(types) = types {
        let mut catalog = marfa_rules::builtin::catalog().unwrap();
        catalog
            .types
            .extend(serde_json::from_value::<Vec<marfa_rules::wire::WireType>>(types).unwrap());
        crate::store::replace_catalog(&core.conn().unwrap(), &catalog).unwrap();
    }
    crate::store::upsert_item(
        &core.conn().unwrap(),
        &crate::store::testing::wire_item(
            id,
            "system.folder",
            "active",
            "2026-01-01T00:00:00Z",
            settings,
        ),
        None,
        &Default::default(),
    )
    .unwrap();
    settings_file::bind(&core, id).unwrap();
    drop(core);
    opened_for_fixture(Folder::open(dir, None).unwrap())
}

pub(super) fn settled_under(folder: &Folder, settings: Value) {
    let conn = folder.core.conn().unwrap();
    crate::store::upsert_item(
        &conn,
        &crate::store::testing::wire_item(
            &folder.folder,
            "system.folder",
            "active",
            "2026-01-01T00:00:00Z",
            settings,
        ),
        None,
        &Default::default(),
    )
    .unwrap();
    crate::store::pin(&conn, &folder.folder).unwrap();
    drop(conn);
    let asked = folder.settings().unwrap();
    let conn = folder.core.conn().unwrap();
    let edge_types = EdgeTypes::load(&conn).unwrap();
    let whole = whole_edge_types(&asked, &edge_types, &crate::catalog::load(&conn).unwrap());
    for (key, value) in [
        (
            crate::store::META_SLICE_TYPES,
            serde_json::to_string(&asked.slice_types()).unwrap(),
        ),
        (crate::store::META_SLICE_TIER, asked.tier().to_string()),
        (
            crate::store::META_SLICE_EDGE_TYPES,
            serde_json::to_string(&whole).unwrap(),
        ),
        (crate::store::META_EVENT_CURSOR, "10".into()),
        (crate::reach::FENCE, "a".repeat(64)),
        (crate::store::META_INSTANCE_ID, "instance".into()),
    ] {
        crate::store::meta_set(&conn, key, &value).unwrap();
    }
    match asked.copy_query().unwrap() {
        Some(query) => crate::store::meta_set(
            &conn,
            crate::store::META_SLICE_QUERY,
            &serde_json::to_string(&query).unwrap(),
        )
        .unwrap(),
        None => {
            crate::store::meta_delete(&conn, crate::store::META_SLICE_QUERY).unwrap();
        }
    }
}

pub(super) fn settled_notes(names: &[&str]) -> (ScannedDir, Folder) {
    settled_notes_in(serde_json::json!({ "query": {} }), names)
}

fn settled_notes_in(settings: Value, names: &[&str]) -> (ScannedDir, Folder) {
    let (dir, folder) = scanned_folder_with(settings, None);
    for name in names {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("---\ntitle: {name}\n---\nbody\n")).unwrap();
    }
    assert_eq!(folder.scan().unwrap().created, names.len());
    folder.scan().unwrap();
    (dir, folder)
}

pub(super) fn body_of(folder: &Folder, path: &str) -> String {
    let item_id = state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
        .item_id;
    let item = folder.core.get(&item_id).unwrap().unwrap();
    item.properties
        .get("body")
        .and_then(Value::as_str)
        .unwrap()
        .to_string()
}

pub(super) const QUICK: Duration = Duration::from_secs(3600);

pub(super) fn read(dir: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(name)).ok()
}

// Records the bound file's edge lines as a pull that wrote them would.
pub(super) fn as_pulled(folder: &Folder, path: &str) {
    let conn = folder.core.conn().unwrap();
    let bound = state::bound_at(&conn, path).unwrap().unwrap();
    let line = bound
        .presentation
        .as_ref()
        .and_then(|shown| line_of(shown.front()))
        .expect("the file carries a version line");
    let mut record = shown::shown(&conn, &bound.item_id)
        .unwrap()
        .unwrap_or_default();
    record.edges = Some(shown::EdgeRecord::first(None, &[], line, &bound.lines));
    shown::keep(&conn, &bound.item_id, &record).unwrap();
}

pub(super) fn landed(folder: &Folder, path: &str) -> String {
    use crate::store::{self, meta_set};
    let conn = folder.core.conn().unwrap();
    meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
    meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
    meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
    meta_set(
        &conn,
        store::META_SLICE_TYPES,
        "[\"core.note\",\"core.file\"]",
    )
    .unwrap();
    meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
    let mut bound = state::bound_at(&conn, path).unwrap().unwrap();
    conn.execute(
        "UPDATE items SET version = 1 WHERE id = ?1",
        [&bound.item_id],
    )
    .unwrap();
    let print = store::item_by_id(&conn, &bound.item_id)
        .unwrap()
        .and_then(|item| item.fingerprint());
    for write in bound.bases.sent_writes() {
        bound
            .bases
            .answer(&write, 1, print.clone(), Default::default());
    }
    state::bind(&conn, &bound).unwrap();
    bound.item_id
}

pub(super) fn answered_notes_in(settings: Value, names: &[&str]) -> (ScannedDir, Folder) {
    let (dir, folder) = settled_notes_in(settings, names);
    for name in names {
        landed(&folder, name);
    }
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    (dir, folder)
}

pub(super) fn watched_notes(
    names: &[&str],
) -> (ScannedDir, Folder, crate::scripted::Scripted, watch::Passes) {
    watched_notes_in(serde_json::json!({ "query": {} }), names)
}

pub(super) fn watched_notes_in(
    settings: Value,
    names: &[&str],
) -> (ScannedDir, Folder, crate::scripted::Scripted, watch::Passes) {
    let (dir, folder) = answered_notes_in(settings, names);
    drop(folder);
    let server = crate::scripted::Scripted::start();
    let folder = opened_for_fixture(
        Folder::open(
            dir.path(),
            Some(crate::Server {
                url: server.url(),
                key: "fixture".into(),
            }),
        )
        .unwrap(),
    );
    let mut passes = watch::Passes::default();
    rendered();
    passes.run(&folder, true).unwrap();
    assert!(rendered() > 0, "the first pass rendered no file");
    settle(&folder, &mut passes);
    (dir, folder, server, passes)
}

/// Answers the writes of an item, and of its place in the folder, as a server at its limit does.
pub(super) fn limited(server: &crate::scripted::Scripted, folder: &Folder, item: &str) {
    let edge = folder.placement(item).unwrap().unwrap().id;
    for path in [format!("/items/{item}"), format!("/edges/{edge}")] {
        let answers = (0..8).map(|_| crate::scripted::refusal(429, "rate_limited"));
        server.on(&path, answers.collect());
    }
}

pub(super) fn settle(folder: &Folder, passes: &mut watch::Passes) {
    for _ in 0..3 {
        passes.run(folder, false).unwrap();
        if rendered() == 0 {
            return;
        }
    }
    panic!("three passes over an unchanged folder each rendered files");
}

thread_local! {
    pub(super) static READ_ITEMS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(super) fn read_items() -> usize {
    READ_ITEMS.with(|read| read.replace(0))
}

pub(super) fn id_at(folder: &Folder, path: &str) -> String {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
        .item_id
}

pub(super) fn past_the_grace(folder: &Folder, path: &str) {
    let long_ago =
        crate::store::iso_at(crate::clock::system_time() - RENAME_GRACE - Duration::from_secs(1));
    let conn = folder.core.conn().unwrap();
    let aged = conn
        .execute(
            "UPDATE folder_journal SET missing_since = ?2 WHERE path = ?1",
            [path, long_ago.as_str()],
        )
        .unwrap();
    assert!(aged > 0, "{path} is not journaled");
}

/// As a pass leaves `folder` once the registry was lost: listed again, and still waiting for each folder it met.
pub(super) fn registry_was_lost(folder: &Folder) {
    crate::store::meta_delete(&folder.core.conn().unwrap(), elsewhere::META_LISTED_IN).unwrap();
}

pub(super) fn kept(folder: &Folder, path: &str) -> Option<state::Kept> {
    state::journaled(&folder.core.conn().unwrap())
        .unwrap()
        .into_iter()
        .find(|row| row.path == path)
        .and_then(|row| row.kept)
}

pub(super) fn carried_by(folder: &Folder, item: &str) -> Option<(String, String)> {
    state::carried(&folder.core.conn().unwrap(), item)
        .unwrap()
        .map(|record| (record.home.clone(), record.carrier().to_string()))
}

pub(super) fn deletes_queued(folder: &Folder) -> Vec<Option<i64>> {
    folder
        .core
        .queue()
        .unwrap()
        .into_iter()
        .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
        .map(|write| write.base_version)
        .collect()
}

pub(super) fn set_item_state(folder: &Folder, id: &str, state: &str) {
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE items SET state = ?1, version = version + 1 WHERE id = ?2",
            [state, id],
        )
        .unwrap();
}

pub(super) fn trashed_elsewhere(folder: &Folder, item_id: &str) {
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE items SET state = 'trashed', trashed_at = '2026-01-02T00:00:00Z'
                 WHERE id = ?1",
            [item_id],
        )
        .unwrap();
}

#[cfg(debug_assertions)]
pub(super) fn transitions_queued(folder: &Folder, item_id: &str) -> Vec<Value> {
    let conn = folder.core.conn().unwrap();
    let mut statement = conn
        .prepare("SELECT payload FROM queue WHERE kind = 'transition_item' AND item_id = ?1")
        .unwrap();
    statement
        .query_map([item_id], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|payload| serde_json::from_str(&payload.unwrap()).unwrap())
        .collect()
}

#[cfg(debug_assertions)]
pub(super) fn state_held(folder: &Folder, item_id: &str) -> ItemState {
    crate::store::items_by_ids(&folder.core.conn().unwrap(), &[item_id.to_string()])
        .unwrap()
        .pop()
        .unwrap()
        .state
}

pub(super) fn drop_notes(dir: &Path, names: &[&str]) {
    for name in names {
        std::fs::write(dir.join(name), format!("{name} words\n")).unwrap();
    }
}

pub(super) fn write_note(dir: &Path, name: &str, lines: &str) {
    std::fs::write(
        dir.join(name),
        format!("---\ntitle: {name}\n{lines}---\nbody\n"),
    )
    .unwrap();
}

pub(super) fn changed_elsewhere(folder: &Folder, item_id: &str, body: &str) {
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE items SET version = version + 1,
                   properties = json_set(properties, '$.body', ?2)
                 WHERE id = ?1",
            [item_id, body],
        )
        .unwrap();
}

pub(super) fn bound_paths(folder: &Folder) -> Vec<(String, String)> {
    state::every_bound(&folder.core.conn().unwrap())
        .unwrap()
        .into_iter()
        .map(|bound| (bound.path, bound.item_id))
        .collect()
}

pub(super) const BINNED_SHELF: &str = "01a00000-0000-7000-8000-0000000000b1";
pub(super) const SHELF: &str = "01a00000-0000-7000-8000-0000000000b2";

pub(super) fn folder_beside_shelves(settings: Value) -> (ScannedDir, Folder) {
    let (dir, folder) = scanned_folder_with(settings, Some(serde_json::json!([])));
    {
        let conn = folder.core.conn().unwrap();
        for (id, state) in [(BINNED_SHELF, "trashed"), (SHELF, "active")] {
            crate::store::upsert_item(
                &conn,
                &crate::store::testing::wire_item(
                    id,
                    "core.collection",
                    state,
                    "2026-01-01T00:00:00Z",
                    serde_json::json!({ "title": id }),
                ),
                None,
                &Default::default(),
            )
            .unwrap();
        }
    }
    (dir, folder)
}

pub(super) fn queued_kinds(folder: &Folder, kind: WriteKind) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|row| row.kind == kind)
        .count()
}

pub(super) fn bound_item(folder: &Folder, path: &str) -> Option<String> {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .map(|bound| bound.item_id)
}

pub(super) fn queued_edge_writes(folder: &Folder) -> Vec<(&'static str, String, String, String)> {
    let conn = folder.core.conn().unwrap();
    let mut found = Vec::new();
    for row in crate::store::waiting_writes(&conn).unwrap() {
        match row.kind {
            WriteKind::CreateEdge => {
                let end = |field: &str| row.body[field].as_str().unwrap().to_string();
                found.push(("create", end("from_id"), end("edge_type"), end("to_id")));
            }
            WriteKind::DeleteEdge => found.push((
                "delete",
                row.edge_id.clone().unwrap(),
                String::new(),
                String::new(),
            )),
            _ => {}
        }
    }
    found.retain(|(_, _, edge_type, _)| edge_type != PLACEMENT_EDGE);
    found.sort();
    found
}

pub(super) fn keeps_case_apart(dir: &std::path::Path) -> bool {
    std::fs::write(dir.join("case.probe"), b"").unwrap();
    let apart = !dir.join("CASE.probe").exists();
    std::fs::remove_file(dir.join("case.probe")).unwrap();
    apart
}

pub(super) fn commits_during(folder: &Folder, work: impl FnOnce()) -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COMMITS: AtomicUsize = AtomicUsize::new(0);
    COMMITS.store(0, Ordering::SeqCst);
    let _ = folder.core.conn().unwrap().commit_hook(Some(|| {
        COMMITS.fetch_add(1, Ordering::SeqCst);
        false
    }));
    work();
    let _ = folder
        .core
        .conn()
        .unwrap()
        .commit_hook(None::<fn() -> bool>);
    COMMITS.load(Ordering::SeqCst)
}

#[cfg(unix)]
pub(super) struct OnAnotherVolume(u64);

#[cfg(unix)]
impl OnAnotherVolume {
    pub(super) fn at(directory: &Path, name: &str) -> OnAnotherVolume {
        use std::os::unix::fs::MetadataExt;
        let inode = std::fs::metadata(directory).unwrap().ino();
        FOREIGN_VOLUMES.with(|foreign| foreign.borrow_mut().push((inode, name.into())));
        OnAnotherVolume(inode)
    }
}

#[cfg(unix)]
impl Drop for OnAnotherVolume {
    fn drop(&mut self) {
        FOREIGN_VOLUMES.with(|foreign| foreign.borrow_mut().retain(|(inode, _)| *inode != self.0));
    }
}

#[cfg(target_os = "macos")]
pub(super) fn set_created(path: &Path, created: std::time::SystemTime) {
    use std::os::macos::fs::FileTimesExt;
    let times = std::fs::FileTimes::new().set_created(created);
    std::fs::File::open(path).unwrap().set_times(times).unwrap();
}

#[cfg(target_os = "macos")]
pub(super) fn created_years_ago(path: &Path) -> std::time::SystemTime {
    let created = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    set_created(path, created);
    created
}
