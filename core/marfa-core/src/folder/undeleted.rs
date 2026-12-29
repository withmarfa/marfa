use super::{Drained, Flagged, Folder, Result, ScanReport, placement, state};
use crate::drain::DrainReport;
use crate::model::{BlockedReason, ItemState, QueuedWrite, Verdict};
use crate::store;

/// The flag of a deleted file whose item the server did not delete.
pub const NOT_TRASHED: &str = "not_trashed";

fn changed_elsewhere(row: &QueuedWrite) -> bool {
    row.kind.deletes_item()
        && matches!(
            row.blocked_reason(),
            Some(BlockedReason::ConflictUnresolved | BlockedReason::AncestorUnavailable)
        )
}

const CHANGED: &str = "its item changed elsewhere before the deletion reached the server";

impl Folder {
    // folder-files/refused-delete-restores: read from the queue, so a run that stopped before it is made good by the next.
    pub(super) fn let_refused_deletes_go(
        &self,
        report: &mut DrainReport,
        watched: bool,
    ) -> Result<Vec<Flagged>> {
        let left = state::left_at(&*self.core.conn()?)?;
        if left.is_empty() {
            return Ok(Vec::new());
        }
        let left_by = |item: &Option<String>| {
            let (item, path) = left.get_key_value(item.as_ref()?)?;
            Some((item.clone(), path.clone()))
        };
        let mut kept = Vec::new();
        for verdict in &report.verdicts {
            // An item that is gone or in the bin already is refused as well.
            if verdict.kind.deletes_item()
                && verdict.verdict == Some(Verdict::Refused)
                && verdict.reason.as_deref() != Some("item_not_found")
                && let Some((item, path)) = left_by(&verdict.item_id)
            {
                let code = verdict.reason.as_deref().unwrap_or_default();
                let why = format!("the deletion of its item was refused ({code})");
                let back = self.held_outside_bin(&item)? == Some(true);
                kept.push(not_trashed(item, path, &why, back));
            }
        }
        let mut reads = report.unavailable.is_none() && report.stopped.is_none();
        let blocked = store::read_writes(
            &*self.core.conn()?,
            "WHERE verdict = ?1",
            [Verdict::Blocked.as_str()],
        )?;
        for row in blocked.iter().filter(|row| changed_elsewhere(row)) {
            let Some((item, path)) = left_by(&row.item_id) else {
                continue;
            };
            let mut withdrawn = false;
            if reads && !(watched && self.waits_to_be_read(&row.id)?) {
                match self.core.withdraw_alone(&row.id) {
                    Ok(taken) => withdrawn = taken,
                    Err(error) if !placement::goes_on(&error) => return Err(error),
                    Err(error) => {
                        if watched {
                            self.read_later(&row.id)?;
                        }
                        reads = !error.is_environmental();
                    }
                }
            }
            if !withdrawn {
                // Said by the run that hears the refusal, and again by the one that brings the file back.
                if report.verdicts.iter().any(|verdict| verdict.id == row.id) {
                    kept.push(not_trashed(item, path, CHANGED, false));
                }
                continue;
            }
            report.verdicts.retain(|verdict| verdict.id != row.id);
            match self.held_outside_bin(&item)? {
                Some(false) => {}
                held => kept.push(not_trashed(item, path, CHANGED, held.is_some())),
            }
        }
        Ok(kept)
    }

    // `None` where the copy holds no such item, as one the folder's query does not take.
    fn held_outside_bin(&self, item: &str) -> Result<Option<bool>> {
        let held = store::held_state(&*self.core.conn()?, item)?;
        Ok(held.map(|state| state != ItemState::Trashed.as_str()))
    }
}

fn not_trashed(item: String, path: String, why: &str, back: bool) -> Flagged {
    let back = match back {
        true => ", and a pull writes the file again",
        false => "",
    };
    Flagged {
        path,
        flag: NOT_TRASHED,
        reason: format!("{why}, so the item was not trashed{back}"),
        item: Some(item),
        over_limit: false,
    }
}

impl ScanReport {
    // folder-files/missing-file-trashed-path-reported: the scan queued these deletes, and the drain heard that they did not stand.
    pub(super) fn untrash(&mut self, drain: &mut Drained) {
        for kept in &mut drain.flagged {
            if kept.flag == NOT_TRASHED
                && let Some(at) = self
                    .trashed_items
                    .iter()
                    .position(|item| Some(item) == kept.item.as_ref())
            {
                self.trashed_items.remove(at);
                kept.path = self.trashed.remove(at);
                self.deleted -= 1;
            }
        }
    }
}
