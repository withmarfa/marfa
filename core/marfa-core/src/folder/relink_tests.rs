//! folder-documents/body-link-retitled

use super::test_support::{ScannedDir, deletes_queued, past_the_grace, scanned_folder};
use super::*;
use crate::store::{self, testing};

const TARGET: &str = "01a00000-0000-7000-8000-000000024371";
const HOST: &str = "01a00000-0000-7000-8000-000000024372";
const NAMESAKE: &str = "01a00000-0000-7000-8000-000000024373";
const BODY: &str = "See [[Old]], [[Old|the plan]] and [[Old#Steps]].\n\n`[[Old]]` stays.\n";

fn linked_folder() -> (ScannedDir, Folder) {
    let (dir, folder) = linked_folder_with(&[(HOST, "Host.md", BODY)]);
    assert_eq!(read(&dir, "Host.md").matches("[[Old").count(), 4);
    (dir, folder)
}

fn linked_folder_with(hosts: &[(&str, &str, &str)]) -> (ScannedDir, Folder) {
    let (dir, folder) = scanned_folder();
    {
        let conn = folder.core.conn().unwrap();
        store::meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
        store::meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
        store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
        store::meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
        store::meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let at = "2026-01-01T00:00:00Z";
        store::testing::put_event_item(
            &conn,
            &testing::note(TARGET, "Old", "", at),
            None,
            &catalog,
        )
        .unwrap();
        let folder_id = "01a00000-0000-7000-8000-000000000001";
        let mut placed = vec![(TARGET, "Old.md")];
        for (id, path, body) in hosts {
            store::testing::put_event_item(
                &conn,
                &testing::note(id, "Host", body, at),
                None,
                &catalog,
            )
            .unwrap();
            store::put_server_edge(
                &conn,
                &testing::wire_edge(&format!("references-{id}"), id, TARGET, LINK_EDGE),
            )
            .unwrap();
            placed.push((id, path));
        }
        for (id, path) in placed {
            let mut edge =
                testing::wire_edge(&format!("placed-{id}"), id, folder_id, PLACEMENT_EDGE);
            edge.properties.insert("path".into(), path.into());
            store::put_server_edge(&conn, &edge).unwrap();
        }
    }
    drop(folder);
    let folder = Folder::open(dir.path(), None).unwrap();
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.written, hosts.len() + 1, "{pulled:?}");
    (dir, folder)
}

fn retitle(folder: &Folder, id: &str, title: &str, version: i64) {
    let conn = folder.core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let mut item = testing::note(id, title, "", "2026-01-01T00:00:00Z");
    item.version = version;
    item.updated_at = format!("2026-01-0{version}T00:00:00Z");
    store::testing::put_event_item(&conn, &item, None, &catalog).unwrap();
}

fn read(dir: &ScannedDir, path: &str) -> String {
    std::fs::read_to_string(dir.path().join(path)).unwrap()
}

fn body_of(text: &str) -> &str {
    text.rsplit_once("---\n").map_or(text, |(_, body)| body)
}

fn updates(folder: &Folder, id: &str) -> Vec<(String, Option<String>)> {
    let conn = folder.core.conn().unwrap();
    store::queued_writes(&conn)
        .unwrap()
        .into_iter()
        .filter(|write| {
            write.kind == crate::model::WriteKind::UpdateItem
                && write.item_id.as_deref() == Some(id)
        })
        .map(|write| {
            let sent: Value =
                serde_json::from_str(&store::payload_of(&conn, &write.id).unwrap()).unwrap();
            (
                sent["properties"]["body"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                sent["version_match"].as_str().map(str::to_string),
            )
        })
        .collect()
}

#[test]
fn a_link_to_a_retitled_item_names_it_by_its_new_title() {
    let (dir, folder) = linked_folder();
    retitle(&folder, TARGET, "New", 2);
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.relinked, 1, "{pulled:?}");
    let rewritten = "See [[New]], [[New|the plan]] and [[New#Steps]].\n\n`[[Old]]` stays.\n";
    assert_eq!(body_of(&read(&dir, "Host.md")), rewritten);
    assert!(dir.path().join("New.md").exists());
    assert!(
        !read(&dir, "Host.md").contains("references"),
        "{}",
        read(&dir, "Host.md")
    );
    assert_eq!(
        updates(&folder, HOST),
        [(rewritten.to_string(), Some("exact".to_string()))]
    );

    let scanned = folder.scan().unwrap();
    assert_eq!(scanned.updated, 0, "{scanned:?}");
    let again = folder.pull().unwrap();
    assert_eq!(again.relinked, 0, "{again:?}");
    assert_eq!(updates(&folder, HOST).len(), 1);
}

#[test]
fn a_title_another_item_answers_to_names_the_item_by_its_id() {
    let (dir, folder) = linked_folder();
    {
        let conn = folder.core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        store::testing::put_event_item(
            &conn,
            &testing::note(NAMESAKE, "New", "", "2026-01-01T00:00:00Z"),
            None,
            &catalog,
        )
        .unwrap();
    }
    folder.pull().unwrap();
    retitle(&folder, TARGET, "New", 2);
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.relinked, 1, "{pulled:?}");
    assert_eq!(
        body_of(&read(&dir, "Host.md")),
        format!(
            "See [[{TARGET}|Old]], [[{TARGET}|the plan]] and [[{TARGET}#Steps|Old]].\n\n`[[Old]]` stays.\n"
        )
    );
}

#[test]
fn bytes_the_person_changed_are_kept_and_their_links_wait_for_their_answer() {
    let (dir, folder) = linked_folder();
    let edited = read(&dir, "Host.md").replace("stays.", "stays, edited.");
    std::fs::write(dir.path().join("Host.md"), &edited).unwrap();
    retitle(&folder, TARGET, "New", 2);
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.relinked, 0, "{pulled:?}");
    assert_eq!(read(&dir, "Host.md"), edited);
    assert!(updates(&folder, HOST).is_empty());

    let scanned = folder.scan().unwrap();
    assert_eq!(scanned.updated, 1, "{scanned:?}");
    assert_eq!(folder.pull().unwrap().relinked, 0);
    assert_eq!(updates(&folder, HOST).len(), 1);
}

#[test]
fn a_retitle_this_copy_has_not_heard_the_server_take_rewrites_nothing() {
    let (dir, folder) = linked_folder();
    let old = read(&dir, "Old.md");
    std::fs::write(
        dir.path().join("Old.md"),
        old.replace("title: Old", "title: New"),
    )
    .unwrap();
    let scanned = folder.scan().unwrap();
    assert_eq!(scanned.updated, 1, "{scanned:?}");
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.relinked, 0, "{pulled:?}");
    assert_eq!(body_of(&read(&dir, "Host.md")), BODY);
}

fn add_namesake(folder: &Folder) {
    let conn = folder.core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    store::testing::put_event_item(
        &conn,
        &testing::note(NAMESAKE, "New", "", "2026-01-01T00:00:00Z"),
        None,
        &catalog,
    )
    .unwrap();
}

#[test]
fn a_title_that_would_turn_text_after_the_link_into_code_or_a_comment_names_the_item_by_its_id() {
    for (at, title) in [(2, "It`s"), (3, "Before <!-- after")] {
        let body = "See [[Old]] and `x` here.\n\nThen <!-- a --> stays.\n";
        let (dir, folder) = linked_folder_with(&[(HOST, "Host.md", body)]);
        retitle(&folder, TARGET, title, at);
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.relinked, 1, "{title}: {pulled:?}");
        assert_eq!(
            body_of(&read(&dir, "Host.md")),
            body.replace("[[Old]]", &format!("[[{TARGET}|Old]]")),
            "{title}"
        );
        let scanned = folder.scan().unwrap();
        assert_eq!(scanned.updated, 0, "{title}: {scanned:?}");
        assert!(!read(&dir, "Host.md").contains("references"), "{title}");
    }
}

#[test]
fn a_link_by_id_in_a_table_row_the_reader_cannot_take_apart_leaves_the_document_alone() {
    let body = "| Note | Link |\n| --- | --- |\n| One | [[Old]] |\n";
    let (dir, folder) = linked_folder_with(&[(HOST, "Host.md", body)]);
    add_namesake(&folder);
    folder.pull().unwrap();
    retitle(&folder, TARGET, "New", 2);
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.relinked, 0, "{pulled:?}");
    assert_eq!(body_of(&read(&dir, "Host.md")), body);
    assert!(updates(&folder, HOST).is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn a_document_that_fails_leaves_the_others_and_the_pull_going() {
    const SECOND: &str = "01a00000-0000-7000-8000-000000024374";
    let body = "See [[Old]].\n";
    let (dir, folder) = linked_folder_with(&[(HOST, "Host.md", body), (SECOND, "Second.md", body)]);
    retitle(&folder, TARGET, "New", 2);
    let _failing = crate::fault::fail_on_this_thread(&format!("folder-relink/{HOST}"));
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.relinked, pulled.unrelinked), (1, 1), "{pulled:?}");
    assert_eq!(body_of(&read(&dir, "Host.md")), body);
    assert_eq!(body_of(&read(&dir, "Second.md")), "See [[New]].\n");
    drop(_failing);
    let again = folder.pull().unwrap();
    assert_eq!((again.relinked, again.unrelinked), (1, 0), "{again:?}");
    assert_eq!(body_of(&read(&dir, "Host.md")), "See [[New]].\n");
}

#[test]
fn a_refusal_is_forgotten_once_a_rewrite_lands_or_the_document_leaves_the_copy() {
    let (_dir, folder) = linked_folder();
    let refused = format!("{}{HOST}", "folder_relink_refused/");
    let gone = format!("{}{NAMESAKE}", "folder_relink_refused/");
    {
        let conn = folder.core.conn().unwrap();
        store::meta_set(&conn, &refused, "0").unwrap();
        store::meta_set(&conn, &gone, "1").unwrap();
    }
    retitle(&folder, TARGET, "New", 2);
    assert_eq!(folder.pull().unwrap().relinked, 1);
    let meta = |key: &str| store::meta_get(&folder.core.conn().unwrap(), key).unwrap();
    assert_eq!(
        meta(&gone),
        None,
        "a refusal of a document the copy never held stayed"
    );
    assert_eq!(meta(&refused).as_deref(), Some("0"));
    let id = store::queued_writes(&folder.core.conn().unwrap())
        .unwrap()
        .into_iter()
        .find(|write| write.item_id.as_deref() == Some(HOST))
        .unwrap()
        .id;
    store::record_verdict(
        &folder.core.conn().unwrap(),
        &id,
        &store::Answered {
            verdict: crate::model::Verdict::Accepted,
            reason: None,
            answer: None,
            conflicted_copy_id: None,
        },
    )
    .unwrap();
    folder.pull().unwrap();
    assert_eq!(
        meta(&refused),
        None,
        "the refusal outlived the rewrite that landed"
    );
}

const OTHER: &str = "01a00000-0000-7000-8000-000000024374";

/// What is heard from elsewhere, a pull after each, once the person has deleted `Host.md`.
enum Heard<'a> {
    Title(&'a str),
    Body(&'a str),
    Namesake,
    LineAdded,
    LineRemoved,
    NamedByOther,
    LinksPending,
}

fn comes_back(body: &str, heard: &[Heard<'_>]) -> bool {
    let (dir, folder) = linked_folder_with(&[(HOST, "Host.md", body)]);
    let put = |id: &str, title: &str, body: &str, version: i64| {
        let conn = folder.core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let mut item = testing::note(id, title, body, "2026-01-01T00:00:00Z");
        item.version = version;
        testing::put_event_item(&conn, &item, None, &catalog).unwrap();
    };
    let edge = |id: &str, from: &str, to: &str| {
        let edge = testing::wire_edge(id, from, to, LINK_EDGE);
        store::put_server_edge(&folder.core.conn().unwrap(), &edge).unwrap();
    };
    put(OTHER, "Other", "", 1);
    if body.contains("[[Other]]") {
        edge("references-other", HOST, OTHER);
    }
    put(HOST, "Host", body, 2);
    folder.pull().unwrap();
    std::fs::remove_file(dir.path().join("Host.md")).unwrap();
    folder.scan().unwrap();
    for (version, heard) in (3..).zip(heard) {
        match heard {
            Heard::Title(title) => put(TARGET, title, "", version),
            Heard::Body(body) => put(HOST, "Host", body, version),
            Heard::Namesake => add_namesake(&folder),
            Heard::LineAdded => {
                edge("references-other", HOST, OTHER);
                put(HOST, "Host", body, version);
            }
            Heard::LinksPending => {
                let conn = folder.core.conn().unwrap();
                let pending = "UPDATE body_names SET state = 'pending' WHERE item_id = ?1";
                assert!(conn.execute(pending, [HOST]).unwrap() > 0);
            }
            Heard::NamedByOther => edge("other-references", OTHER, HOST),
            Heard::LineRemoved => {
                let conn = folder.core.conn().unwrap();
                store::delete_edge(&conn, &format!("references-{HOST}")).unwrap();
                drop(conn);
                put(HOST, "Host", body, version);
            }
        }
        folder.pull().unwrap();
    }
    let back = dir.path().join("Host.md").exists();
    if !back {
        past_the_grace(&folder, "Host.md");
        folder.scan().unwrap();
        assert_eq!(deletes_queued(&folder).len(), 1, "{body}");
    }
    back
}

/// folder-files/delete-unshown-change
#[test]
fn a_deleted_note_stays_deleted_when_only_the_names_of_its_links_changed() {
    use Heard::{Body, LinksPending, NamedByOther, Namesake, Title};
    let by_id = format!("See [[{TARGET}|Old]] and [[{TARGET}#Steps|the plan]].\n");
    for (body, heard) in [
        (
            BODY,
            &[
                Title("New"),
                Body("See [[New]], [[New|the plan]] and [[New#Steps]].\n\n`[[Old]]` stays.\n"),
            ][..],
        ),
        (
            "See [[Old]] and [[Other]].\n",
            &[
                Title("New"),
                Title("Newer"),
                Body("See [[New]] and [[Other]].\n"),
                Body("See [[Newer]] and [[Other]].\n"),
            ],
        ),
        (
            "See [[Old]] and [[Old#Steps|the plan]].\n",
            &[Namesake, Title("New"), Body(&by_id)],
        ),
        (
            "| h |\n| - |\n| [[Old\\|plan]] |\n",
            &[Title("New"), Body("| h |\n| - |\n| [[New\\|plan]] |\n")],
        ),
        (
            "See [[Old]] and [[Nowhere]].\n",
            &[Title("New"), Body("See [[New]] and [[Nowhere]].\n")],
        ),
        (
            "See [[Old]].\n",
            &[
                Title("New"),
                LinksPending,
                Title("Newer"),
                Body("See [[Newer]].\n"),
            ],
        ),
        ("A line above names it.\n", &[NamedByOther, Title("New")]),
    ] {
        assert!(!comes_back(body, heard), "{body}");
    }
}

/// folder-files/delete-remote-revives
#[test]
fn a_deleted_note_comes_back_when_more_than_the_names_of_its_links_changed() {
    use Heard::{Body, LineAdded, LineRemoved, Title};
    let two = "See [[Old]] and [[Other]].\n";
    for (body, heard) in [
        ("See [[Old]].\n", &[Body("See [[Old]]. More.\n")][..]),
        (
            "See [[Old]].\n",
            &[Title("New"), Body("See [[New]]. More.\n")],
        ),
        (
            "See [[Old]].\n",
            &[
                Body("See [[Old]]. More.\n"),
                Title("New"),
                Body("See [[New]]. More.\n"),
            ],
        ),
        (
            "See [[Old]].\n",
            &[
                Title("New"),
                Body("See [[New]].\n"),
                Body("See [[New]]. More.\n"),
            ],
        ),
        ("See [[Old]].\n", &[Body("See [[Other]].\n")]),
        ("See [[Old]].\n", &[Body("See [[Ghost]].\n")]),
        ("See [[Old]].\n", &[Title("New"), Body("See [[Ghost]].\n")]),
        (two, &[Body("See [[Other]] and [[Old]].\n")]),
        (two, &[Body("See [[Other]] and [[Other]].\n")]),
        (two, &[Title("New"), Body("See [[Other]] and [[New]].\n")]),
        (
            "See [[Old]] and [[Nowhere]].\n",
            &[Title("New"), Body("See [[New]] and [[New]].\n")],
        ),
        (
            "See [[Old|plan]].\n",
            &[Title("New"), Body("See [[New|the plan]].\n")],
        ),
        (
            "See [[Old]].\n",
            &[Title("New"), Body("See [[New]] [[Other]].\n")],
        ),
        (two, &[Title("New"), Body("See [[New]] and .\n")]),
        ("Lines.\n", &[Title("New"), LineAdded]),
        ("Lines.\n", &[LineRemoved]),
    ] {
        assert!(comes_back(body, heard), "{body}");
    }
}
