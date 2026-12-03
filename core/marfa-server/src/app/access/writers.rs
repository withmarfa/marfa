use rusqlite::Transaction;

use super::{Caller, Level, standing_key};
use crate::app::refusal::Result;
use crate::app::{keys, oauth, sources};

impl Caller {
    /// Whether an item write may name `source`: one it holds, or an import source nothing holds.
    pub fn may_name_source(&self, tx: &Transaction<'_>, source: &str, at: &str) -> Result<bool> {
        Ok(self.holds_source(source)
            || (sources::names_import(source)
                && self.names_imports()
                && !sources::import_held(tx, source, at)?))
    }

    fn may_create(
        &self,
        tx: &Transaction<'_>,
        type_id: &str,
        source: &str,
        at: &str,
    ) -> Result<bool> {
        Ok(self.require_reach().is_ok()
            && self
                .require_item_type(type_id, source, Level::Write)
                .is_ok()
            && sources::check_import(source, type_id).is_ok()
            && self.may_name_source(tx, source, at)?
            && self.levers()?.admits(type_id, source))
    }
}

// A stored value that does not read signs nothing in, so it writes nothing; it must not stop the
// owner changing the rule.
fn readable(credential: Result<Option<Caller>>, id: &str) -> Result<Option<Caller>> {
    match credential {
        Err(refused) if refused.unread => {
            tracing::warn!(
                credential = id,
                "A credential has a stored value that does not read, so it counts as no writer"
            );
            Ok(None)
        }
        other => other,
    }
}

fn live_key(tx: &Transaction<'_>, id: &str, at: &str) -> Result<Option<Caller>> {
    keys::live_by_id(tx, id, at)?
        .map(|key| Ok(Caller::Key(Box::new(standing_key(tx, key)?))))
        .transpose()
}

/// The types of `types` that no live key or standing app grant may create an item of under a
/// source in `from`, by the levers as `tx` holds them.
pub fn types_without_writer(
    tx: &Transaction<'_>,
    types: &[String],
    from: &[String],
    at: &str,
) -> Result<Vec<String>> {
    let mut left: Vec<String> = Vec::new();
    for type_id in types {
        if !left.contains(type_id) {
            left.push(type_id.clone());
        }
    }
    let keys = keys::unrevoked_ids(tx)?.into_iter().map(|id| (id, false));
    let grants = oauth::store::standing_grant_ids(tx)?
        .into_iter()
        .map(|id| (id, true));
    for (id, is_grant) in keys.chain(grants) {
        if left.is_empty() {
            break;
        }
        let credential = if is_grant {
            oauth::grant_caller(tx, &id)
        } else {
            live_key(tx, &id, at)
        };
        let Some(caller) = readable(credential, &id)? else {
            continue;
        };
        let mut unwritten = Vec::new();
        for type_id in left {
            let mut written = false;
            for source in from {
                if caller.may_create(tx, &type_id, source, at)? {
                    written = true;
                    break;
                }
            }
            if !written {
                unwritten.push(type_id);
            }
        }
        left = unwritten;
    }
    Ok(left)
}
