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
                    Ok(Check::Unreadable { plugin, setting }) => {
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

struct Page {
    source: String,
    gate: Option<Gate>,
    rows: Vec<(HeldRow, Vec<u8>)>,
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
                Some(_) => store::body_at(tx, row.seq)?
                    .ok_or_else(|| Refusal::internal("a held delivery has no body"))?,
                None => Vec::new(),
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
        let verdicts: Vec<(i64, bool)> = tokio::task::spawn_blocking(move || {
            rows.into_iter()
                .map(|(row, body)| {
                    let verified = checking
                        .as_ref()
                        .is_none_or(|gate| gate.verifies(&body, &row.headers));
                    (row.seq, verified)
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
                let mut done = Released::default();
                for (seq, verified) in verdicts {
                    if verified {
                        done.released += u64::from(store::release(tx, seq)?);
                    } else {
                        done.rejected += u64::from(store::refuse_held(tx, seq, &at)?);
                    }
                }
                Ok(Some(done))
            })
            .await?;
        let Some(done) = done.filter(|done| done.released + done.rejected > 0) else {
            return Ok(total);
        };
        if done.rejected > 0 {
            tracing::warn!(
                rejected = done.rejected,
                "Held deliveries did not verify against the connector's signing secret and were marked rejected"
            );
        }
        total.released += done.released;
        total.rejected += done.rejected;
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
                headers: Vec::new(),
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
