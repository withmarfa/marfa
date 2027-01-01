use super::test_support::{
    ScannedDir, changed_elsewhere, commits_during, landed, queued_edge_writes, scanned_folder_with,
    trashed_elsewhere,
};
use super::*;
use crate::scripted::{Scripted, refusal};

pub(super) fn online_folder(lookup: Answer) -> (ScannedDir, Folder, Scripted) {
    online_folder_with(serde_json::json!({ "query": {} }), lookup)
}

fn online_folder_with(settings: Value, lookup: Answer) -> (ScannedDir, Folder, Scripted) {
    let (dir, folder) = scanned_folder_with(settings, None);
    {
        use crate::store::{self, meta_set};
        let conn = folder.core.conn().unwrap();
        meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
        meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
        meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
        meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
        meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
    }
    drop(folder);
    let server = Scripted::start();
    server.on("/items/titles", vec![lookup]);
    let folder = Folder::open(
        dir.path(),
        Some(crate::Server {
            url: server.url(),
            key: "fixture".into(),
        }),
    )
    .unwrap();
    (dir, folder, server)
}

pub(super) type Answer = crate::scripted::Answer;

pub(super) fn nothing_found() -> Answer {
    Answer::Titled { found: Vec::new() }
}

fn flags(report: &ScanReport) -> Vec<(&str, &str, &str)> {
    report
        .flagged
        .iter()
        .map(|flagged| (flagged.path.as_str(), flagged.flag, flagged.reason.as_str()))
        .collect()
}

fn item_at(folder: &Folder, path: &str) -> String {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap_or_else(|| panic!("{path} has no item"))
        .item_id
}

fn edges_of(folder: &Folder, from: &str, edge_type: &str) -> Vec<String> {
    folder
        .core
        .edges_from(from)
        .unwrap()
        .into_iter()
        .filter(|edge| edge.edge_type == edge_type)
        .map(|edge| edge.to_id)
        .collect()
}

pub(super) fn held(folder: &Folder, path: &str) -> Option<String> {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .and_then(|bound| bound.held)
        .map(|hold| hold.to_string())
}

fn lookups(server: &Scripted) -> usize {
    server.seen("/items/titles").len()
}

#[test]
fn a_link_written_before_its_target_resolves_once_the_target_is_made() {
    let (dir, folder, server) = online_folder(nothing_found());
    std::fs::write(dir.path().join("A.md"), "See [[B]].\n").unwrap();
    let first = folder.scan().unwrap();
    assert_eq!(first.created, 1, "{first:?}");
    let flagged = flags(&first);
    assert_eq!(flagged.len(), 1, "{first:?}");
    assert_eq!((flagged[0].0, flagged[0].1), ("A.md", "edges"), "{first:?}");
    assert!(flagged[0].2.contains("matches no item"), "{first:?}");

    let asked = lookups(&server);
    for _ in 0..3 {
        folder.scan().unwrap();
        assert!(held(&folder, "A.md").is_some_and(|held| held.contains("matches no item")));
    }
    assert_eq!(lookups(&server), asked, "a quiet folder asked again");

    std::fs::write(
        dir.path().join("B.md"),
        "---\nchild-of: \"[[A]]\"\n---\nB\n",
    )
    .unwrap();
    let second = folder.scan().unwrap();
    assert_eq!(second.created, 1, "{second:?}");
    assert!(second.flagged.is_empty(), "{second:?}");
    let (a, b) = (item_at(&folder, "A.md"), item_at(&folder, "B.md"));
    assert_eq!(edges_of(&folder, &a, LINK_EDGE), std::slice::from_ref(&b));
    assert_eq!(edges_of(&folder, &a, crate::filter::PARENT_OF), [b]);
    assert_eq!(held(&folder, "A.md"), None);

    let asked = lookups(&server);
    let after = folder.scan().unwrap();
    assert!(after.flagged.is_empty(), "{after:?}");
    assert_eq!(lookups(&server), asked);
}

#[test]
fn two_new_documents_that_link_each_other_are_both_made_and_linked() {
    let (dir, folder, _server) = online_folder(nothing_found());
    std::fs::write(dir.path().join("A.md"), "See [[B]].\n").unwrap();
    std::fs::write(
        dir.path().join("B.md"),
        "---\nchild-of: \"[[A]]\"\n---\nB\n",
    )
    .unwrap();
    let report = folder.scan().unwrap();
    assert_eq!(report.created, 2, "{report:?}");
    assert!(report.flagged.is_empty(), "{report:?}");
    let (a, b) = (item_at(&folder, "A.md"), item_at(&folder, "B.md"));
    assert_eq!(edges_of(&folder, &a, LINK_EDGE), std::slice::from_ref(&b));
    assert_eq!(edges_of(&folder, &a, crate::filter::PARENT_OF), [b]);
}

#[test]
fn a_name_two_items_have_stays_held_until_one_goes_to_the_bin() {
    const ELSEWHERE: &str = "01a00000-0000-7000-8000-0000000023a1";
    let (dir, folder, server) = online_folder(nothing_found());
    crate::store::put_server_item(
        &folder.core.conn().unwrap(),
        &crate::store::testing::note(ELSEWHERE, "Same", "", "2026-01-01T00:00:00Z"),
        None,
        &marfa_rules::catalog::Catalog::empty(),
    )
    .unwrap();
    std::fs::write(dir.path().join("Same.md"), "same\n").unwrap();
    std::fs::write(dir.path().join("A.md"), "See [[Same]].\n").unwrap();
    let first = folder.scan().unwrap();
    assert_eq!(first.created, 2, "{first:?}");
    let flagged = flags(&first);
    assert_eq!(flagged.len(), 1, "{first:?}");
    assert!(flagged[0].2.contains("more than one item"), "{first:?}");
    let a = item_at(&folder, "A.md");
    assert_eq!(edges_of(&folder, &a, LINK_EDGE), Vec::<String>::new());

    assert_eq!(lookups(&server), 0, "an ambiguous name was asked");
    std::fs::write(dir.path().join("C.md"), "C\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    assert_eq!(lookups(&server), 0, "an ambiguous name was asked");
    assert!(held(&folder, "A.md").is_some_and(|held| held.contains("more than one item")));
    assert_eq!(edges_of(&folder, &a, LINK_EDGE), Vec::<String>::new());

    folder.core.delete_item(ELSEWHERE).unwrap();
    folder.scan().unwrap();
    assert_eq!(held(&folder, "A.md"), None);
    assert_eq!(
        edges_of(&folder, &a, LINK_EDGE),
        [item_at(&folder, "Same.md")]
    );
}

#[test]
fn a_name_the_server_refused_to_look_up_is_not_asked_again_while_the_file_is_unchanged() {
    let (dir, folder, server) = online_folder(refusal(403, "forbidden"));
    std::fs::write(dir.path().join("A.md"), "See [[B]].\n").unwrap();
    let first = folder.scan().unwrap();
    let flagged = flags(&first);
    assert_eq!(flagged.len(), 1, "{first:?}");
    assert!(flagged[0].2.contains("could not be looked up"), "{first:?}");
    let asked = lookups(&server);
    assert!(asked > 0);

    // The witness that the copy changed: a new note is made, and its own name is no lookup the held file makes.
    std::fs::write(dir.path().join("C.md"), "C\n").unwrap();
    let next = folder.scan().unwrap();
    assert_eq!(next.created, 1, "{next:?}");
    assert!(held(&folder, "A.md").is_some_and(|held| held.contains("could not be looked up")));
    assert_eq!(lookups(&server), asked, "a refused lookup was asked again");
}

#[test]
fn names_a_lookup_refused_as_a_whole_carried_wait_and_resolve_at_the_next_scan_unedited() {
    for (status, code, said, shown) in [
        (404, "not_found", "no title lookup", "not found"),
        (
            403,
            "type_not_permitted",
            "several names",
            "type_not_permitted",
        ),
    ] {
        let (dir, folder, server) = online_folder(refusal(status, code));
        std::fs::write(dir.path().join("B.md"), "B\n").unwrap();
        std::fs::write(dir.path().join("A.md"), "See [[B]] and [[C]].\n").unwrap();
        let first = folder.scan().unwrap();
        assert_eq!(first.created, 2, "{first:?}");
        let flagged = flags(&first);
        assert_eq!(flagged.len(), 1, "{first:?}");
        assert_eq!((flagged[0].0, flagged[0].1), ("A.md", "edges"), "{first:?}");
        assert!(
            flagged[0]
                .2
                .contains("[[B]] in its body is looked up once the server can be asked")
                && !flagged[0].2.contains("could not be looked up"),
            "{first:?}"
        );
        assert!(
            first
                .lookup_refused
                .as_deref()
                .is_some_and(|why| why.contains(said) && why.contains(shown)),
            "{first:?}"
        );
        assert_eq!(lookups(&server), 1, "{status}");

        server.on("/items/titles", vec![nothing_found()]);
        let second = folder.scan().unwrap();
        assert_eq!(second.lookup_refused, None, "{second:?}");
        assert!(
            lookups(&server) > 1,
            "{status}: the names were not asked again"
        );
        let (a, b) = (item_at(&folder, "A.md"), item_at(&folder, "B.md"));
        assert_eq!(edges_of(&folder, &a, LINK_EDGE), [b], "{status}");
        let still = held(&folder, "A.md").unwrap();
        assert!(
            still.contains("[[C]] in its body matches no item") && !still.contains("[[B]]"),
            "{still}"
        );
    }
}

#[test]
fn a_lookup_of_one_name_a_server_has_no_route_for_is_a_refusal_of_the_call_not_of_the_name() {
    for (status, code) in [(404, "not_found"), (405, "method_not_allowed")] {
        let (dir, folder, server) = online_folder(refusal(status, code));
        std::fs::write(dir.path().join("A.md"), "See [[B]].\n").unwrap();
        let first = folder.scan().unwrap();
        let flagged = flags(&first);
        assert_eq!(flagged.len(), 1, "{status}: {first:?}");
        assert!(
            flagged[0]
                .2
                .contains("[[B]] in its body is looked up once the server can be asked")
                && !flagged[0].2.contains("could not be looked up"),
            "{status}: the name was refused, not left waiting: {first:?}"
        );
        assert!(
            first
                .lookup_refused
                .as_deref()
                .is_some_and(|why| why.contains("no title lookup")),
            "{status}: {first:?}"
        );
        assert_eq!(lookups(&server), 1, "{status}");
        assert!(!first.lookup_answered, "{status}: {first:?}");

        server.on("/items/titles", vec![nothing_found()]);
        let second = folder.scan().unwrap();
        assert_eq!(second.lookup_refused, None, "{status}: {second:?}");
        assert!(second.lookup_answered, "{status}: {second:?}");
        assert!(
            lookups(&server) > 1,
            "{status}: the name was not asked again"
        );
        assert!(
            held(&folder, "A.md")
                .is_some_and(|held| held.contains("[[B]] in its body matches no item")),
            "{status}: the name was not looked up again"
        );
    }
    // The witness: a refusal of one name that is no missing route is said of that name, and is not the call's.
    let (dir, folder, _server) = online_folder(refusal(403, "forbidden"));
    std::fs::write(dir.path().join("A.md"), "See [[B]].\n").unwrap();
    let first = folder.scan().unwrap();
    assert!(
        flags(&first)[0].2.contains("could not be looked up"),
        "{first:?}"
    );
    assert_eq!(first.lookup_refused, None, "{first:?}");
}

fn set_rejudge(folder: &Folder, path: &str, rejudge: Option<state::Rejudge>) {
    let conn = folder.core.conn().unwrap();
    let mut bound = state::bound_at(&conn, path).unwrap().unwrap();
    bound.writes.rejudge = rejudge;
    state::bind(&conn, &bound).unwrap();
}

#[test]
fn a_hold_from_a_store_that_never_recorded_when_to_judge_it_again_is_judged_again() {
    let (dir, folder, _server) = online_folder(nothing_found());
    std::fs::write(dir.path().join("A.md"), "See [[B]].\n").unwrap();
    folder.scan().unwrap();
    assert!(held(&folder, "A.md").is_some_and(|held| held.contains("matches no item")));
    let a = item_at(&folder, "A.md");

    // The witness: held for nothing a change to the copy can fix, the file is not judged again, even once its target exists.
    set_rejudge(&folder, "A.md", Some(state::Rejudge::FileChanged));
    std::fs::write(dir.path().join("B.md"), "B\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    assert!(held(&folder, "A.md").is_some());
    assert_eq!(edges_of(&folder, &a, LINK_EDGE), Vec::<String>::new());

    set_rejudge(&folder, "A.md", None);
    let report = folder.scan().unwrap();
    assert!(report.flagged.is_empty(), "{report:?}");
    assert_eq!(held(&folder, "A.md"), None);
    assert_eq!(edges_of(&folder, &a, LINK_EDGE), [item_at(&folder, "B.md")]);
}

#[test]
fn a_scan_queues_all_the_edges_of_a_file_in_one_transaction() {
    let (dir, folder, _server) = online_folder(nothing_found());
    let targets = ["B", "C", "D", "E", "F", "G"];
    for name in ["A", "H"].into_iter().chain(targets) {
        std::fs::write(dir.path().join(format!("{name}.md")), format!("{name}\n")).unwrap();
    }
    assert_eq!(folder.scan().unwrap().created, 8);

    let linking = |note: &str, names: &[&str]| {
        let links: Vec<String> = names.iter().map(|name| format!("[[{name}]]")).collect();
        std::fs::write(dir.path().join(note), format!("{}\n", links.join(" "))).unwrap();
    };
    linking("H.md", &["B"]);
    let one = commits_during(&folder, || {
        let report = folder.scan().unwrap();
        assert!(report.flagged.is_empty(), "{report:?}");
    });
    linking("A.md", &targets);
    let six = commits_during(&folder, || {
        let report = folder.scan().unwrap();
        assert!(report.flagged.is_empty(), "{report:?}");
    });
    let a = item_at(&folder, "A.md");
    assert_eq!(
        edges_of(&folder, &a, LINK_EDGE).len(),
        targets.len(),
        "the witness: the six links were queued"
    );
    assert_eq!(
        six, one,
        "a file with six new links committed {six} transactions and one with a single link {one}"
    );
}

const FIRST: &str = "01a1011a-4902-76cf-a4a9-88e99c038c8d";
const SECOND: &str = "01a1011a-4902-76cf-a4a9-88e99c038c8e";
const OTHER_INSTANCE: &str = "00000000-0000-7000-8000-000000000001";

fn item_asked(server: &Scripted, id: &str) -> usize {
    server.seen(&format!("/items/{id}")).len()
}

fn folder_asking_by_id(settings: Value) -> (ScannedDir, Folder, Scripted) {
    let (dir, folder, server) = online_folder_with(settings, nothing_found());
    for id in [FIRST, SECOND] {
        server.on(&format!("/items/{id}"), vec![refusal(404, "not_found")]);
    }
    server.on("/", vec![crate::scripted::root(crate::scripted::INSTANCE)]);
    (dir, folder, server)
}

fn replaced(server: &Scripted) {
    server.on("/", vec![crate::scripted::root(OTHER_INSTANCE)]);
}

#[test]
fn a_scan_that_finds_another_instance_at_a_link_by_id_ends_copy_expired_and_sends_no_id() {
    let (dir, folder, server) = folder_asking_by_id(serde_json::json!({ "query": {} }));
    std::fs::write(dir.path().join("A.md"), format!("See [[{FIRST}]].\n")).unwrap();
    let first = folder.scan().unwrap();
    assert_eq!(first.created, 1, "{first:?}");
    assert_eq!(item_asked(&server, FIRST), 1, "the witness asked nothing");

    replaced(&server);
    std::fs::write(dir.path().join("B.md"), format!("See [[{SECOND}]].\n")).unwrap();
    let error = folder.scan().unwrap_err();
    assert_eq!(error.code(), "copy_expired", "{error:?}");
    assert_eq!(
        item_asked(&server, SECOND),
        0,
        "an id reached the other instance"
    );
    assert!(crate::reach::expired(&folder.core.conn().unwrap()).unwrap());
}

#[test]
fn a_scan_that_holds_a_file_outside_the_query_ends_copy_expired_where_its_link_finds_another_instance()
 {
    let settings = serde_json::json!({ "query": { "state": ["active"] }, "outside_query": "hold" });
    let (dir, folder, server) = folder_asking_by_id(settings);
    let file = |id: &str| format!("---\nstate: archived\nchild-of: \"[[{id}]]\"\n---\nbody\n");
    std::fs::write(dir.path().join("A.md"), file(FIRST)).unwrap();
    let held = folder.scan().unwrap();
    assert_eq!((held.created, held.held_outside), (0, 1), "{held:?}");
    assert!(item_asked(&server, FIRST) > 0, "the witness asked nothing");

    replaced(&server);
    std::fs::write(dir.path().join("B.md"), file(SECOND)).unwrap();
    let error = folder.scan().unwrap_err();
    assert_eq!(error.code(), "copy_expired", "{error:?}");
    assert_eq!(
        item_asked(&server, SECOND),
        0,
        "an id reached the other instance"
    );
}

#[test]
fn a_change_elsewhere_reaches_a_file_only_a_body_link_flags() {
    for (text, arrives) in [
        ("See [[Nobody]].\n", true),
        ("---\nchild-of: \"[[Real]]\"\n---\nSee [[Nobody]].\n", true),
        ("---\nchild-of: \"[[Nobody]]\"\n---\nSee this.\n", false),
        (
            "---\nchild-of: [\"[[Real]]\", \"[[Nobody]]\"]\n---\nSee [[Nobody]].\n",
            false,
        ),
    ] {
        let (dir, folder, _server) = online_folder(nothing_found());
        std::fs::write(dir.path().join("Real.md"), "real\n").unwrap();
        std::fs::write(dir.path().join("A.md"), text).unwrap();
        folder.scan().unwrap();
        let item = landed(&folder, "A.md");
        landed(&folder, "Real.md");
        let status = || {
            let status = folder.status().unwrap();
            let file = status.files.into_iter().find(|file| file.path == "A.md");
            let file = file.unwrap();
            (file.status, file.flag, file.reason.unwrap_or_default())
        };
        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        let said = if arrives { "in_step" } else { "held" };
        let (before, flag, reason) = status();
        assert_eq!((before, flag), (said, Some("edges")), "{text}");
        assert!(reason.contains("[[Nobody]]"), "{text}: {reason}");

        changed_elsewhere(&folder, &item, "Changed, see [[Nobody]].\n");
        folder.pull().unwrap();
        let found = std::fs::read_to_string(dir.path().join("A.md")).unwrap();
        assert_eq!(found.contains("Changed"), arrives, "{text}: {found}");
        assert_eq!(found.contains("child-of"), text.contains("child-of"));

        for _ in 0..2 {
            let (after, flag, reason) = status();
            assert_eq!((after, flag), (said, Some("edges")), "{text}");
            assert!(reason.contains("[[Nobody]]"), "{text}: {reason}");
            folder.scan().unwrap();
        }
        if arrives {
            let known = || {
                let bound = state::bound_at(&folder.core.conn().unwrap(), "A.md");
                let bases = bound.unwrap().unwrap().bases;
                bases.last_known().unwrap().version
            };
            assert_eq!(known(), 2, "{text}");
            changed_elsewhere(&folder, &item, "Changed, see [[Nobody]].\n");
            folder.pull().unwrap();
            assert_eq!(known(), 3, "{text}");

            changed_elsewhere(&folder, &item, "No link.\n");
            folder.pull().unwrap();
            assert_eq!(status(), ("in_step", None, String::new()), "{text}");
        }
    }
}

#[test]
fn a_link_or_line_taken_out_holds_its_note_until_every_link_names_an_item() {
    for (text, shown) in [
        ("See [[Real]] and [[Nobody]].\n", "[[Real]] and "),
        (
            "---\nreferences: \"[[Real]]\"\n---\nSee [[Nobody]].\n",
            "references: \"[[Real]]\"\n",
        ),
    ] {
        let (dir, folder, _server) = online_folder(nothing_found());
        std::fs::write(dir.path().join("Real.md"), "real\n").unwrap();
        std::fs::write(dir.path().join("A.md"), text).unwrap();
        folder.scan().unwrap();
        let item = landed(&folder, "A.md");
        landed(&folder, "Real.md");
        let edge = folder.core.edges_from(&item).unwrap();
        let edge = edge.into_iter().find(|edge| edge.edge_type == LINK_EDGE);
        let edge = edge.unwrap().id;
        let answered = || {
            let conn = folder.core.conn().unwrap();
            conn.execute("DELETE FROM queue", []).unwrap();
            let mut bound = state::bound_at(&conn, "A.md").unwrap().unwrap();
            bound.writes.queued.clear();
            state::bind(&conn, &bound).unwrap();
        };
        answered();
        folder.pull().unwrap();
        let written = std::fs::read_to_string(dir.path().join("A.md")).unwrap();
        assert!(written.contains("marfa_version: 1"), "{written}");
        let own = written.replace(shown, "");
        std::fs::write(dir.path().join("A.md"), &own).unwrap();
        folder.scan().unwrap();
        landed(&folder, "A.md");
        answered();

        changed_elsewhere(&folder, &item, "See [[Nobody]]. More.\n");
        for _ in 0..2 {
            folder.pull().unwrap();
            let found = std::fs::read_to_string(dir.path().join("A.md")).unwrap();
            assert_eq!(found, own, "{text}");
            assert_eq!(queued_edge_writes(&folder), [], "{text}");
            let status = folder.status().unwrap();
            let file = status.files.into_iter().find(|file| file.path == "A.md");
            let file = file.unwrap();
            assert_eq!((file.status, file.flag), ("held", Some("edges")), "{text}");
            let reason = file.reason.unwrap();
            assert!(
                reason.contains("[[Nobody]]") && reason.contains("“Real” was taken out"),
                "{text}: {reason}"
            );
            folder.scan().unwrap();
        }

        std::fs::write(dir.path().join("Nobody.md"), "somebody\n").unwrap();
        folder.scan().unwrap();
        let writes = queued_edge_writes(&folder);
        assert!(
            writes
                .iter()
                .any(|write| write.0 == "delete" && write.1 == edge),
            "{text}: {writes:?}"
        );
    }
}

// A.md, flagged for its link to no item, and Real.md, both as a pull wrote them.
fn pulled_beside_a_flagged_link() -> (ScannedDir, Folder, Scripted, [String; 2]) {
    let (dir, folder, server) = online_folder(nothing_found());
    std::fs::write(dir.path().join("Real.md"), "real\n").unwrap();
    std::fs::write(dir.path().join("A.md"), "See [[Real]] and [[Nobody]].\n").unwrap();
    folder.scan().unwrap();
    let items = ["A.md", "Real.md"].map(|path| landed(&folder, path));
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    changed_elsewhere(&folder, &items[0], "Now [[Real]] and [[Nobody]].\n");
    changed_elsewhere(&folder, &items[1], "Now real.\n");
    folder.pull().unwrap();
    for path in ["A.md", "Real.md"] {
        let written = std::fs::read_to_string(dir.path().join(path)).unwrap();
        assert!(written.contains("Now "), "the witness: {written}");
    }
    assert!(held(&folder, "A.md").is_some(), "the witness: no flag");
    (dir, folder, server, items)
}

#[test]
fn a_flagged_file_goes_with_its_item_to_the_bin_unless_an_edit_of_it_is_unsent() {
    for (edited, scanned) in [(false, false), (true, false), (true, true)] {
        let (dir, folder, _server, [item, _]) = pulled_beside_a_flagged_link();
        let file = dir.path().join("A.md");
        let mut text = std::fs::read_to_string(&file).unwrap();
        if edited {
            text.push_str("mine\n");
            std::fs::write(&file, &text).unwrap();
        }
        if scanned {
            folder.scan().unwrap();
        }
        trashed_elsewhere(&folder, &item);
        folder.pull().unwrap();
        let left = std::fs::read_to_string(&file).ok();
        assert_eq!(left, edited.then_some(text), "{edited} {scanned}");
    }
}

#[test]
fn a_held_files_status_says_that_an_item_it_links_to_is_in_the_bin() {
    let (dir, folder, _server, [_, real]) = pulled_beside_a_flagged_link();
    let file = dir.path().join("A.md");
    let text = std::fs::read_to_string(&file).unwrap() + "mine\n";
    std::fs::write(&file, &text).unwrap();
    folder.scan().unwrap();
    trashed_elsewhere(&folder, &real);
    folder.pull().unwrap();
    assert!(!dir.path().join("Real.md").exists(), "the witness");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    let status = folder.status().unwrap();
    let file = status.files.into_iter().find(|file| file.path == "A.md");
    let file = file.unwrap();
    assert_eq!((file.status, file.flag), ("held", Some("edges")));
    let reason = file.reason.unwrap();
    assert!(
        reason.contains("“Real”, which it links to, is in the bin")
            && !reason.contains("was taken out"),
        "{reason}"
    );
}
