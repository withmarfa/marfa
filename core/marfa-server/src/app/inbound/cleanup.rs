use std::sync::Arc;

use serde_json::json;

use super::super::App;
use super::super::faults::FAIL_INBOUND_CLEANUP;
use super::super::housekeeping::{DAY_MS, Report, Run, cutoff};
use super::super::refusal::Result;
use super::store;
use crate::db::{Write, io_refusal};
use crate::settings::registry::{
    INBOUND_HANDLED_RETENTION_DAYS, INBOUND_PENDING_RETENTION_DAYS, INBOUND_RETAINED_BYTES,
    INBOUND_RETAINED_DELIVERIES,
};

const CHARGE_TARGET: i64 = 32 * 1024 * 1024;

/// What one run has taken so far, against its count and its bytes.
#[derive(Default)]
struct Pass {
    count: i64,
    held: i64,
}

impl Pass {
    /// Always takes the first delivery so an oversized one cannot block cleanup.
    fn admit(&mut self, charge: i64) -> bool {
        if self.count > 0
            && (self.count >= store::BATCH || charge > CHARGE_TARGET.saturating_sub(self.held))
        {
            return false;
        }
        self.count += 1;
        self.held = self.held.saturating_add(charge);
        true
    }
}

fn chosen(expired: Vec<store::Expired>, pass: &mut Pass) -> Vec<i64> {
    expired
        .into_iter()
        .take_while(|delivery| pass.admit(delivery.charge))
        .map(|delivery| delivery.seq)
        .collect()
}

fn limit(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub async fn delivery_cleanup(app: Arc<App>, run: Run) -> Result<Report> {
    let faults = app.faults.clone();
    let (live, job) = (app.clone(), run.job);
    let settings = app.settings.live();
    let (deleted, remaining, kept) = app
        .db
        .write(Write::own(), move |tx| {
            let handled_before = cutoff(tx, &live, INBOUND_HANDLED_RETENTION_DAYS, DAY_MS)?;
            let pending_before = cutoff(tx, &live, INBOUND_PENDING_RETENTION_DAYS, DAY_MS)?;
            let (count_limit, bytes_limit) = (
                limit(settings.get(INBOUND_RETAINED_DELIVERIES)),
                limit(settings.get(INBOUND_RETAINED_BYTES)),
            );
            let expired = store::expired(
                tx,
                handled_before.as_deref(),
                pending_before.as_deref(),
                store::BATCH,
            )?;
            let mut pass = Pass::default();
            for seq in chosen(expired, &mut pass) {
                store::remove(tx, seq)?;
            }
            let mut over = store::over_limit(tx, count_limit, bytes_limit)?;
            for source in &over {
                if pass.count >= store::BATCH {
                    break;
                }
                let covered = store::handled_covering(tx, &source.source, source.need, |charge| {
                    pass.admit(charge)
                })?;
                for seq in covered.seqs {
                    store::remove(tx, seq)?;
                }
            }
            if faults.fail(FAIL_INBOUND_CLEANUP, None) {
                return Err(io_refusal());
            }
            if !over.is_empty() {
                over = store::over_limit(tx, count_limit, bytes_limit)?;
            }
            let remaining = !over.is_empty()
                || store::any_expired(tx, handled_before.as_deref(), pending_before.as_deref())?;
            let mut kept = 0;
            if !remaining {
                for (unread, before) in [
                    (&store::UNREAD_HANDLED, &handled_before),
                    (&store::UNREAD_PENDING, &pending_before),
                ] {
                    if before.is_some() {
                        kept += unread.report(tx, job, [])?;
                    }
                }
            }
            Ok((pass.count, remaining, kept))
        })
        .await?;
    run.kept_unread(kept);
    Ok(Report::done(
        json!({ "deleted": deleted, "remaining": remaining }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expired(charges: &[i64]) -> Vec<store::Expired> {
        charges
            .iter()
            .zip(1..)
            .map(|(charge, seq)| store::Expired {
                seq,
                charge: *charge,
            })
            .collect()
    }

    #[test]
    fn a_set_of_exactly_the_target_is_taken_and_one_byte_more_is_not() {
        let half = CHARGE_TARGET / 2;
        let take = |charges: &[i64]| chosen(expired(charges), &mut Pass::default());
        assert_eq!(take(&[half, half, 1]), vec![1, 2]);
        assert_eq!(take(&[half, half + 1, 1]), vec![1]);
    }

    #[test]
    fn a_first_delivery_over_the_target_is_still_taken() {
        assert_eq!(
            chosen(expired(&[CHARGE_TARGET + 1, 1]), &mut Pass::default()),
            vec![1]
        );
    }

    #[test]
    fn a_pass_takes_at_most_the_batch_across_what_it_has_already_taken() {
        let mut pass = Pass::default();
        let taken = (0..store::BATCH + 1).filter(|_| pass.admit(1)).count();
        assert_eq!(i64::try_from(taken).unwrap(), store::BATCH);
        assert!(!pass.admit(0));
    }
}
