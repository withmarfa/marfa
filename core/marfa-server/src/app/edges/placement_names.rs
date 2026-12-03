//! The folded names each placement's path answers to, kept with the edge that holds the path.

use marfa_rules::names::{folded, name_of};
use marfa_rules::resolve::file_names;
use rusqlite::{Connection, Statement, Transaction, params, params_from_iter};

use crate::app::query::{Reach, Sql};
use crate::app::refusal::Result;

/// Which of a placement's names a lookup takes.
#[derive(Clone, Copy)]
pub(crate) enum Named {
    Any,
    WholePath,
    FileName,
}

/// A placement whose stored path is not text names nothing, so `CASE` reads it only where it is.
const PLACEMENTS: &str = "SELECT e.seq, i.state IN ('active', 'archived'), \
     CASE WHEN json_type(e.properties, '$.path') = 'text' \
     THEN json_extract(e.properties, '$.path') END \
     FROM edges e JOIN items i ON i.id = e.from_id WHERE e.edge_type = 'in-folder'";

/// Call at every write of an edge: it replaces the names the edge held.
pub(super) fn keep(tx: &Transaction<'_>, edge_seq: i64) -> Result<()> {
    tx.prepare_cached("DELETE FROM placement_names WHERE edge_seq = ?1")?
        .execute([edge_seq])?;
    let mut statement = tx.prepare_cached(&format!("{PLACEMENTS} AND e.seq = ?1"))?;
    index(tx, &mut statement, [edge_seq])?;
    Ok(())
}

pub(crate) fn fill(conn: &Connection) -> rusqlite::Result<()> {
    index(conn, &mut conn.prepare(PLACEMENTS)?, [])
}

fn index(
    conn: &Connection,
    placements: &mut Statement<'_>,
    bound: impl rusqlite::Params,
) -> rusqlite::Result<()> {
    let mut insert = conn.prepare_cached(
        "INSERT OR REPLACE INTO placement_names (name, live, edge_seq, whole, file) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    let mut rows = placements.query(bound)?;
    while let Some(row) = rows.next()? {
        let (seq, live): (i64, bool) = (row.get(0)?, row.get(1)?);
        let Some(path) = row.get::<_, Option<String>>(2)? else {
            continue;
        };
        let (whole, file) = (folded(&path), folded(name_of(&path)));
        for name in file_names(&path) {
            insert.execute(params![name, live, seq, name == whole, name == file])?;
        }
    }
    Ok(())
}

/// Up to `limit` items in reach, outside the bin, placed under `name`; with `files_only`, those that hold bytes.
pub(crate) fn placed_as(
    tx: &Transaction<'_>,
    reach: &Reach,
    named: Named,
    name: &str,
    files_only: bool,
    limit: i64,
) -> Result<Vec<String>> {
    // CROSS JOIN keeps SQLite seeking the name instead of walking items or edges.
    let mut sql = Sql::new(
        "SELECT DISTINCT i.id FROM placement_names p \
         CROSS JOIN edges e ON e.seq = p.edge_seq CROSS JOIN items i ON i.id = e.from_id \
         WHERE p.live = 1 AND p.name = ",
    );
    sql.bind(name.to_string());
    sql.push(match named {
        Named::Any => "",
        Named::WholePath => " AND p.whole = 1",
        Named::FileName => " AND p.file = 1",
    });
    if files_only {
        sql.push(" AND CASE WHEN json_type(i.properties, '$.blob_ref') = 'text' THEN 1 END");
    }
    sql.push(" AND ");
    reach.clause(&mut sql, "i", true);
    sql.push(" LIMIT ");
    sql.bind(limit);
    let mut statement = tx.prepare_cached(&sql.text)?;
    let found = statement.query_map(params_from_iter(&sql.values), |row| row.get(0))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

/// The paths an item outside the bin is placed at.
pub(crate) fn paths_of(tx: &Transaction<'_>, item: &str) -> Result<Vec<String>> {
    let mut statement = tx.prepare_cached(&format!(
        "{PLACEMENTS} AND e.from_id = ?1 AND i.state IN ('active', 'archived') ORDER BY 3"
    ))?;
    let found = statement.query_map([item], |row| row.get::<_, Option<String>>(2))?;
    Ok(found
        .collect::<rusqlite::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use crate::db::migrate::{MIGRATIONS, upgrade};

    fn item(db: &Connection, id: &str, state: &str) {
        db.execute(
            "INSERT INTO items (id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, last_activity_at, properties) \
             VALUES (?1, 'core.note', ?2, 'library', 'owner', 1, 1, '2026-01-01T00:00:00.000Z', \
             '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', \
             '2026-01-01T00:00:00.000Z', jsonb('{}'))",
            [id, state],
        )
        .unwrap();
    }

    fn edge(db: &Connection, from: &str, kind: &str, properties: &str) {
        db.execute(
            "INSERT INTO edges (id, from_id, to_id, edge_type, properties, version, \
             created_at, updated_at) VALUES (?1 || ?2, ?1, 'folder', ?2, jsonb(?3), 1, '', '')",
            [from, kind, properties],
        )
        .unwrap();
    }

    fn held(db: &Connection) -> Vec<(String, bool, bool, bool)> {
        db.prepare("SELECT name, live, whole, file FROM placement_names ORDER BY name, live")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn an_upgrade_indexes_the_placements_written_before_it_and_follows_their_items() {
        let mut db = Connection::open_in_memory().unwrap();
        for migration in MIGRATIONS.iter().filter(|migration| migration.version < 26) {
            db.execute_batch(migration.sql).unwrap();
        }
        for id in ["folder", "live", "other"] {
            item(&db, id, "active");
        }
        item(&db, "binned", "trashed");
        edge(&db, "live", "in-folder", r#"{"path":"Work/Straße.MD"}"#);
        edge(&db, "binned", "in-folder", r#"{"path":"b"}"#);
        edge(&db, "other", "in-folder", r#"{"path":7}"#);
        edge(&db, "other", "references", r#"{"path":"not placed.md"}"#);

        upgrade(&mut db, MIGRATIONS, 25).unwrap();

        let row = |name: &str, live, whole, file| (name.to_string(), live, whole, file);
        assert_eq!(
            held(&db),
            [
                row("b", false, true, true),
                row("strasse", true, false, false),
                row("strasse.md", true, false, true),
                row("work/strasse", true, false, false),
                row("work/strasse.md", true, true, false),
            ]
        );

        let state = |id: &str, state: &str| {
            db.execute("UPDATE items SET state = ?2 WHERE id = ?1", [id, state])
                .unwrap();
        };
        state("live", "archived");
        state("binned", "active");
        assert!(held(&db).iter().all(|(_, live, ..)| *live));
        state("live", "trashed");
        assert_eq!(held(&db).iter().filter(|(_, live, ..)| !live).count(), 4);

        db.execute("DELETE FROM edges WHERE from_id = 'live'", [])
            .unwrap();
        assert_eq!(held(&db), [row("b", true, true, true)]);
    }
}
