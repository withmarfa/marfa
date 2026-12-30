use std::collections::{HashMap, HashSet};

use super::{Drained, Flagged, Folder, Limited, Result, ScanReport, placement, state};
use crate::drain::DrainReport;
use crate::model::{BlockedReason, ItemState, QueuedWrite, Verdict};
use crate::store;

/// The flag of a deleted file whose item the server did not delete.
pub const NOT_TRASHED: &str = "not_trashed";

const CHANGED: &str = "its item changed elsewhere before the deletion reached the server";
const NO_CREDENTIAL: &str = "the deletion of its item waits until a working credential is kept";

// `None` where the server has not refused the write itself, as when it refused the credential.
fn refused(row: &QueuedWrite, ahead: Option<&String>) -> Option<String> {
    let why = match (row.verdict?, row.blocked_reason()) {
        (_, Some(BlockedReason::ConflictUnresolved | BlockedReason::AncestorUnavailable)) => {
            return Some(CHANGED.into());
        }
        // An item that is gone or in the bin already is refused as well.
        (Verdict::Refused, _) => row.reason.clone().filter(|code| code != "item_not_found")?,
        (_, Some(reason @ BlockedReason::KeySpent)) => reason.to_string(),
        _ => match lacks_a_grant(row) {
            Some(code) => code,
            None => {
                return ahead
                    .map(|code| format!("an earlier change of its item was refused ({code})"));
            }
        },
    };
    Some(format!("the deletion of its item was refused ({why})"))
}

fn lacks_a_grant(row: &QueuedWrite) -> Option<String> {
    let refusal = row.refusal.as_ref()?;
    (row.verdict == Some(Verdict::Blocked) && refusal.grant.is_some())
        .then(|| refusal.code.clone().unwrap_or_default())
}

impl Folder {
    // folder-files/refused-delete-restores: read from the queue, so a run that stopped before it is made good by the next.
    pub(super) fn let_refused_deletes_go(
        &self,
        report: &mut DrainReport,
        withdrawn: &mut HashSet<String>,
        watched: bool,
    ) -> Result<Vec<Flagged>> {
        let left = state::left_at(&*self.core.conn()?)?;
        if left.is_empty() {
            return Ok(Vec::new());
        }
        let mut kept = Vec::new();
        let read_back = report.unavailable.is_none() && report.stopped.is_none();
        let mut reads = read_back;
        let answered = store::read_writes(
            &*self.core.conn()?,
            "WHERE verdict IN (?1, ?2)",
            [Verdict::Refused.as_str(), Verdict::Blocked.as_str()],
        )?;
        let mut lacking = HashMap::new();
        for row in answered {
            let ahead = row.follows.as_ref().and_then(|id| lacking.get(id)).cloned();
            let left = row.item_id.as_ref().and_then(|id| left.get_key_value(id));
            let (true, Some(why), Some((item, path))) =
                (row.kind.deletes_item(), refused(&row, ahead.as_ref()), left)
            else {
                lacking.extend(lacks_a_grant(&row).or(ahead).map(|code| (row.id, code)));
                continue;
            };
            let terminal = row.verdict == Some(Verdict::Refused);
            let mut settled = terminal && read_back;
            if !terminal && reads && !(watched && self.waits_to_be_read(&row.id)?) {
                match self.core.withdraw_alone(&row.id) {
                    Ok(taken) => settled = taken,
                    Err(error) if !placement::goes_on(&error) => return Err(error),
                    Err(error) => {
                        if let Some(limited) = Limited::by(&error) {
                            report.limited = true;
                            report.retry_after_seconds =
                                report.retry_after_seconds.max(limited.retry_after_seconds);
                        }
                        if watched {
                            self.read_later(&row.id)?;
                        }
                        reads = !error.is_environmental();
                    }
                }
                if settled {
                    report.held -= usize::from(ahead.is_some() && report.held > 0);
                    withdrawn.insert(row.id.clone());
                }
            }
            // Said by the run that hears the refusal, and again by the one that brings the file back.
            if withdrawn.contains(&row.id) || report.verdicts.iter().any(|said| said.id == row.id) {
                match self.held_outside_bin(item)?.filter(|_| settled) {
                    Some(false) => {}
                    held => kept.push(not_trashed(item, path, &why, held.is_some())),
                }
            }
        }
        report
            .verdicts
            .retain(|verdict| !withdrawn.contains(&verdict.id));
        if report.stopped.is_some() {
            for file in self.deletes_waiting()? {
                if !kept.iter().any(|told: &Flagged| told.same_deletion(&file)) {
                    kept.push(file);
                }
            }
        }
        Ok(kept)
    }

    /// The deleted files whose items stay until the folder has a credential the server takes.
    pub(super) fn deletes_waiting(&self) -> Result<Vec<Flagged>> {
        let conn = self.core.conn()?;
        let left = state::left_at(&conn)?;
        let writes = store::queued_writes(&conn)?;
        let deletes = writes
            .iter()
            .filter(|row| row.kind.deletes_item() && state::unsent(row));
        Ok(deletes
            .filter_map(|row| left.get_key_value(row.item_id.as_ref()?))
            .map(|(item, path)| not_trashed(item, path, NO_CREDENTIAL, false))
            .collect())
    }

    // `None` where the copy holds no such item, as one the folder's query does not take.
    fn held_outside_bin(&self, item: &str) -> Result<Option<bool>> {
        let held = store::held_state(&*self.core.conn()?, item)?;
        Ok(held.map(|state| state != ItemState::Trashed.as_str()))
    }
}

fn not_trashed(item: &str, path: &str, why: &str, back: bool) -> Flagged {
    let back = match back {
        true => ", and a pull writes the file again",
        false => "",
    };
    Flagged {
        path: path.into(),
        flag: NOT_TRASHED,
        reason: format!("{why}, so the item was not trashed{back}"),
        item: Some(item.into()),
        over_limit: false,
    }
}

impl Flagged {
    pub(super) fn same_deletion(&self, other: &Flagged) -> bool {
        [self.flag, other.flag] == [NOT_TRASHED; 2] && self.item == other.item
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
