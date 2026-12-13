use rusqlite::Connection;

use super::{Hold, state};

const BASE_UNPROVEN: &str = "Marfa can't tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches";
const BASE_GONE: &str = "the version it was edited from is no longer on the server";
const NOT_UTF8: &str = "it is not UTF-8 text; saved as UTF-8, it is sent";
const HOLDS_NUL: &str = "it holds a NUL byte, as UTF-16 text does, so it is not read as text; saved as UTF-8 with no NUL, it is sent";
const LOCAL: &str = "refused: local item validation: ";

struct Kept {
    held: String,
    hold: Hold,
    flag: &'static str,
    reason: String,
}

fn kept(held: &str, hold: Hold, flag: &'static str, reason: &str) -> Kept {
    Kept {
        held: held.into(),
        hold,
        flag,
        reason: reason.into(),
    }
}

// What schema 24 kept for each hold, and the flag and reason `folders status` showed for it.
fn every_kind() -> Vec<Kept> {
    let invalid = "validation (invalid_properties): its properties name a reserved field";
    let over = "3 MB, over the 2 MB a write may be";
    let removing = "validation (item_being_removed): a trash or a purge holds the item it names";
    vec![
        kept(
            "refused: status is written only through its own operation, never as a document",
            Hold::Refused(
                "status is written only through its own operation, never as a document".into(),
            ),
            "refused",
            "status is written only through its own operation, never as a document",
        ),
        kept(
            &format!("{LOCAL}{invalid}"),
            Hold::RefusedLocally(invalid.into()),
            "refused",
            &format!("local item validation: {invalid}"),
        ),
        kept(
            &format!("{LOCAL}validation (over_request_limit): This write is {over}"),
            Hold::OverLimit(over.into()),
            "refused",
            &format!("This file is {over}"),
        ),
        kept(
            &format!("unproven: {BASE_UNPROVEN}"),
            Hold::BaseUnproven,
            "unproven",
            BASE_UNPROVEN,
        ),
        kept(
            &format!("judging: {BASE_GONE}"),
            Hold::BaseGone,
            "judging",
            BASE_GONE,
        ),
        kept(
            "unproven: the conflicted copy asked for it was withdrawn",
            Hold::CopyWithdrawn,
            "unproven",
            "the conflicted copy asked for it was withdrawn",
        ),
        kept(
            "unproven: it holds the text of a conflicted copy another file here is bound to",
            Hold::SameAsCopy,
            "unproven",
            "it holds the text of a conflicted copy another file here is bound to",
        ),
        kept(
            &format!("unproven: {invalid}"),
            Hold::CopyRefused(invalid.into()),
            "unproven",
            invalid,
        ),
        kept(
            &format!("unreadable: {NOT_UTF8}"),
            Hold::NotUtf8,
            "encoding",
            NOT_UTF8,
        ),
        kept(
            &format!("unreadable: {HOLDS_NUL}"),
            Hold::HoldsNul,
            "encoding",
            HOLDS_NUL,
        ),
        kept(
            "unreadable: its frontmatter is not YAML",
            Hold::Unreadable("its frontmatter is not YAML".into()),
            "unreadable",
            "its frontmatter is not YAML",
        ),
        kept(
            "edges: [[Gone]] in its body matches no item",
            Hold::Edges("[[Gone]] in its body matches no item".into()),
            "edges",
            "[[Gone]] in its body matches no item",
        ),
        kept(
            "edges, waiting: [[Far]] in its body is looked up once the server can be asked",
            Hold::EdgesWaiting(
                "[[Far]] in its body is looked up once the server can be asked".into(),
            ),
            "edges",
            "[[Far]] in its body is looked up once the server can be asked",
        ),
        kept(
            &format!("edges, waiting: {removing}"),
            Hold::EdgesRemoving(removing.into()),
            "waiting",
            removing,
        ),
    ]
}

fn bind_rows(path: &std::path::Path, paths: impl IntoIterator<Item = String>) {
    let conn = crate::store::open(path).unwrap();
    for (at, path) in paths.into_iter().enumerate() {
        conn.execute(
            "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, seen_at)
             VALUES (?1, ?2, 'hash', '[]', '[]', '2026-01-01T00:00:00.000Z')",
            [path, format!("item-{at}")],
        )
        .unwrap();
    }
}

// Opens a store schema 24 left holding `held` at each path, which upgrades it.
fn upgraded(held: &[(String, String)]) -> (tempfile::TempDir, Connection) {
    upgraded_from(crate::store::testing::as_schema_24, held)
}

// Opens a store `as_schema` left holding `held` at each path, which upgrades it.
fn upgraded_from(
    as_schema: fn(&std::path::Path),
    held: &[(String, String)],
) -> (tempfile::TempDir, Connection) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    bind_rows(&path, held.iter().map(|(path, _)| path.clone()));
    as_schema(&path);
    {
        let conn = Connection::open(&path).unwrap();
        for (file, words) in held {
            conn.execute(
                "UPDATE folder_files SET held = ?2 WHERE path = ?1",
                [file, words],
            )
            .unwrap();
        }
    }
    let conn = crate::store::open(&path).unwrap();
    (dir, conn)
}

fn file(at: usize) -> String {
    format!("{at}.md")
}

#[test]
fn every_hold_schema_24_kept_takes_its_kind_and_shows_the_same_words() {
    let kinds = every_kind();
    let (_dir, conn) = upgraded(
        &kinds
            .iter()
            .enumerate()
            .map(|(at, kept)| (file(at), kept.held.clone()))
            .collect::<Vec<_>>(),
    );
    for (at, kept) in kinds.iter().enumerate() {
        let bound = state::bound_at(&conn, &file(at)).unwrap().unwrap();
        assert_eq!(bound.held.as_ref(), Some(&kept.hold), "{}", kept.held);
        assert_eq!(kept.hold.to_string(), kept.held, "the words beneath shows");
        assert_eq!(
            kept.hold.shown(),
            (kept.flag, kept.reason.clone()),
            "the flag and reason status shows for {}",
            kept.held
        );
    }
    let judged: Vec<String> = state::bound_judging(&conn)
        .unwrap()
        .into_iter()
        .map(|bound| bound.path)
        .collect();
    assert_eq!(judged, [file(3), file(4)], "only the base kinds are judged");
}

#[test]
fn a_hold_in_the_words_schema_21_kept_is_judged_after_the_upgrade() {
    let (_dir, conn) = upgraded(&[(file(0), "unproven: its base is unproven".into())]);
    let bound = state::bound_at(&conn, &file(0)).unwrap().unwrap();
    assert_eq!(bound.held, Some(Hold::BaseUnproven));
    assert_eq!(
        state::bound_judging(&conn).unwrap().len(),
        1,
        "the file is judged"
    );
}

#[test]
fn a_hold_kept_by_the_oldest_upgraded_schema_or_the_one_before_the_edge_record_takes_its_kind() {
    let words = "refused: validation (invalid_properties): a field is reserved";
    for as_schema in [
        crate::store::testing::as_schema_11 as fn(&std::path::Path),
        crate::store::testing::as_schema_21,
    ] {
        let (_dir, conn) = upgraded_from(
            as_schema,
            &[
                (file(0), "unproven: its base is unproven".into()),
                (file(1), words.into()),
            ],
        );
        assert_eq!(
            crate::store::version(&conn).unwrap(),
            crate::store::SCHEMA_VERSION
        );
        let held = |at| state::bound_at(&conn, &file(at)).unwrap().unwrap().held;
        assert_eq!(held(0), Some(Hold::BaseUnproven));
        assert_eq!(
            held(1),
            Some(Hold::Refused(
                "validation (invalid_properties): a field is reserved".into()
            ))
        );
        assert_eq!(state::bound_judging(&conn).unwrap().len(), 1);
    }
}

#[test]
fn words_no_kind_names_stay_held_as_refused_and_are_never_judged() {
    let words = "held in words no build of Marfa wrote";
    let (_dir, conn) = upgraded(&[(file(0), words.into())]);
    let bound = state::bound_at(&conn, &file(0)).unwrap().unwrap();
    let hold = bound.held.unwrap();
    assert_eq!(hold, Hold::Refused(words.into()));
    assert_eq!(hold.shown(), ("refused", words.into()));
    assert!(!hold.unproven());
    assert!(state::bound_judging(&conn).unwrap().is_empty());
    assert!(state::any_held_or_refused(&conn).unwrap(), "still held");
}

#[test]
fn judging_finds_a_held_file_by_its_kind_whatever_its_words() {
    let conn = crate::store::testing::conn();
    for (at, hold) in [
        Hold::BaseUnproven,
        Hold::CopyRefused(BASE_UNPROVEN.into()),
        Hold::BaseGone,
    ]
    .into_iter()
    .enumerate()
    {
        conn.execute(
            "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, seen_at)
             VALUES (?1, ?2, 'hash', '[]', '[]', '2026-01-01T00:00:00.000Z')",
            [file(at), format!("item-{at}")],
        )
        .unwrap();
        let mut held = state::bound_at(&conn, &file(at)).unwrap().unwrap();
        held.held = Some(hold);
        state::bind(&conn, &held).unwrap();
    }
    let judged: Vec<String> = state::bound_judging(&conn)
        .unwrap()
        .into_iter()
        .map(|bound| bound.path)
        .collect();
    // The witness: the copy refused in the words of an unproven base shows what a base kind shows.
    assert_eq!(
        Hold::CopyRefused(BASE_UNPROVEN.into()).to_string(),
        Hold::BaseUnproven.to_string()
    );
    assert_eq!(judged, [file(0), file(2)]);
}

#[test]
fn the_store_refuses_a_hold_of_no_kind_and_a_detail_its_kind_does_not_carry() {
    let conn = crate::store::testing::conn();
    let insert = |hold: &str, detail: Option<&str>| {
        conn.execute(
            "INSERT OR REPLACE INTO folder_files
               (path, item_id, content_hash, links, edge_lines, seen_at, hold, hold_detail)
             VALUES ('a.md', 'a', 'hash', '[]', '[]', '2026-01-01T00:00:00.000Z', ?1, ?2)",
            rusqlite::params![hold, detail],
        )
    };
    assert!(insert("refused", Some("why")).is_ok(), "the witness");
    assert!(insert("base_unproven", None).is_ok(), "the witness");
    assert!(insert("held", Some("why")).is_err());
    assert!(insert("refused", None).is_err());
    assert!(insert("base_unproven", Some("why")).is_err());
}

#[test]
fn only_the_over_limit_kind_is_over_the_limit_whatever_its_words() {
    use super::Flagged;
    let words = "3 MB, over the 2 MB a write may be";
    assert!(Flagged::of("a.md", &Hold::OverLimit(words.into())).over_limit);
    for hold in [
        Hold::Refused(format!("This file is {words}")),
        Hold::RefusedLocally(format!("This file is {words}")),
        Hold::CopyRefused(format!("This file is {words}")),
    ] {
        assert!(!Flagged::of("a.md", &hold).over_limit, "{hold:?}");
    }
}
