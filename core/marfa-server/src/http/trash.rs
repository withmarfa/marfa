use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::Response;
use marfa_rules::filter::MAX_LIST_VALUES;
use marfa_rules::{fingerprint, validation};
use serde_json::{Map, Value, json};

use super::answer::{Answer, text_answer};
use super::body::{Bag, JsonBody, only_declared};
use super::items::{
    Named, Sent, check_item_id, finished, invalid_field, keyed, missing_member, named_base,
    named_version, text_of,
};
use super::query;
use crate::app::App;
use crate::app::access::{Caller, Permission};
use crate::app::base::Base;
use crate::app::items::write::{self, Change, OwnerAct, TrashEntry};
use crate::app::items::{self, Listing};
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::types::{check_id, missing_field};

const STATES: [&str; 3] = ["active", "archived", "trashed"];
const TRANSITION_FIELDS: [&str; 2] = ["state", "from"];
const PREVIEW_FIELDS: [&str; 1] = ["ids"];
const TRASH_FIELDS: [&str; 2] = ["ids", "digest"];
const TRASH_NAMED_FIELDS: [&str; 1] = ["items"];
const NAMED_FIELDS: [&str; 4] = ["id", "version", "fingerprint", "from"];
const MAX_TRASH_IDS: usize = 20;
const MAX_QUERY_CHARS: usize = 500;
const SUMMARIES_PAGE: i64 = 50;
const BIN_PAGE: i64 = 25;
const MAX_PAGE: i64 = 200;
const DIGEST_CHARS: usize = 64;

pub async fn transition(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    sent: Sent,
) -> Answer {
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        let base = named_base(&uri)?;
        let sent = only_declared(body.object(Bag::Whole)?, &TRANSITION_FIELDS)?;
        check_item_id(&id)?;
        let Some(state) = text_of(&sent, "state")? else {
            return Err(missing_member("state"));
        };
        if !STATES.contains(&state.as_str()) {
            return Err(invalid_field(
                "/state",
                "state is active, archived or trashed.",
            ));
        }
        let from = text_of(&sent, "from")?;
        if from.as_deref().is_some_and(|from| !STATES.contains(&from)) {
            return Err(invalid_field(
                "/from",
                "from is active, archived or trashed.",
            ));
        }
        let change = Change::Transition {
            id,
            state,
            from,
            base,
        };
        write::run(&door, &who, claim, change).await
    })
    .await
}

pub async fn delete(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    uri: Uri,
    sent: Sent,
) -> Answer {
    if caller.is_local() {
        return Ok(owner_act(&app, &caller, id, &uri, OwnerAct::Trash).await?);
    }
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, _| async move {
        let base = named_base(&uri)?;
        check_item_id(&id)?;
        write::run(&door, &who, claim, Change::Delete { id, base }).await
    })
    .await
}

pub async fn restore(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    uri: Uri,
    sent: Sent,
) -> Answer {
    if caller.is_local() {
        return Ok(owner_act(&app, &caller, id, &uri, OwnerAct::Restore).await?);
    }
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, _| async move {
        let base = named_base(&uri)?;
        check_item_id(&id)?;
        write::run(&door, &who, claim, Change::Restore { id, base }).await
    })
    .await
}

pub async fn purge(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    uri: Uri,
    sent: Sent,
) -> Answer {
    if caller.is_local() {
        return Ok(owner_act(&app, &caller, id, &uri, OwnerAct::Purge).await?);
    }
    caller.require_purge_door()?;
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, _| async move {
        let base = named_base(&uri)?;
        check_item_id(&id)?;
        write::run(&door, &who, claim, Change::Purge { id, base }).await
    })
    .await
}

fn trash_ids(sent: &Map<String, Value>) -> Result<Vec<String>> {
    let Some(named) = sent.get("ids") else {
        return Err(missing_member("ids"));
    };
    let Some(named) = named.as_array() else {
        return Err(invalid_field("/ids", "ids must be a list of item IDs."));
    };
    if named.is_empty() || named.len() > MAX_TRASH_IDS {
        return Err(invalid_field(
            "/ids",
            format!("ids names from 1 to {MAX_TRASH_IDS} items."),
        ));
    }
    let mut seen = HashSet::new();
    let mut ids = Vec::with_capacity(named.len());
    for (index, id) in named.iter().enumerate() {
        let Some(id) = id.as_str() else {
            return Err(invalid_field("/ids", "ids must be a list of item IDs."));
        };
        if validation::id("ids", id).is_err() {
            return Err(
                Refusal::new(Code::InvalidId, format!("Invalid item ID: {id}"))
                    .with_detail("field", "ids")
                    .with_error(&format!("/ids/{index}"), "Invalid item ID."),
            );
        }
        if seen.insert(id) {
            ids.push(id.to_string());
        }
    }
    Ok(ids)
}

pub async fn preview(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    let sent = body.object(&PREVIEW_FIELDS).await?;
    let ids = trash_ids(&sent)?;
    let answer = items::trash_preview(&app, &caller, ids).await?;
    Ok(text_answer(StatusCode::OK, answer))
}

fn digest_of(sent: &Map<String, Value>) -> Result<Option<String>> {
    let digest = text_of(sent, "digest")?;
    if let Some(digest) = &digest
        && !(digest.len() == DIGEST_CHARS
            && digest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
    {
        return Err(invalid_field(
            "/digest",
            "digest must be a SHA-256 hash in hex.",
        ));
    }
    Ok(digest)
}

pub async fn trash(State(app): State<Arc<App>>, caller: Caller, sent: Sent) -> Answer {
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        query::only(&uri, &[])?;
        let sent = only_declared(body.object(Bag::Whole)?, &TRASH_FIELDS)?;
        let ids = trash_ids(&sent)?;
        let digest = digest_of(&sent)?;
        write::run(&door, &who, claim, Change::Trash { ids, digest }).await
    })
    .await
}

fn named_items(sent: &Map<String, Value>) -> Result<Vec<TrashEntry>> {
    let unread = || invalid_field("/items", "items must be a list of objects with an id.");
    let Some(listed) = sent.get("items") else {
        return Err(missing_member("items"));
    };
    let Some(listed) = listed.as_array() else {
        return Err(unread());
    };
    if listed.is_empty() || listed.len() > MAX_TRASH_IDS {
        return Err(invalid_field(
            "/items",
            format!("items names from 1 to {MAX_TRASH_IDS} items."),
        ));
    }
    let mut named: Vec<TrashEntry> = Vec::with_capacity(listed.len());
    for entry in listed {
        let Value::Object(entry) = entry else {
            return Err(unread());
        };
        let entry = only_declared(entry.clone(), &NAMED_FIELDS)?;
        let id = entry.get("id").and_then(Value::as_str).ok_or_else(unread)?;
        check_item_id(id)?;
        let version = match entry.get("version") {
            None => None,
            Some(value) => Some(value.as_i64().filter(|version| *version > 0).ok_or_else(
                || invalid_field("/items", "version must be a positive whole number."),
            )?),
        };
        let fingerprint = match entry.get("fingerprint") {
            None => None,
            Some(value) => Some(value.as_str().and_then(fingerprint::parse).ok_or_else(|| {
                invalid_field(
                    "/items",
                    "fingerprint is the scheme number 1, a colon and 64 lowercase hexadecimal \
                     digits.",
                )
            })?),
        };
        let base = match (version, fingerprint) {
            (None, Some(_)) => {
                return Err(invalid_field(
                    "/items",
                    "fingerprint names the content of the version beside it, so it needs a \
                     version.",
                ));
            }
            (None, None) => None,
            (Some(version), fingerprint) => Some(Base {
                version,
                fingerprint,
            }),
        };
        let from = match entry.get("from") {
            None => None,
            Some(value) => Some(
                value
                    .as_str()
                    .filter(|from| matches!(*from, "active" | "archived"))
                    .ok_or_else(|| invalid_field("/items", "from is active or archived."))?
                    .to_string(),
            ),
        };
        match named.iter().find(|held| held.id == id) {
            None => named.push(TrashEntry {
                id: id.to_string(),
                base,
                from,
            }),
            Some(held) if held.base != base || held.from != from => {
                return Err(invalid_field(
                    "/items",
                    "items names one item with two versions, two fingerprints or two states.",
                ));
            }
            Some(_) => {}
        }
    }
    Ok(named)
}

pub async fn trash_named(State(app): State<Arc<App>>, caller: Caller, sent: Sent) -> Answer {
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        query::only(&uri, &[])?;
        let sent = only_declared(body.object(Bag::Whole)?, &TRASH_NAMED_FIELDS)?;
        let named = named_items(&sent)?;
        write::run(&door, &who, claim, Change::TrashNamed { named }).await
    })
    .await
}

pub(super) fn limit_of(uri: &Uri, page: i64) -> Result<i64> {
    let named = query::pairs(uri)?
        .into_iter()
        .find(|(name, _)| name == "limit");
    let Some((_, limit)) = named else {
        return Ok(page);
    };
    limit
        .parse()
        .ok()
        .filter(|limit| (1..=MAX_PAGE).contains(limit))
        .ok_or_else(|| {
            invalid_field(
                "limit",
                format!("limit is a whole number from 1 to {MAX_PAGE}."),
            )
        })
}

pub(super) fn named_in(uri: &Uri, field: &str) -> Result<Option<String>> {
    Ok(query::pairs(uri)?
        .into_iter()
        .find(|(name, _)| name == field)
        .map(|(_, value)| value))
}

fn ids_of(uri: &Uri) -> Result<Option<BTreeSet<String>>> {
    let Some(named) = query::text(uri, "ids")? else {
        return Ok(None);
    };
    let ids: BTreeSet<String> = named
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();
    if ids.is_empty() || ids.len() > MAX_LIST_VALUES {
        return Err(invalid_field(
            "ids",
            format!("ids names from 1 to {MAX_LIST_VALUES} items."),
        ));
    }
    if let Some(id) = ids.iter().find(|id| validation::id("ids", id).is_err()) {
        return Err(invalid_field("ids", format!("{id} is not an item ID.")));
    }
    Ok(Some(ids))
}

fn listing_of(uri: &Uri, page: i64) -> Result<Listing> {
    let type_id = named_in(uri, "type")?;
    if let Some(type_id) = &type_id {
        check_id(type_id, "type")?;
    }
    let q = named_in(uri, "q")?.unwrap_or_default();
    if q.chars().count() > MAX_QUERY_CHARS {
        return Err(invalid_field(
            "q",
            format!("q holds at most {MAX_QUERY_CHARS} characters."),
        ));
    }
    Ok(Listing {
        type_id,
        ids: None,
        q,
        limit: limit_of(uri, page)?,
        cursor: named_in(uri, "cursor")?,
    })
}

pub async fn summaries(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Answer {
    caller.require_reach()?;
    query::only(&uri, &["type", "q", "limit", "cursor"])?;
    let listing = listing_of(&uri, SUMMARIES_PAGE)?;
    let answer = items::summaries(&app, &caller, listing).await?;
    Ok(text_answer(StatusCode::OK, answer))
}

pub async fn bin(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Answer {
    caller.require(Permission::ItemsPurge)?;
    query::only(&uri, &["type", "ids", "q", "limit", "cursor"])?;
    let listing = Listing {
        ids: ids_of(&uri)?,
        ..listing_of(&uri, BIN_PAGE)?
    };
    let answer = items::bin(&app, &caller, listing).await?;
    Ok(text_answer(StatusCode::OK, answer))
}

/// What the owner may be told of a change that did not happen: nothing the
/// row's fields, a type or a key could have put in a message.
fn safe(refusal: Refusal) -> Refusal {
    if refusal.commit_failed {
        if refusal.code == Code::InsufficientStorage {
            return refusal;
        }
        return Refusal::new(
            Code::InternalError,
            "The change may have completed, but its result could not be confirmed. Read the \
             item again before trying again.",
        )
        .with_detail("write_outcome", "unknown");
    }
    let message = match refusal.code {
        Code::InvalidTransition => "This item is no longer in the required state. Read it again.",
        Code::EdgeConstraintViolation => {
            "Another item prevents this item from moving to the trash."
        }
        Code::ItemNotFound => "This item is no longer available.",
        _ => "The change could not be completed. Read the item again before trying again.",
    };
    Refusal::new(refusal.code, message)
}

async fn owner_act(
    app: &Arc<App>,
    caller: &Caller,
    id: String,
    uri: &Uri,
    act: OwnerAct,
) -> std::result::Result<Response, Refusal> {
    caller.require_local()?;
    let Some(version) = named_version(uri)? else {
        return Err(missing_field("version").with_error("version", "Required."));
    };
    check_item_id(&id)?;
    let change = Change::Owner { act, id, version };
    match write::run(app, caller, None, change).await {
        Ok(done) => Ok(finished(done)),
        Err(refusal) => Err(safe(refusal)),
    }
}

/// Each row is purged at the version the page read, in a write of its own so that other
/// requests pass between pages. A row already gone is not a failure.
pub async fn empty(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Answer {
    caller.require(Permission::ItemsPurge)?;
    query::only(&uri, &["cursor"])?;
    let listing = Listing {
        type_id: None,
        ids: None,
        q: String::new(),
        limit: MAX_PAGE,
        cursor: named_in(&uri, "cursor")?,
    };
    let (selected, mut next_cursor) = items::bin_selection(&app, &caller, listing).await?;
    let mut purged = 0;
    let mut taken: HashSet<String> = HashSet::new();
    let mut failures = Vec::new();
    for (id, version) in selected {
        if taken.contains(&id) {
            continue;
        }
        match write::purge_owned(&app, &caller, id.clone(), version).await {
            Ok((done, removed)) if done.status == 200 => {
                purged += removed.len();
                taken.extend(removed);
            }
            Ok(_) => failures.push(json!({
                "id": id,
                "code": Code::VersionConflict.wire(),
                "message": "This item changed and was kept.",
            })),
            Err(refusal) if refusal.code == Code::ItemNotFound && !refusal.commit_failed => {}
            Err(refusal) => {
                let safe = safe(refusal);
                let unknown = safe.details.is_some();
                let mut failure = json!({
                    "id": id,
                    "code": safe.code.wire(),
                    "message": safe.message,
                });
                if let Some(details) = safe.details {
                    failure["details"] = Value::Object(*details);
                }
                failures.push(failure);
                if unknown {
                    next_cursor = None;
                    break;
                }
            }
        }
    }
    let answer = json!({ "purged": purged, "failures": failures, "next_cursor": next_cursor });
    Ok(text_answer(StatusCode::OK, answer.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unconfirmed(code: Code) -> Refusal {
        Refusal {
            commit_failed: true,
            ..Refusal::new(code, "text from below")
        }
        .with_detail("write_outcome", "unknown")
    }

    #[test]
    fn a_commit_a_full_volume_turned_away_stays_a_507_with_its_outcome() {
        let told = safe(unconfirmed(Code::InsufficientStorage));
        assert_eq!(told.code, Code::InsufficientStorage);
        assert_eq!(told.code.status(), 507);
        assert_eq!(told.details.unwrap()["write_outcome"], "unknown");
    }

    #[test]
    fn any_other_failed_commit_is_a_500_with_its_outcome_and_no_text_from_below() {
        let told = safe(unconfirmed(Code::InternalError));
        assert_eq!(told.code, Code::InternalError);
        assert!(!told.message.contains("text from below"));
        assert_eq!(told.details.unwrap()["write_outcome"], "unknown");
    }
}
