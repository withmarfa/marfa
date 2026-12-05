//! Writes queued before the store kept fingerprints (`device/write-unproven-blocked`).

use rusqlite::Connection;

use crate::error::CoreError;
use crate::model::{BlockedReason, QueuedWrite, Verdict, WriteKind};

/// Names the base the copy holds for each unsent write that names a version; a write whose base the copy lacks is decided from a fresh read once released, and waits blocked `server_restored` where nothing else holds it.
pub(crate) fn prove_queued(conn: &Connection) -> Result<(), CoreError> {
    for row in super::queue::queued_writes(conn)? {
        let open = matches!(
            row.verdict,
            None | Some(Verdict::Blocked) | Some(Verdict::Dead)
        );
        if !open || !super::unsent(conn, &row.id)? {
            continue;
        }
        if row.kind == WriteKind::WriteRows {
            crate::kept_rows::rebuild(conn, &row)?;
            continue;
        }
        let (Some(version), Some(subject), Some(id)) =
            (row.base_version, row.kind.subject(), row.subject_id())
        else {
            continue;
        };
        if version <= 0 || super::queue::base_fingerprint(conn, &row.id)?.is_some() {
            continue;
        }
        if let Some(print) = super::restored::fingerprint_at(conn, subject, id, version)? {
            super::queue::set_base_fingerprint(conn, &row.id, Some(&print))?;
            continue;
        }
        keep(conn, &row)?;
    }
    crate::row_writes::flush(conn)
}

fn keep(conn: &Connection, row: &QueuedWrite) -> Result<(), CoreError> {
    super::restored::keep_unproven(conn, row)?;
    if row.verdict.is_none() {
        super::record_verdict(
            conn,
            &row.id,
            &super::Answered {
                verdict: Verdict::Blocked,
                reason: Some(BlockedReason::ServerRestored.as_str()),
                answer: None,
                conflicted_copy_id: None,
            },
        )?;
    }
    Ok(())
}
