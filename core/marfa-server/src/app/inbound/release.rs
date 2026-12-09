use std::sync::Arc;

use rusqlite::Transaction;

use super::super::App;
use super::super::refusal::{Refusal, Result};
use super::receive::{Check, Gate, check};
use super::store::{self, HeldRow};
use crate::db::Write;
use crate::settings::sealed::Sealer;

const BATCH: i64 = 500;
const CHARGE_TARGET: i64 = 32 * 1024 * 1024;

pub struct HeldSecret {
    pub plugin: String,
    pub source: String,
    pub setting: String,
    pub held: i64,
}

// A source whose inbound declaration does not read is left out, so it never hides the others.
pub async fn held_secrets(app: &Arc<App>) -> Result<Vec<HeldSecret>> {
    let sealer = app.settings.shared_sealer();
    app.db
        .read(move |tx| {
            let mut found = Vec::new();
            for source in store::sources(tx)? {
                match check(tx, &source, &sealer) {
                    Ok(Check::Unreadable {
                        plugin, setting, ..
                    }) => {
                        let held = store::held_count(tx, &source)?;
                        match found.iter_mut().find(|known: &&mut HeldSecret| {
                            known.plugin == plugin && known.setting == setting
                        }) {
                            Some(known) => known.held += held,
                            None => found.push(HeldSecret {
                                plugin,
                                source,
                                setting,
                                held,
                            }),
                        }
                    }
                    Ok(_) => {}
                    Err(refused) => tracing::warn!(
                        error = %refused,
                        "The inbound declaration of a connector's plugin was not read"
                    ),
                }
            }
            Ok(found)
        })
        .await
}

pub(crate) fn any_held(tx: &Transaction<'_>) -> Result<bool> {
    Ok(!store::held_sources(tx)?.is_empty())
}

// Always takes the first row so an oversized delivery cannot stall the release.
fn chosen(rows: Vec<HeldRow>) -> Vec<HeldRow> {
    let mut taken = Vec::new();
    let mut charged: i64 = 0;
    for row in rows {
        if !taken.is_empty() && row.charge > CHARGE_TARGET.saturating_sub(charged) {
            break;
        }
        charged = charged.saturating_add(row.charge);
        taken.push(row);
    }
    taken
}

// A held row whose headers or body does not read under a gate is damaged: it is rejected, not checked.
struct Page {
    source: String,
    gate: Option<Gate>,
    rows: Vec<(HeldRow, Option<Vec<u8>>)>,
}

fn next_page(tx: &Transaction<'_>, sealer: &Sealer) -> Result<Option<Page>> {
    for source in store::held_sources(tx)? {
        let gate = match check(tx, &source, sealer) {
            Ok(Check::Signed(gate)) => Some(gate),
            Ok(Check::Open) => None,
            Ok(Check::Unreadable { .. }) => continue,
            Err(refused) => {
                tracing::warn!(
                    error = %refused,
                    "Held deliveries were not checked: the inbound declaration of their connector's plugin does not read"
                );
                continue;
            }
        };
        let mut rows = Vec::new();
        for row in chosen(store::held_page(tx, &source, BATCH)?) {
            let body = match gate {
                Some(_) => store::body_at(tx, row.seq)?,
                None => None,
            };
            rows.push((row, body));
        }
        return Ok(Some(Page { source, gate, rows }));
    }
    Ok(None)
}

fn still_checks(now: Check, gate: Option<&Gate>) -> bool {
    match (now, gate) {
        (Check::Signed(now), Some(gate)) => now.same_check(gate),
        (Check::Open, None) => true,
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Verified,
    Forged,
    Damaged,
}

fn verdict(gate: Option<&Gate>, row: &HeldRow, body: Option<&[u8]>) -> Verdict {
    let Some(gate) = gate else {
        return Verdict::Verified;
    };
    match (row.headers.as_deref(), body) {
        (Some(headers), Some(body)) if gate.verifies(body, headers) => Verdict::Verified,
        (Some(_), Some(_)) => Verdict::Forged,
        _ => Verdict::Damaged,
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Released {
    pub released: u64,
    pub rejected: u64,
}

// Verified off the writer, so the write checks the source's check is unchanged before it acts.
pub async fn release_held(app: &Arc<App>) -> Result<Released> {
    let mut total = Released::default();
    loop {
        let sealer = app.settings.shared_sealer();
        let Some(page) = app.db.read(move |tx| next_page(tx, &sealer)).await? else {
            return Ok(total);
        };
        let Page { source, gate, rows } = page;
        let checking = gate.clone();
        let verdicts: Vec<(HeldRow, Verdict)> = tokio::task::spawn_blocking(move || {
            rows.into_iter()
                .map(|(row, body)| {
                    let verdict = verdict(checking.as_ref(), &row, body.as_deref());
                    (row, verdict)
                })
                .collect()
        })
        .await
        .map_err(|_| Refusal::internal("held deliveries were not checked"))?;
        let (sealer, clock) = (app.settings.shared_sealer(), app.clock.clone());
        let done = app
            .db
            .write(Write::own(), move |tx| {
                if !still_checks(check(tx, &source, &sealer)?, gate.as_ref()) {
                    return Ok(None);
                }
                let at = clock.stamp();
                let mut released = 0;
                let (mut forged, mut damaged) = (0, Vec::new());
                for (row, verdict) in verdicts {
                    match verdict {
                        Verdict::Verified => {
                            released += u64::from(store::release(tx, row.seq)?);
                        }
                        Verdict::Forged => {
                            forged += u64::from(store::refuse_held(tx, row.seq, &at)?);
                        }
                        Verdict::Damaged => {
                            if store::refuse_held(tx, row.seq, &at)? {
                                damaged.push(row.id);
                            }
                        }
                    }
                }
                Ok(Some((released, forged, damaged)))
            })
            .await?;
        let Some((released, forged, damaged)) = done else {
            return Ok(total);
        };
        let rejected = forged + u64::try_from(damaged.len()).unwrap_or(u64::MAX);
        if released + rejected == 0 {
            return Ok(total);
        }
        for delivery in &damaged {
            tracing::warn!(
                delivery = %delivery,
                "A held delivery's stored headers or body do not read, so it was marked rejected"
            );
        }
        if forged > 0 {
            tracing::warn!(
                rejected = forged,
                "Held deliveries did not verify against the connector's signing secret and were marked rejected"
            );
        }
        total.released += released;
        total.rejected += rejected;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(charges: &[i64]) -> Vec<HeldRow> {
        charges
            .iter()
            .zip(1..)
            .map(|(charge, seq)| HeldRow {
                seq,
                id: seq.to_string(),
                headers: Some(Vec::new()),
                charge: *charge,
            })
            .collect()
    }

    fn seqs(rows: Vec<HeldRow>) -> Vec<i64> {
        rows.into_iter().map(|row| row.seq).collect()
    }

    #[test]
    fn a_page_takes_up_to_the_byte_target_and_always_its_first_row() {
        let half = CHARGE_TARGET / 2;
        assert_eq!(seqs(chosen(rows(&[half, half, 1]))), vec![1, 2]);
        assert_eq!(seqs(chosen(rows(&[CHARGE_TARGET + 1, 1]))), vec![1]);
    }
}
