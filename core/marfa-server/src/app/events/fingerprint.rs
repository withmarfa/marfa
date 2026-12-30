//! What tells a logged event from another logged at the same id, as a data directory put
//! back from an older copy writes again.

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction};

use super::Markers;
use super::page::{Bounds, bounds};
use crate::app::instance;
use crate::app::query::{Scoped, Secret};
use crate::app::refusal::{Code, Refusal, Result};

const SCOPE: &str = "event";
const RETIRED_SCOPE: &str = "event-retired";
const FORM: u8 = 1;

/// The columns `stored` reads, first in a select on `event_log`.
pub(super) const COLUMNS: &str = "id, event_type, type, source, payload, item_id, at";

fn text<'r>(row: &'r Row<'_>, index: usize) -> rusqlite::Result<&'r str> {
    row.get_ref(index)?
        .as_str()
        .map_err(|error| rusqlite::Error::FromSqlConversionFailure(index, Type::Text, error.into()))
}

pub(crate) fn well_formed(text: &str) -> bool {
    text.len() == 32
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The keyed state of the event scope, made once for as many rows as a page reads.
pub(super) fn scope(secret: &Secret) -> Result<Scoped> {
    secret.scoped(SCOPE)
}

/// Every column but `fanout`, which only the webhook sender reads.
pub(super) fn stored(scope: &Scoped, row: &Row<'_>) -> Result<String> {
    let id: i64 = row.get(0)?;
    let form = (
        FORM,
        id,
        text(row, 1)?,
        text(row, 5)?,
        text(row, 2)?,
        text(row, 3)?,
        text(row, 6)?,
        text(row, 4)?,
    );
    scope
        .keyed_json(&form)
        .map_err(|_| Refusal::internal("an event's fingerprint did not print"))
}

/// `None` where the log holds no event at `id`: none was written there, or retention took it.
pub(crate) fn at(tx: &Connection, secret: &Secret, id: i64) -> Result<Option<String>> {
    let scope = scope(secret)?;
    tx.prepare_cached(&format!("SELECT {COLUMNS} FROM event_log WHERE id = ?1"))?
        .query_row([id], |row| Ok(stored(&scope, row)))
        .optional()?
        .transpose()
}

/// For a delivery that holds no fingerprint and whose event retention took. Its stored columns
/// lack the event's time, so the delivery's own time stands in, and a scope of its own keeps it
/// from passing for a logged event's.
pub(crate) fn retired(
    secret: &Secret,
    event_id: i64,
    event_type: &str,
    type_id: &str,
    source: &str,
    payload: &str,
    delivery_created_at: &str,
) -> Result<String> {
    let form = (
        FORM,
        event_id,
        event_type,
        type_id,
        source,
        payload,
        delivery_created_at,
    );
    let form = serde_json::to_string(&form)
        .map_err(|_| Refusal::internal("an event's fingerprint did not print"))?;
    secret.keyed(RETIRED_SCOPE, &form)
}

fn went_back(head: i64) -> Refusal {
    Refusal::new(
        Code::LogWentBack,
        "The event log holds another event at this cursor, or none yet: the server was put \
         back to an earlier copy of its data. Read the log again from its head.",
    )
    .with_detail("head", head.to_string())
}

/// Whether the resume was compared: `false` where the event at the cursor is gone, and is not the
/// newest that retention took.
fn resume(tx: &Transaction<'_>, secret: &Secret, cursor: i64, sent: &str) -> Result<bool> {
    let Bounds { head, oldest } = bounds(tx)?;
    if cursor > head {
        return Err(went_back(head));
    }
    // The record is of an earlier clean-up unless the log begins right after it.
    let known = if oldest == cursor.checked_add(1) {
        instance::retired_event(tx).and_then(|(id, print)| (id == cursor).then_some(print))
    } else {
        at(tx, secret, cursor)?
    };
    match known {
        None => Ok(false),
        Some(held) if held == sent => Ok(true),
        Some(_) => Err(went_back(head)),
    }
}

/// What `X-Marfa-Cursor-Fingerprint` sent; `none` asks for fingerprinted markers with nothing
/// to compare.
#[derive(Clone)]
pub enum Sent {
    Absent,
    Nothing,
    Fingerprint(String),
}

impl Sent {
    pub fn compare(
        &self,
        tx: &Transaction<'_>,
        secret: &Secret,
        cursor: i64,
    ) -> Result<Option<bool>> {
        match self {
            Sent::Fingerprint(sent) => Ok(Some(resume(tx, secret, cursor, sent)?)),
            Sent::Absent | Sent::Nothing => Ok(None),
        }
    }

    pub fn markers(&self, resumed: bool, compared: Option<bool>) -> Markers {
        match self {
            Sent::Absent => Markers::Bare,
            Sent::Nothing | Sent::Fingerprint(_) => Markers::Fingerprinted {
                resume_checked: resumed.then_some(compared.unwrap_or(false)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, params};

    use super::*;

    fn log() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        conn
    }

    fn write(conn: &Connection, id: i64, at: &str, payload: &str) {
        conn.execute(
            "INSERT INTO event_log (id, event_type, item_id, type, source, at, payload, fanout) \
             VALUES (?1, 'item.created', 'item', 'core.note', 'test', ?2, ?3, 1)",
            params![id, at, payload],
        )
        .unwrap();
    }

    fn secret() -> Secret {
        Secret(b"a cursor secret".to_vec())
    }

    #[test]
    fn the_fingerprint_reads_every_column_of_the_log_but_fanout() {
        let conn = log();
        let columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('event_log') ORDER BY cid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let mut read: Vec<&str> = COLUMNS.split(", ").collect();
        read.push("fanout");
        read.sort_unstable();
        let mut held: Vec<&str> = columns.iter().map(String::as_str).collect();
        held.sort_unstable();
        assert_eq!(
            read, held,
            "a new column of event_log is in or out of the fingerprint"
        );
    }

    #[test]
    fn the_fingerprint_of_a_row_is_pinned() {
        let mut conn = log();
        write(
            &conn,
            7,
            "2026-01-01T00:00:00.000Z",
            r#"{"item":{"type":"core.note"}}"#,
        );
        let tx = conn.transaction().unwrap();
        assert_eq!(
            at(&tx, &secret(), 7).unwrap().as_deref(),
            Some("23b53f58b6328e967c6c0cf8396257f0"),
            "a changed fingerprint makes every device take its server for one put back"
        );
    }

    #[test]
    fn a_row_reads_the_same_fingerprint_every_time_and_another_at_its_id_reads_another() {
        let payload = r#"{"attention":{"kind":"k","reference":"r","description":"d"}}"#;
        let mut first = log();
        write(&first, 3, "2026-01-01T00:00:00.000Z", payload);
        let mut again = log();
        write(&again, 3, "2026-01-02T00:00:00.000Z", payload);
        let read = |conn: &mut Connection| {
            let tx = conn.transaction().unwrap();
            at(&tx, &secret(), 3).unwrap().unwrap()
        };
        let held = read(&mut first);
        assert_eq!(read(&mut first), held);
        assert_ne!(read(&mut again), held);
    }

    #[test]
    fn a_resume_is_compared_at_its_cursor_and_refused_past_the_head_or_at_another_event() {
        let mut conn = log();
        write(&conn, 1, "2026-01-01T00:00:00.000Z", "{}");
        write(&conn, 2, "2026-01-01T00:00:01.000Z", "{}");
        let tx = conn.transaction().unwrap();
        let held = at(&tx, &secret(), 2).unwrap().unwrap();
        assert!(resume(&tx, &secret(), 2, &held).unwrap());
        assert!(!resume(&tx, &secret(), 0, &held).unwrap());
        for (cursor, sent) in [(2, "0".repeat(32)), (3, held.clone())] {
            let refused = resume(&tx, &secret(), cursor, &sent).unwrap_err();
            assert_eq!(refused.code, Code::LogWentBack);
        }
    }

    #[test]
    fn a_resume_at_an_event_that_left_no_record_compares_nothing() {
        let mut conn = log();
        write(&conn, 1, "2026-01-01T00:00:00.000Z", "{}");
        write(&conn, 2, "2026-01-01T00:00:01.000Z", "{}");
        let tx = conn.transaction().unwrap();
        let held = at(&tx, &secret(), 1).unwrap().unwrap();
        tx.execute("DELETE FROM event_log WHERE id = 1", [])
            .unwrap();
        assert!(!resume(&tx, &secret(), 1, &held).unwrap());
    }

    /// Three events of which retention may take the first two, and the fingerprint of each.
    fn aged() -> (Connection, Vec<String>) {
        let conn = log();
        conn.execute(
            "INSERT INTO instance (key, value) VALUES ('cursor_secret', 'a cursor secret')",
            [],
        )
        .unwrap();
        for id in 1..=3 {
            write(&conn, id, "2026-01-01T00:00:00.000Z", "{}");
        }
        let prints = (1..=3)
            .map(|id| at(&conn, &secret(), id).unwrap().unwrap())
            .collect();
        (conn, prints)
    }

    fn clean_up(tx: &Transaction<'_>, limit: i64) {
        let before = "2026-02-01T00:00:00.000Z";
        assert_eq!(
            crate::app::events::expire(tx, before, limit, Some(3)).unwrap(),
            limit
        );
    }

    #[test]
    fn a_record_that_does_not_read_compares_nothing() {
        let (mut conn, prints) = aged();
        let tx = conn.transaction().unwrap();
        clean_up(&tx, 2);
        assert!(resume(&tx, &secret(), 2, &prints[1]).unwrap());
        let short = format!("'2 {}'", &prints[1][1..]);
        for held in ["''", "'2'", "'two words'", &short, "CAST(x'ff' AS TEXT)"] {
            let changed = tx
                .execute(
                    &format!("UPDATE instance SET value = {held} WHERE key = 'retired_event'"),
                    [],
                )
                .unwrap();
            assert_eq!(changed, 1);
            assert!(!resume(&tx, &secret(), 2, &prints[1]).unwrap(), "{held}");
        }
    }

    #[test]
    fn an_event_that_does_not_read_is_cleaned_up_and_compares_nothing() {
        let (mut conn, prints) = aged();
        let tx = conn.transaction().unwrap();
        clean_up(&tx, 1);
        assert!(resume(&tx, &secret(), 1, &prints[0]).unwrap());
        tx.execute(
            "UPDATE event_log SET payload = CAST(x'ff' AS TEXT) WHERE id = 2",
            [],
        )
        .unwrap();
        assert!(at(&tx, &secret(), 2).is_err());
        clean_up(&tx, 1);
        for (cursor, sent) in [(1, &prints[0]), (2, &prints[1])] {
            assert!(!resume(&tx, &secret(), cursor, sent).unwrap(), "{cursor}");
        }
    }
}
