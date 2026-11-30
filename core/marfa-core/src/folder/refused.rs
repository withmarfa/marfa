//! A folder's store that another build of the core made. Where it holds no
//! write still to be sent and no answer the folder has yet to record, the
//! store holds three things: a copy of the server's rows, which a hydration fills
//! again; the folder's record of its files, in tables whose shape seldom
//! changes; and what the folder records of itself in the store's meta. So a
//! folder's writer replaces it with a store of this build's shape that keeps
//! the record and the meta, as a hydration does (`folder-setup/refused-store-replaced`).

use std::path::Path;
use std::sync::Arc;

use super::first;
use crate::directory::Directory;
use crate::lock::WriterLock;
use crate::{Core, CoreError, FolderStore, Result, Server, store};

/// Whether the meta key `key` is one the folder records of itself and no
/// hydration brings back: every key a folder sets starts `folder_`; the
/// server the store was filled from goes with them, so the new store is
/// filled from the same instance (`folder-setup/refused-store-kept`,
/// `folder-setup/refused-store-origin-kept`); and so does each purge remembered
/// of a pinned row, since no hydration brings a purged row back and only
/// that record tells the folder its file goes (`folder-setup/refused-store-purge-kept`).
/// What else a hydration keeps no folder needs: the source a credential was
/// learned to stamp, which is asked again; the file cache's budget, which
/// only a device's own store is given; and what each write in the queue,
/// which the replacement does not carry, needed.
fn carried(key: &str) -> bool {
    key.starts_with("folder_")
        || key.starts_with(store::PURGED_PIN)
        || key == store::META_SERVER_ORIGIN
        || key == store::META_INSTANCE_ID
}

/// Opens the folder's store in `state` under `lock`, refused with
/// `ReadingHandle` unless `lock` is the writer's. A store this build
/// refuses `wrong_schema` that holds nothing unsent and that this build can
/// carry is replaced first, and the reason it was refused is answered with
/// the store. `adding` replaces one that names no folder too, since the add
/// names it.
pub(super) fn opened(
    state: &Directory,
    label: &Path,
    server: Option<Server>,
    lock: Arc<WriterLock>,
    adding: bool,
) -> Result<(Core, Option<String>)> {
    // Before the open, which may replace the store.
    lock.refuse_unless_writer()?;
    let reason = match Core::open_claimed(state, label, server.clone(), Arc::clone(&lock)) {
        Ok(core) => return Ok((core, None)),
        Err(CoreError::WrongSchema {
            reason,
            unsent: Some(0),
            folder: Some(folder),
            ..
        }) if folder == FolderStore::Replaceable || (adding && folder == FolderStore::Unnamed) => {
            reason
        }
        Err(error) => return Err(error),
    };
    store::replace_folder_store(state, label, carried)?;
    let core = Core::open_claimed(state, label, server, lock)?;
    Ok((core, Some(reason)))
}

/// What a folder's store this build refuses to read says of the folder, read
/// from its meta, for a store the folder's writer upgrades or replaces on open.
pub(super) struct Recorded {
    /// The server the store was hydrated from.
    pub(super) origin: Option<String>,
    pub(super) first_sync_waiting: bool,
    pub(super) paused: bool,
}

pub(super) fn recorded(state: &Directory) -> Result<Recorded> {
    let vfs = crate::directory_vfs::DirectoryVfs::new(state.file())?;
    let mut held = store::refused_folder_meta(
        &vfs,
        &[
            store::META_SERVER_ORIGIN,
            first::META_FIRST_SYNC,
            super::paused::META_PAUSED,
        ],
    )?;
    Ok(Recorded {
        origin: held.remove(store::META_SERVER_ORIGIN),
        first_sync_waiting: held.contains_key(first::META_FIRST_SYNC),
        paused: held.contains_key(super::paused::META_PAUSED),
    })
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::super::{Folder, STATE_DIR, settings_file, state};
    use crate::{Core, CoreError, FolderStore, store};

    const FOLDER: &str = "01a00000-0000-7000-8000-000000000001";
    const ORIGIN: &str = "https://marfa.example";

    /// What the folder records of its files, in each table a replacement
    /// carries, and a list it keeps in its meta.
    const RECORD: &str = "
        INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, writes, seen_at)
          VALUES ('Note.md', 'note', 'h', '[]', '[]', '{\"save\":2,\"queued\":[],\"refused\":[]}', '2026-01-01T00:00:00Z');
        INSERT INTO folder_journal (path, item_id, missing_since, kept)
          VALUES ('Gone.md', 'gone', '2026-01-01T00:00:00Z', 'arriving');
        INSERT INTO folder_stats (path, stat) VALUES ('Note.md', '12:34');
        INSERT INTO pins (item_id) VALUES ('note'), ('gone');
        INSERT INTO meta (key, value) VALUES ('folder_paused_disk', '[\"Gone.md\"]');
    ";

    /// A folder whose store another build of the core made: a column this
    /// build does not make. `bound` names the folder in it, and `sql` runs
    /// on it before it is given the column.
    fn refused_folder(bound: bool, sql: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let state = dir.path().join(STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let path = state.join(store::FOLDER_STORE);
        let core = Core::open(&path, None).unwrap();
        store::meta_set(&core.conn().unwrap(), store::META_SERVER_ORIGIN, ORIGIN).unwrap();
        if bound {
            settings_file::bind(&core, FOLDER).unwrap();
        }
        drop(core);
        if bound {
            Folder::open(dir.path(), None)
                .unwrap()
                .wait_for_confirmation()
                .unwrap();
        }
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(sql).unwrap();
        conn.execute_batch("PRAGMA user_version = 0").unwrap();
        (dir, path)
    }

    fn read(path: &Path, sql: &str) -> Vec<String> {
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .unwrap();
        let mut statement = conn.prepare(sql).unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// Every row the folder records of its files, as text.
    fn recorded(path: &Path) -> Vec<String> {
        [
            "SELECT path || ' ' || item_id || ' ' || writes FROM folder_files",
            "SELECT path || ' ' || item_id || ' ' || kept FROM folder_journal",
            "SELECT path || ' ' || stat FROM folder_stats",
            "SELECT item_id FROM pins ORDER BY item_id",
            "SELECT value FROM meta WHERE key = 'folder_paused_disk'",
        ]
        .into_iter()
        .flat_map(|sql| read(path, sql))
        .collect()
    }

    fn left_refused(path: &Path) -> bool {
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap()
            == 0
    }

    fn made_left(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir.join(STATE_DIR))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(store::FOLDER_STORE_MADE))
            .collect()
    }

    #[test]
    fn a_folder_store_holding_nothing_unsent_is_replaced_keeping_what_the_folder_records() {
        let (dir, path) = refused_folder(true, RECORD);
        let record = recorded(&path);
        assert_eq!(record.len(), 6, "{record:?}");
        // The witness: this build refuses the store as it is.
        assert!(matches!(
            Core::open(&path, None),
            Err(CoreError::WrongSchema {
                unsent: Some(0),
                ..
            })
        ));

        let folder = Folder::open(dir.path(), None).unwrap();
        assert!(
            folder
                .replaced_store()
                .is_some_and(|reason| reason.contains("schema version 0")),
            "{:?}",
            folder.replaced_store()
        );
        assert_eq!(folder.folder_id(), FOLDER);
        assert!(
            folder.awaiting_confirmation().unwrap(),
            "the first sync's wait was dropped"
        );
        assert_eq!(
            store::meta_get(&folder.core().conn().unwrap(), store::META_SERVER_ORIGIN).unwrap(),
            Some(ORIGIN.to_string())
        );
        drop(folder);
        assert!(
            !left_refused(&path),
            "the store another build made was kept"
        );
        assert_eq!(recorded(&path), record, "the folder's record was not kept");
        assert!(made_left(dir.path()).is_empty());
        assert!(
            Folder::open(dir.path(), None)
                .unwrap()
                .replaced_store()
                .is_none(),
            "a store this build made was replaced"
        );
    }

    /// `folder_journal` with this build's columns under a check that allows
    /// no `carried`.
    const JOURNAL_OLDER_CHECK: &str = "
        DROP TABLE folder_journal;
        CREATE TABLE folder_journal (
          path TEXT NOT NULL,
          item_id TEXT NOT NULL,
          missing_since TEXT NOT NULL,
          kept TEXT CHECK (kept IN ('arriving', 'unsure')),
          reason TEXT,
          identity TEXT,
          content_hash TEXT,
          waits_on TEXT,
          PRIMARY KEY (path, item_id)
        ) WITHOUT ROWID;
    ";

    #[test]
    fn a_folder_store_whose_record_differs_only_in_its_checks_is_replaced_keeping_it() {
        let (dir, path) = refused_folder(
            true,
            &format!(
                "{JOURNAL_OLDER_CHECK} {RECORD}
                 INSERT INTO folder_journal (path, item_id, missing_since, kept, reason)
                   VALUES ('Unsure.md', 'unsure', '2026-01-01T00:00:00Z', 'unsure', 'offline');"
            ),
        );
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version = 10")
            .unwrap();
        let journal = "SELECT path || ' ' || item_id || ' ' || kept || ' ' || ifnull(reason, '') FROM folder_journal";
        let record = read(&path, journal);
        assert_eq!(record.len(), 2, "{record:?}");

        let folder = Folder::open(dir.path(), None).unwrap();
        assert!(folder.replaced_store().is_some());
        drop(folder);
        assert!(!left_refused(&path));
        assert_eq!(read(&path, journal), record, "the journal was not kept");
        assert!(
            Folder::open(dir.path(), None)
                .unwrap()
                .replaced_store()
                .is_none()
        );
    }

    #[test]
    fn a_folder_store_whose_rows_break_a_check_of_this_build_is_left_alone() {
        let (dir, path) = refused_folder(
            true,
            &format!(
                "{RECORD} DROP TABLE folder_journal;
                 CREATE TABLE folder_journal (
                   path TEXT NOT NULL,
                   item_id TEXT NOT NULL,
                   missing_since TEXT NOT NULL,
                   kept TEXT,
                   reason TEXT,
                   identity TEXT,
                   content_hash TEXT,
                   waits_on TEXT,
                   PRIMARY KEY (path, item_id)
                 ) WITHOUT ROWID;
                 INSERT INTO folder_journal (path, item_id, missing_since, kept)
                   VALUES ('Gone.md', 'gone', '2026-01-01T00:00:00Z', 'since_build');"
            ),
        );
        let failed = Folder::open(dir.path(), None).err().unwrap();
        assert!(
            matches!(&failed, CoreError::Store(reason) if reason.contains("cannot be replaced")),
            "{failed:?}"
        );
        assert!(left_refused(&path));
        assert_eq!(
            read(&path, "SELECT path || ' ' || kept FROM folder_journal"),
            ["Gone.md since_build"]
        );
        assert!(
            made_left(dir.path()).is_empty(),
            "{:?}",
            made_left(dir.path())
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_folder_store_that_cannot_be_made_leaves_the_refused_one_where_it_was() {
        let (dir, path) = refused_folder(true, RECORD);
        let failed = {
            let _fault = crate::fault::fail_on_this_thread("replace-refused-make");
            Folder::open(dir.path(), None)
        };
        assert!(
            matches!(&failed, Err(CoreError::Store(reason)) if reason.contains("cannot be replaced")),
            "{:?}",
            failed.err()
        );
        assert!(
            left_refused(&path),
            "the refused store was not left where it was"
        );
        assert!(
            made_left(dir.path()).is_empty(),
            "{:?}",
            made_left(dir.path())
        );
        assert!(
            Folder::open(dir.path(), None)
                .unwrap()
                .replaced_store()
                .is_some()
        );
    }

    #[test]
    fn a_refused_store_that_names_no_folder_is_left_alone_and_promises_no_replacement() {
        let (dir, path) = refused_folder(false, "");
        let before = std::fs::read(&path).unwrap();
        let refused = Folder::open(dir.path(), None).err().unwrap();
        assert!(
            matches!(
                &refused,
                CoreError::WrongSchema {
                    unsent: Some(0),
                    folder: Some(FolderStore::Unnamed),
                    ..
                }
            ),
            "{refused:?}"
        );
        let said = refused.to_string();
        assert!(!said.contains("next push"), "{said}");
        assert!(said.contains("marfa folders add"), "{said}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(left_refused(&path));
    }

    #[test]
    fn a_refused_store_whose_record_of_its_files_is_of_another_shape_is_left_alone() {
        let (dir, path) = refused_folder(
            true,
            &format!(
                "{RECORD} ALTER TABLE folder_journal ADD COLUMN since_build TEXT; PRAGMA user_version = 0;"
            ),
        );
        let before = std::fs::read(&path).unwrap();
        let refused = Folder::open(dir.path(), None).err().unwrap();
        assert!(
            matches!(
                &refused,
                CoreError::WrongSchema {
                    unsent: Some(0),
                    folder: Some(FolderStore::Uncarried(table)),
                    ..
                } if table == "folder_journal"
            ),
            "{refused:?}"
        );
        let said = refused.to_string();
        assert!(!said.contains("next push"), "{said}");
        assert!(said.contains("marfa folders remove"), "{said}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    /// A file's state waiting on the answer of the write `id`, which the
    /// server took, and the write in the queue.
    fn answered_waited_on(id: &str, queued: bool) -> String {
        let mut sql = format!(
            "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, writes, seen_at)
               VALUES ('Note.md', 'note', 'h', '[]', '[]', '{{\"save\":1,\"queued\":[{{\"id\":\"{id}\",\"save\":1}}],\"refused\":[]}}', '2026-01-01T00:00:00Z');"
        );
        if queued {
            sql.push_str(&format!(
                "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, depends_on, verdict, queued_at, answered_at)
                   VALUES ('{id}', 'update_item', 'note', '{id}', '{{}}', '[]', 'accepted', '2026-01-01T00:00:00Z', '2026-01-01T00:00:01Z');"
            ));
        }
        sql
    }

    #[test]
    fn a_refused_store_with_an_answer_a_file_still_waits_on_is_left_alone() {
        let (dir, path) = refused_folder(true, &answered_waited_on("waited", true));
        let before = std::fs::read(&path).unwrap();
        let refused = Folder::open(dir.path(), None).err().unwrap();
        assert!(
            matches!(
                &refused,
                CoreError::WrongSchema {
                    unsent: Some(1),
                    folder: Some(FolderStore::Replaceable),
                    ..
                }
            ),
            "{refused:?}"
        );
        assert!(refused.to_string().contains("marfa folders push"));
        assert_eq!(std::fs::read(&path).unwrap(), before);

        // The witness: the same store whose queue no longer holds the write
        // is replaced, the file's state carried as it was.
        let (dir, path) = refused_folder(true, &answered_waited_on("waited", false));
        let folder = Folder::open(dir.path(), None).unwrap();
        assert!(folder.replaced_store().is_some());
        drop(folder);
        assert_eq!(
            read(&path, "SELECT writes FROM folder_files"),
            ["{\"save\":1,\"queued\":[{\"id\":\"waited\",\"save\":1}],\"refused\":[]}"]
        );
    }

    /// A write the server refused that the folder has recorded against its
    /// file, as a file held after its item went to the bin is, stays in the
    /// queue until a person discards it, which no folder asks for.
    fn recorded_refusal(verdict: &str) -> String {
        format!(
            "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, writes, seen_at)
               VALUES ('Note.md', 'note', 'h', '[]', '[]', '{{\"save\":2,\"queued\":[],\"refused\":[{{\"change\":\"edit\",\"save\":2,\"reason\":\"item_not_found\"}}]}}', '2026-01-01T00:00:00Z');
             INSERT INTO queue (id, kind, item_id, idempotency_key, payload, depends_on, verdict, queued_at, answered_at)
               VALUES ('edit', 'update_item', 'note', 'edit', '{{}}', '[]', '{verdict}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:01Z');"
        )
    }

    /// A write in the queue answered `verdict`, of `kind` to the item `note`
    /// unless `extra` names another, with the columns and payload `extra`
    /// names.
    fn answered(id: &str, kind: &str, verdict: &str, extra: &[(&str, &str)]) -> String {
        let mut columns = vec!["id", "kind", "item_id", "idempotency_key", "depends_on"];
        let mut values = vec![
            format!("'{id}'"),
            format!("'{kind}'"),
            "'note'".to_string(),
            format!("'{id}'"),
            "'[]'".to_string(),
        ];
        let mut payload = "{}".to_string();
        for (column, value) in extra {
            if *column == "payload" {
                payload = (*value).to_string();
            } else if *column == "item_id" {
                values[2] = format!("'{value}'");
            } else {
                columns.push(column);
                values.push(format!("'{value}'"));
            }
        }
        format!(
            "INSERT INTO queue ({}, payload, verdict, queued_at, answered_at)
               VALUES ({}, '{payload}', '{verdict}', '2026-01-01T00:00:00Z', '2026-01-01T00:00:01Z');",
            columns.join(", "),
            values.join(", ")
        )
    }

    /// The file `Note.md`, bound to the item `note`, recording `refused`.
    fn bound_recording(refused: &[state::Refused]) -> String {
        let writes = state::Writes {
            save: 2,
            refused: refused.to_vec(),
            ..Default::default()
        };
        format!(
            "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, writes, seen_at)
               VALUES ('Note.md', 'note', 'h', '[]', '[]', '{}', '2026-01-01T00:00:00Z');",
            serde_json::to_string(&writes).unwrap()
        )
    }

    fn refused_with(dir: &Path) -> CoreError {
        Folder::open(dir, None)
            .err()
            .expect("the store was replaced")
    }

    fn unsent_of(error: &CoreError) -> Option<u64> {
        match error {
            CoreError::WrongSchema { unsent, .. } => *unsent,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_refused_or_dead_write_the_folder_has_not_recorded_keeps_its_store_refused() {
        // A dead write may yet have landed, and no file records a delete, a
        // restore or a metadata write: nothing but the queue holds them.
        for (kind, verdict, extra) in [
            ("delete_item", "dead", vec![]),
            ("delete_item", "refused", vec![]),
            ("restore_item", "refused", vec![]),
            ("update_item", "dead", vec![]),
            ("add_tag", "dead", vec![("tag", "kept")]),
            ("replace_tags", "refused", vec![]),
        ] {
            let row = answered("unrecorded", kind, verdict, &extra);
            let (dir, path) = refused_folder(true, &format!("{RECORD} {row}"));
            let before = std::fs::read(&path).unwrap();
            let refused = refused_with(dir.path());
            assert_eq!(
                unsent_of(&refused),
                Some(1),
                "{kind} {verdict}: {refused:?}"
            );
            assert!(
                refused.to_string().contains("marfa folders remove"),
                "{refused}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), before, "{kind} {verdict}");

            // The witness: the same write taken by the server is replaced.
            let row = answered("taken", kind, "accepted", &extra);
            let (dir, _) = refused_folder(true, &format!("{RECORD} {row}"));
            assert!(
                Folder::open(dir.path(), None)
                    .unwrap()
                    .replaced_store()
                    .is_some(),
                "{kind}"
            );
        }
    }

    #[test]
    fn a_refused_write_to_an_item_a_file_is_bound_to_does_not_keep_its_store_refused() {
        let line = state::Line {
            edge_type: "references".into(),
            end: marfa_rules::catalog::End::From,
            other: "other".into(),
        };
        let edge = "{\"edge_type\":\"references\",\"from_id\":\"note\",\"to_id\":\"other\"}";
        let to_note = "{\"edge_type\":\"references\",\"from_id\":\"other\",\"to_id\":\"note\"}";
        for (kind, extra) in [
            ("update_item", vec![]),
            ("add_tag", vec![("tag", "kept")]),
            ("remove_tag", vec![("tag", "kept")]),
            (
                "transition_item",
                vec![("payload", "{\"state\":\"archived\"}")],
            ),
            ("create_edge", vec![("to_id", "other"), ("payload", edge)]),
            (
                "create_edge",
                vec![
                    ("item_id", "other"),
                    ("to_id", "note"),
                    ("payload", to_note),
                ],
            ),
            ("delete_edge", vec![("to_id", "other"), ("payload", edge)]),
            (
                "update_edge",
                vec![
                    ("to_id", "was"),
                    ("edge_id", "e"),
                    ("payload", "{\"to_id\":\"other\"}"),
                ],
            ),
        ] {
            let row = answered("refused", kind, "refused", &extra);
            // Recorded against the file, and cleared from it once a later
            // save was taken.
            let recorded = state::Refused {
                change: state::Change::Edge {
                    line: line.clone(),
                    shown: true,
                },
                save: 2,
                reason: "validation_error".into(),
            };
            for record in [vec![recorded], vec![]] {
                let (dir, _) = refused_folder(true, &format!("{} {row}", bound_recording(&record)));
                assert!(
                    Folder::open(dir.path(), None)
                        .map(|folder| folder.replaced_store().is_some())
                        .unwrap_or_else(|error| panic!("{kind} {extra:?}: {error:?}")),
                    "{kind} {extra:?}"
                );
            }

            // The witness: no file is bound to either end, so the refusal is
            // the queue's alone.
            let (dir, _) = refused_folder(true, &row);
            assert_eq!(
                unsent_of(&refused_with(dir.path())),
                Some(1),
                "{kind} {extra:?}"
            );
        }
    }

    #[test]
    fn a_refusal_a_later_accepted_save_cleared_does_not_keep_its_store_refused() {
        // A save the server took after a refused one clears the file's record
        // of the refusal, and the refused write stays in the queue.
        let refused = answered("refused", "update_item", "refused", &[("sent", "1")]);
        let accepted = answered("accepted", "update_item", "accepted", &[("sent", "1")]);
        let (dir, path) = refused_folder(true, &format!("{RECORD} {refused} {accepted}"));
        let record = recorded(&path);
        let folder = Folder::open(dir.path(), None)
            .unwrap_or_else(|error| panic!("the store was left: {error:?}"));
        assert!(folder.replaced_store().is_some());
        drop(folder);
        assert_eq!(recorded(&path), record);

        // The witness: the same refusal of an item no file is bound to is the
        // queue's alone.
        let refused = answered(
            "refused",
            "update_item",
            "refused",
            &[("sent", "1"), ("item_id", "unbound")],
        );
        let (dir, _) = refused_folder(true, &format!("{RECORD} {refused} {accepted}"));
        assert_eq!(unsent_of(&refused_with(dir.path())), Some(1));
    }

    #[test]
    fn a_placement_refusal_of_a_bound_file_does_not_keep_its_store_refused() {
        let placement = |item: &str| {
            answered(
                "placed",
                "create_edge",
                "refused",
                &[
                    ("item_id", item),
                    ("to_id", FOLDER),
                    (
                        "payload",
                        "{\"edge_type\":\"in-folder\",\"properties\":{\"path\":\"Note.md\"}}",
                    ),
                ],
            )
        };
        let record = "INSERT INTO meta (key, value) VALUES ('folder_placements_refused',
            '{\"key\":null,\"settings\":1,\"placements\":{\"note\":{\"path\":\"Note.md\",\"at\":null}}}');";
        // Recorded as a refused placement, and as one made over another
        // machine's, which the folder records nowhere.
        for recorded in [record, ""] {
            let (dir, path) =
                refused_folder(true, &format!("{RECORD} {} {recorded}", placement("note")));
            assert!(
                Folder::open(dir.path(), None)
                    .unwrap()
                    .replaced_store()
                    .is_some()
            );
            assert_eq!(
                read(
                    &path,
                    "SELECT value FROM meta WHERE key = 'folder_placements_refused'"
                )
                .len(),
                usize::from(!recorded.is_empty())
            );
        }

        // The witness: a placement of an item no file is bound to.
        let (dir, _) = refused_folder(true, &format!("{RECORD} {}", placement("unbound")));
        assert_eq!(unsent_of(&refused_with(dir.path())), Some(1));
    }

    #[test]
    fn a_replaced_store_keeps_the_purge_of_a_bound_item() {
        let purged = "INSERT INTO meta (key, value) VALUES ('purged_pin/note', 'true');";
        let (dir, path) = refused_folder(true, &format!("{RECORD} {purged}"));
        let folder = Folder::open(dir.path(), None).unwrap();
        assert!(folder.replaced_store().is_some());
        assert!(store::purged(&folder.core().conn().unwrap(), "note").unwrap());
        drop(folder);
        assert_eq!(
            read(&path, "SELECT key FROM meta WHERE key LIKE 'purged_pin/%'"),
            ["purged_pin/note"]
        );
    }

    #[test]
    fn a_replaced_store_numbers_on_above_every_number_the_refused_one_gave() {
        let given = "INSERT INTO meta (key, value) VALUES ('queue_seq', '30')
                       ON CONFLICT (key) DO UPDATE SET value = excluded.value;";
        let (dir, _path) = refused_folder(true, &format!("{RECORD} {given}"));
        let folder = Folder::open(dir.path(), None).unwrap();
        assert!(folder.replaced_store().is_some());
        let write = folder
            .core()
            .create_item(&crate::stop_tests::note(None))
            .unwrap();
        assert_eq!(
            write.seq, 31,
            "the write took a number the refused store gave"
        );
    }

    #[test]
    fn status_names_the_schema_before_it_reaches_the_blob_folder() {
        let (dir, path) = refused_folder(true, "");
        let blobs = dir.path().join(STATE_DIR).join("core.sqlite.blobs");
        let _ = std::fs::remove_dir_all(&blobs);
        std::fs::write(&blobs, b"not a folder").unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("PRAGMA user_version = 6")
            .unwrap();

        let refused = Folder::status_of(dir.path()).expect_err("status read it");
        assert!(
            matches!(&refused, CoreError::WrongSchema { reason, .. } if reason.contains('6')),
            "{refused:?}"
        );

        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!("PRAGMA user_version = {}", store::SCHEMA_VERSION))
            .unwrap();
        let blocked = Folder::status_of(dir.path()).expect_err("status read it");
        assert!(
            !matches!(blocked, CoreError::WrongSchema { .. }),
            "{blocked:?}"
        );
    }

    #[test]
    fn a_refusal_the_folder_has_recorded_does_not_keep_its_store_refused() {
        let (dir, path) = refused_folder(true, &recorded_refusal("refused"));
        let record = read(&path, "SELECT writes FROM folder_files");
        let folder = Folder::open(dir.path(), None).unwrap();
        assert!(folder.replaced_store().is_some());
        drop(folder);
        assert_eq!(read(&path, "SELECT writes FROM folder_files"), record);

        // The witness: a write still to be sent keeps it refused.
        let (dir, _) = refused_folder(true, &recorded_refusal("blocked"));
        let refused = Folder::open(dir.path(), None).err().unwrap();
        assert!(
            matches!(
                &refused,
                CoreError::WrongSchema {
                    unsent: Some(1),
                    ..
                }
            ),
            "{refused:?}"
        );
    }

    /// The previous build's queue, whose column for an edge's to end had
    /// another name, holding `rows` once it is renamed.
    fn previous_queue(rows: &str) -> String {
        format!("ALTER TABLE queue RENAME COLUMN to_id TO target_id; {rows}")
    }

    #[test]
    fn a_store_whose_queue_names_an_edge_end_otherwise_is_counted() {
        let (dir, path) = refused_folder(true, &format!("{RECORD} {}", previous_queue("")));
        let record = recorded(&path);
        let folder = Folder::open(dir.path(), None)
            .unwrap_or_else(|error| panic!("the store was left: {error:?}"));
        assert!(folder.replaced_store().is_some());
        drop(folder);
        assert_eq!(recorded(&path), record);

        let waiting = answered("waiting", "update_item", "blocked", &[]);
        let (dir, path) = refused_folder(true, &format!("{RECORD} {}", previous_queue(&waiting)));
        let before = std::fs::read(&path).unwrap();
        assert_eq!(unsent_of(&refused_with(dir.path())), Some(1));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_refused_edge_write_in_such_a_queue_is_judged_by_its_from_end() {
        let line = state::Line {
            edge_type: "references".into(),
            end: marfa_rules::catalog::End::From,
            other: "other".into(),
        };
        let recorded = bound_recording(&[state::Refused {
            change: state::Change::Edge { line, shown: true },
            save: 2,
            reason: "validation_error".into(),
        }]);
        let edge = "{\"edge_type\":\"references\"}";
        let from_note = answered(
            "refused",
            "create_edge",
            "refused",
            &[("target_id", "other"), ("payload", edge)],
        );
        let (dir, _) = refused_folder(true, &format!("{recorded} {}", previous_queue(&from_note)));
        assert!(
            Folder::open(dir.path(), None)
                .unwrap_or_else(|error| panic!("the store was left: {error:?}"))
                .replaced_store()
                .is_some()
        );

        // Its to end is not read, so a write bound only there counts.
        let to_note = answered(
            "refused",
            "create_edge",
            "refused",
            &[
                ("item_id", "other"),
                ("target_id", "note"),
                ("payload", edge),
            ],
        );
        let (dir, _) = refused_folder(true, &format!("{recorded} {}", previous_queue(&to_note)));
        assert_eq!(unsent_of(&refused_with(dir.path())), Some(1));
    }

    /// `RECORD` with `Note.md`'s lines and writes as given.
    fn recording(lines: &str, writes: &str) -> String {
        RECORD
            .replace("'h', '[]', '[]'", &format!("'h', '[]', '{lines}'"))
            .replace(
                "'{\"save\":2,\"queued\":[],\"refused\":[]}'",
                &format!("'{writes}'"),
            )
    }

    #[test]
    fn a_store_recording_edge_ends_this_build_cannot_read_is_left_alone() {
        let writes = "{\"save\":2,\"queued\":[],\"refused\":[]}";
        let refused_line = |end: &str| {
            format!(
                "{{\"save\":2,\"queued\":[],\"refused\":[{{\"change\":{{\"edge\":{{\"line\":{{\"edge_type\":\"parent-of\",\"end\":\"{end}\",\"other\":\"shelf\"}},\"shown\":true}}}},\"save\":2,\"reason\":\"validation_error\"}}]}}"
            )
        };
        let line = |end: &str| {
            format!("[{{\"edge_type\":\"parent-of\",\"end\":\"{end}\",\"other\":\"shelf\"}}]")
        };
        for sql in [
            recording(&line("target"), writes),
            recording("[]", &refused_line("source")),
        ] {
            let (dir, path) = refused_folder(true, &sql);
            let before = std::fs::read(&path).unwrap();
            let refused = Folder::open(dir.path(), None).err().unwrap();
            assert!(
                matches!(
                    &refused,
                    CoreError::WrongSchema {
                        unsent: Some(0),
                        folder: Some(FolderStore::Uncarried(table)),
                        ..
                    } if table == "folder_files"
                ),
                "{refused:?}"
            );
            let said = refused.to_string();
            assert!(said.contains("marfa folders remove"), "{said}");
            assert!(!said.contains("next push"), "{said}");
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }

        // The witness: the same records in this build's words are carried.
        let (dir, path) = refused_folder(true, &recording(&line("to"), &refused_line("from")));
        let folder = Folder::open(dir.path(), None)
            .unwrap_or_else(|error| panic!("the store was left: {error:?}"));
        assert!(folder.replaced_store().is_some());
        drop(folder);
        let conn = rusqlite::Connection::open(&path).unwrap();
        let bound = state::bound_at(&conn, "Note.md").unwrap().unwrap();
        assert_eq!(bound.lines.len(), 1, "{:?}", bound.lines);
        assert_eq!(bound.writes.refused.len(), 1, "{:?}", bound.writes);
    }
}
