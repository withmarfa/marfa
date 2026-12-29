//! `device/rows-judged-by-batches`.

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;

use marfa_rules::time;
use serde_json::Value;

use super::Receipt;
use crate::http::Http;
use crate::{Result, store};

/// The shortest time a server keeps a batch (`tables/log-retention`).
const KEPT_MILLIS: i64 = 24 * 60 * 60 * 1000;

const PAGE: &str = "1000";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Logged {
    Held,
    Lost,
    /// The log does not reach back to the batch, or could not be read.
    Unsaid,
}

/// What a table's change log said of the batches it was asked about.
#[derive(Default)]
pub(crate) struct Log(Option<HashMap<String, Logged>>);

impl Log {
    pub(super) fn says(&self, batch: &str) -> Logged {
        match &self.0 {
            // A batch answered since the log was read is the server's of now.
            Some(judged) => judged.get(batch).copied().unwrap_or(Logged::Held),
            None => Logged::Unsaid,
        }
    }

    /// For a table the server does not have, so it has no log of it. A write no hydration has passed waits for the stream that shows it or finds the restore (`device/rows-answered-since-hydration`).
    pub(super) fn of_absent(receipts: &[Receipt]) -> Self {
        let judged = receipts.iter().filter(|one| one.seen || one.passed);
        Self(Some(
            judged
                .map(|one| (one.batch.clone(), Logged::Unsaid))
                .collect(),
        ))
    }

    #[cfg(test)]
    pub(crate) fn of(judged: &[(&str, Logged)]) -> Self {
        let judged = judged
            .iter()
            .map(|(batch, says)| (batch.to_string(), *says));
        Self(Some(judged.collect()))
    }
}

pub(super) fn read(
    http: &Http,
    stop: &AtomicBool,
    item: &str,
    table: &str,
    asked: &[&Receipt],
) -> Result<Log> {
    let mut judged: HashMap<String, Logged> = asked
        .iter()
        .map(|receipt| (receipt.batch.clone(), Logged::Unsaid))
        .collect();
    let mut left = judged.len();
    let oldest = asked.iter().filter_map(|asked| time::read(&asked.at).ok());
    let oldest = oldest.min().unwrap_or(i64::MIN);
    let mut reached = i64::MAX;
    let mut cursor: Option<String> = None;
    while left > 0 {
        crate::catch_up::refuse_if_stopped(stop)?;
        let mut params = vec![("limit", PAGE)];
        params.extend(cursor.as_deref().map(|cursor| ("cursor", cursor)));
        let page = crate::restored::heard(http.table_batches(item, table, &params))?.flatten();
        let Some(Value::Array(batches)) = page.as_ref().and_then(|page| page.get("data")) else {
            return Ok(Log(None));
        };
        // A server's clock can step back, so the page after the first to pass the oldest answer is read too.
        let passed = reached < oldest;
        for batch in batches {
            let text = |key: &str| batch.get(key).and_then(Value::as_str).unwrap_or_default();
            if let Some(says) = judged.get_mut(text("id"))
                && *says != Logged::Held
            {
                *says = Logged::Held;
                left -= 1;
            }
            reached = time::read(text("at")).map_or(reached, |at| reached.min(at));
        }
        cursor = page
            .as_ref()
            .and_then(|page| page.get("next_cursor"))
            .and_then(Value::as_str)
            .map(str::to_string);
        if passed || cursor.is_none() {
            break;
        }
    }
    let now = store::now_millis();
    for receipt in asked {
        let says = judged.get_mut(&receipt.batch);
        if let (Some(says @ Logged::Unsaid), Ok(at)) = (says, time::read(&receipt.at))
            && (reached < at || now.saturating_sub(at.min(receipt.answered_at)) < KEPT_MILLIS)
        {
            *says = Logged::Lost;
        }
    }
    Ok(Log(Some(judged)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::restored_rows::Effect;
    use crate::scripted::{Scripted, json as answer, refusal};

    const PATH: &str = "/items/item/tables/steps/batches";
    const HOUR: i64 = 60 * 60 * 1000;

    fn receipt(batch: &str, at: i64, answered_at: i64) -> Receipt {
        Receipt {
            id: "r".into(),
            batch: batch.into(),
            at: time::written(at),
            answered_at,
            seen: false,
            passed: false,
            effect: Effect::Delete,
            fingerprint: None,
            undoes: None,
        }
    }

    #[test]
    fn a_batch_is_lost_only_where_the_log_reaches_back_past_it() {
        let now = store::now_millis();
        let (recent, old) = (now - HOUR, now - 48 * HOUR);
        let page = |batches: &[(&str, i64)], next: Option<&str>| {
            let data: Vec<Value> = batches
                .iter()
                .map(|(id, at)| json!({ "id": id, "at": time::written(*at) }))
                .collect();
            answer(
                200,
                &json!({ "data": data, "next_cursor": next }).to_string(),
            )
        };
        let mine = |at: i64, answered_at: i64| receipt("mine", at, answered_at);
        for (case, asked, pages, says, reads) in [
            (
                "listed on the first page of many",
                mine(old, old),
                vec![page(&[("later", recent), ("mine", old)], Some("more"))],
                Logged::Held,
                1,
            ),
            (
                "listed behind a batch from before the server's clock stepped back",
                mine(old, old),
                vec![
                    page(&[("later", old - HOUR)], Some("more")),
                    page(&[("mine", old)], Some("more")),
                ],
                Logged::Held,
                2,
            ),
            (
                "missing between a later and an earlier one, read one page past it",
                mine(old, old),
                vec![
                    page(&[("later", recent)], Some("more")),
                    page(&[("earlier", old - 1)], Some("more")),
                    page(&[("first", old - 2)], Some("more")),
                    page(&[], None),
                ],
                Logged::Lost,
                3,
            ),
            (
                "missing from a log that ends after it, answered in the last day",
                mine(recent, recent),
                vec![page(&[("later", now)], None)],
                Logged::Lost,
                1,
            ),
            (
                "missing from a log that ends after it, answered before",
                mine(old, old),
                vec![page(&[("later", recent)], None)],
                Logged::Unsaid,
                1,
            ),
            (
                "answered before, and again since from the server's record of its key",
                mine(old, recent),
                vec![page(&[], None)],
                Logged::Unsaid,
                1,
            ),
            (
                "of an item in the bin",
                mine(recent, recent),
                vec![refusal(404, "item_not_found")],
                Logged::Unsaid,
                1,
            ),
        ] {
            let server = Scripted::start();
            let core = crate::stop_tests::copy(&server);
            server.on(PATH, pages);
            let stop = AtomicBool::new(false);
            let log = read(core.http().unwrap(), &stop, "item", "steps", &[&asked]).unwrap();
            assert_eq!(log.says("mine"), says, "{case}");
            assert_eq!(server.seen(PATH).len(), reads, "{case}");
        }
    }
}
