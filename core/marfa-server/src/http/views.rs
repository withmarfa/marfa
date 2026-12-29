use std::sync::Arc;

use axum::extract::State;
use axum::http::{StatusCode, Uri};
use serde_json::{Map, Value};

use super::answer::{Answer, text_answer};
use super::body::Bag;
use super::items::{
    Named, Sent, check_item_id, fingerprint_of, invalid_field, keyed, missing_member, version_of,
};
use super::listing::{Params, display_only, whole_limit};
use super::query;
use crate::app::App;
use crate::app::access::Caller;
use crate::app::items::write::{self, Change, ViewChange};
use crate::app::query::{ViewPage, view_groups, view_items};
use crate::app::refusal::{Refusal, Result};
use crate::app::views::{SETTINGS, refuse_null, undeclared};
use marfa_rules::recurrence::Zone;

const VIEW_PAGE: i64 = 50;
const MAX_VIEW_PAGE: i64 = 200;

fn declared(sent: Map<String, Value>, allowed: &[&str]) -> Result<Map<String, Value>> {
    let unknown = undeclared(&sent, allowed);
    if unknown.is_empty() {
        return Ok(sent);
    }
    Err(Refusal::validation(format!(
        "The body names fields this operation does not take: {}.",
        unknown.join(", ")
    ))
    .with_detail("unknown_body_fields", unknown))
}

pub(super) fn creating(sent: Map<String, Value>) -> Result<ViewChange> {
    let settings = declared(sent, &SETTINGS)?;
    refuse_null(&settings)?;
    if !settings.contains_key("title") {
        return Err(missing_member("title"));
    }
    Ok(ViewChange::Create { settings })
}

pub(super) fn updating(id: String, sent: Map<String, Value>) -> Result<ViewChange> {
    let mut allowed = SETTINGS.to_vec();
    allowed.extend(["version", "fingerprint"]);
    let mut settings = declared(sent, &allowed)?;
    if !settings.contains_key("version") {
        return Err(missing_member("version"));
    }
    let version = version_of(&settings)?.unwrap_or_default();
    let fingerprint = fingerprint_of(&settings, "fingerprint", "version")?;
    settings.remove("version");
    settings.remove("fingerprint");
    let clear = if settings.get("group").is_some_and(Value::is_null) {
        settings.remove("group");
        vec!["group".to_string()]
    } else {
        Vec::new()
    };
    refuse_null(&settings)?;
    if settings.is_empty() && clear.is_empty() {
        return Err(Refusal::validation("Name at least one setting to change."));
    }
    Ok(ViewChange::Update {
        id,
        settings,
        clear,
        version,
        fingerprint,
    })
}

pub async fn create(State(app): State<Arc<App>>, caller: Caller, sent: Sent) -> Answer {
    caller.require_view_write()?;
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        query::only(&uri, &[])?;
        let change = creating(body.object(Bag::Properties)?)?;
        write::run(&door, &who, claim, Change::View(change)).await
    })
    .await
}

pub async fn update(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    sent: Sent,
) -> Answer {
    caller.require_view_write()?;
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        query::only(&uri, &[])?;
        let sent = body.object(Bag::Properties)?;
        check_item_id(&id)?;
        let change = updating(id, sent)?;
        write::run(&door, &who, claim, Change::View(change)).await
    })
    .await
}

pub async fn delete(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    sent: Sent,
) -> Answer {
    caller.require_view_write()?;
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, _| async move {
        query::only(&uri, &[])?;
        check_item_id(&id)?;
        write::run(&door, &who, claim, Change::View(ViewChange::Delete { id })).await
    })
    .await
}

pub async fn items(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    uri: Uri,
) -> Answer {
    caller.require_reach()?;
    let params = Params::read(&uri, &["limit", "cursor", "include"], false)?;
    check_item_id(&id)?;
    let page = ViewPage {
        id,
        limit: whole_limit(&params, VIEW_PAGE, MAX_VIEW_PAGE)?,
        cursor: params.one("cursor")?.map(str::to_string),
        include: display_only(&params)?,
    };
    let answer = view_items(&app, &caller, page).await?;
    Ok(text_answer(StatusCode::OK, answer))
}

pub async fn groups(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    uri: Uri,
) -> Answer {
    caller.require_reach()?;
    let params = Params::read(&uri, &["time_zone"], false)?;
    check_item_id(&id)?;
    let zone = match params.one("time_zone")? {
        None => Zone::UTC,
        Some(name) => Zone::named(name).ok_or_else(|| {
            invalid_field(
                "time_zone",
                format!("time_zone {name:?} is not an IANA time zone name, such as Europe/Paris."),
            )
        })?,
    };
    let answer = view_groups(&app, &caller, id, zone).await?;
    Ok(text_answer(StatusCode::OK, answer))
}
