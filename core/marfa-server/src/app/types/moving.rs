use std::sync::Arc;

use arc_swap::ArcSwap;
use marfa_rules::type_move::{self, Holder, Reason};
use rusqlite::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::write::subtypes_of;
use super::{check_id, digest, not_found};
use crate::app::access::{Caller, Level, Setting};
use crate::app::catalog::{self, Catalog, Snapshot};
use crate::app::idempotency::{self, Claim, Need};
use crate::app::items::write::{Change, apply_server_own};
use crate::app::jobs::{self, Action, Queued};
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::unit::Unit;
use crate::app::{App, items, keys, oauth, query, webhooks};

const FOLDER_TYPE: &str = "system.folder";

#[derive(Debug)]
pub struct Move {
    pub to: String,
    pub properties: Option<Map<String, Value>>,
    pub dry_run: bool,
    pub confirm: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    kind: String,
    id: String,
    field: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    NotPermitted,
    FilterTerm,
    PlacementConflict,
    Subtypes,
}

impl Why {
    const fn word(self) -> &'static str {
        match self {
            Why::NotPermitted => "not_permitted",
            Why::FilterTerm => "filter_term",
            Why::PlacementConflict => "placement_conflict",
            Why::Subtypes => "subtypes",
        }
    }

    const fn message(self) -> &'static str {
        match self {
            Why::NotPermitted => {
                "This credential can't change this setting. Change it with a credential that can, then move."
            }
            Why::FilterTerm => {
                "Its filter tests the type in a way a move can't rewrite. Change the filter, then move."
            }
            Why::PlacementConflict => {
                "It places the two types in different directories. Give them one directory, then move."
            }
            Why::Subtypes => {
                "Its type filter names a type with subtypes, and one filter can't name both types. Change the filter, then move."
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Named {
    kind: &'static str,
    id: String,
    shown: bool,
    field: &'static str,
    why: Option<Why>,
    error: Option<Value>,
}

impl Named {
    fn is_among(&self, only: Option<&[Listed]>) -> bool {
        only.is_none_or(|only| {
            only.iter().any(|listed| {
                listed.kind == self.kind && listed.id == self.id && listed.field == self.field
            })
        })
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("kind".into(), json!(self.kind));
        if self.shown {
            out.insert("id".into(), json!(self.id));
        }
        out.insert("field".into(), json!(self.field));
        if let Some(why) = self.why {
            out.insert("reason".into(), json!(why.word()));
            out.insert("message".into(), json!(why.message()));
        }
        if let Some(error) = &self.error {
            out.insert("error".into(), error.clone());
        }
        Value::Object(out)
    }
}

enum Rewrite {
    Settings {
        id: String,
        settings: Map<String, Value>,
    },
    Webhook {
        id: String,
    },
}

impl Rewrite {
    fn id(&self) -> &str {
        match self {
            Rewrite::Settings { id, .. } | Rewrite::Webhook { id } => id,
        }
    }
}

struct Plan {
    subtypes: bool,
    named: Vec<Named>,
    left: Vec<Named>,
    rewrites: Vec<Rewrite>,
}

impl Plan {
    fn blocked(&self) -> bool {
        self.named.iter().any(|named| named.why.is_some())
    }

    fn blocks(&self, id: &str) -> bool {
        self.named
            .iter()
            .any(|named| named.id == id && named.why.is_some())
    }

    fn leave(&mut self, id: &str, refusal: &Refusal) {
        let error = refusal_entry(refusal);
        let refused = self.named.extract_if(.., |named| named.id == id);
        self.left.extend(refused.map(|named| Named {
            error: Some(error.clone()),
            ..named
        }));
    }

    fn settings(&self) -> Value {
        Value::Array(self.named.iter().map(Named::to_json).collect())
    }

    fn left(&self) -> Value {
        Value::Array(self.left.iter().map(Named::to_json).collect())
    }

    fn listed(&self) -> Vec<Listed> {
        self.named
            .iter()
            .map(|named| Listed {
                kind: named.kind.to_string(),
                id: named.id.clone(),
                field: named.field.to_string(),
            })
            .collect()
    }

    fn refusal(&self, from: &str, of: Option<&str>) -> Refusal {
        Refusal::new(
            Code::TypeMoveBlocked,
            format!(
                "A folder, view or webhook names \"{from}\" in a way the move can't rewrite. Change each setting listed, then move."
            ),
        )
        .with_detail(
            "settings",
            Value::Array(
                self.named
                    .iter()
                    .filter(|named| named.why.is_some() && of.is_none_or(|id| named.id == id))
                    .map(Named::to_json)
                    .collect(),
            ),
        )
    }
}

fn holder_of(type_id: &str) -> (Holder, &'static str) {
    if type_id == FOLDER_TYPE {
        (Holder::Folder, "folder")
    } else {
        (Holder::View, "view")
    }
}

fn setting_of(holder: Holder) -> Setting<'static> {
    match holder {
        Holder::Folder => Setting::Folder,
        Holder::View => Setting::View,
    }
}

fn settings_of(item: &items::Item) -> Result<Map<String, Value>> {
    match serde_json::from_str(&item.properties) {
        Ok(Value::Object(settings)) => Ok(settings),
        _ => Err(Refusal::internal(
            "a folder's or view's settings did not read",
        )),
    }
}

fn keeping(
    held: &Map<String, Value>,
    moved: &Map<String, Value>,
    fields: &[&str],
) -> Map<String, Value> {
    let mut out = held.clone();
    for field in fields {
        match field.split_once('.') {
            Some((outer, inner)) => {
                if let Some(value) = moved.get(outer).and_then(|moved| moved.get(inner))
                    && let Some(Value::Object(target)) = out.get_mut(outer)
                {
                    target.insert(inner.to_string(), value.clone());
                }
            }
            None => {
                if let Some(value) = moved.get(*field) {
                    out.insert((*field).to_string(), value.clone());
                }
            }
        }
    }
    out
}

// With `only`, a setting it does not hold is left, and blocks nothing.
fn plan(
    tx: &Transaction<'_>,
    caller: &Caller,
    from: &str,
    to: &str,
    only: Option<&[Listed]>,
) -> Result<Plan> {
    let subtypes = !subtypes_of(tx, from)?.is_empty();
    let mut plan = Plan {
        subtypes,
        named: Vec::new(),
        left: Vec::new(),
        rewrites: Vec::new(),
    };
    for item in items::settings(tx)? {
        let (holder, kind) = holder_of(&item.type_id);
        let held = settings_of(&item)?;
        let moved = type_move::settings(holder, &held, from, to, subtypes);
        if moved.named.is_empty() {
            continue;
        }
        let setting = setting_of(holder);
        let changes = caller.may_change_setting(setting);
        let shown = caller.may_read_setting(setting);
        let mut taken = Vec::new();
        for named in &moved.named {
            let why = match named.reason {
                _ if !changes => Some(Why::NotPermitted),
                Some(Reason::FilterTerm) => Some(Why::FilterTerm),
                Some(Reason::PlacementConflict) => Some(Why::PlacementConflict),
                None => None,
            };
            let entry = Named {
                kind,
                id: item.id.clone(),
                shown,
                field: named.field,
                why,
                error: None,
            };
            if entry.is_among(only) {
                taken.push(named.field);
                plan.named.push(entry);
            } else {
                plan.left.push(entry);
            }
        }
        if !taken.is_empty() {
            plan.rewrites.push(Rewrite::Settings {
                settings: keeping(&held, &moved.settings, &taken),
                id: item.id,
            });
        }
    }
    for hook in webhooks::naming_type(tx, from)? {
        let setting = Setting::Webhook(&hook.maker);
        let why = if !caller.may_change_setting(setting) {
            Some(Why::NotPermitted)
        } else if subtypes {
            Some(Why::Subtypes)
        } else {
            None
        };
        let entry = Named {
            kind: "webhook",
            id: hook.id.clone(),
            shown: caller.may_read_setting(setting),
            field: "type_filter",
            why,
            error: None,
        };
        if entry.is_among(only) {
            plan.named.push(entry);
            plan.rewrites.push(Rewrite::Webhook { id: hook.id });
        } else {
            plan.left.push(entry);
        }
    }
    Ok(plan)
}

pub(super) fn naming(
    tx: &Transaction<'_>,
    caller: &Caller,
    type_id: &str,
    dropping: &[String],
) -> Result<Value> {
    let mut named = Vec::new();
    for item in items::settings(tx)? {
        let (holder, kind) = holder_of(&item.type_id);
        let shown = caller.may_read_setting(setting_of(holder));
        for field in type_move::names(holder, &settings_of(&item)?, type_id) {
            named.push(Named {
                kind,
                id: item.id.clone(),
                shown,
                field,
                why: None,
                error: None,
            });
        }
    }
    for hook in webhooks::naming_type(tx, type_id)? {
        if dropping.contains(&hook.id) {
            continue;
        }
        named.push(Named {
            kind: "webhook",
            shown: caller.may_read_setting(Setting::Webhook(&hook.maker)),
            id: hook.id,
            field: "type_filter",
            why: None,
            error: None,
        });
    }
    Ok(Value::Array(named.iter().map(Named::to_json).collect()))
}

fn grants(tx: &Transaction<'_>, caller: &Caller, from: &str, at: &str) -> Result<Value> {
    let mut out = Vec::new();
    if caller.lists_key_grants() {
        for (id, label) in keys::naming_type(tx, from, at)? {
            out.push(json!({ "kind": "key", "id": id, "label": label }));
        }
    }
    if caller.lists_app_grants() {
        for client in oauth::store::clients_naming_type(tx, from)? {
            out.push(json!({ "kind": "app", "id": client }));
        }
    }
    Ok(Value::Array(out))
}

/// Refuses in the order a caller can act on: the source type, then the target, then reach.
fn judge(caller: &Caller, catalog: &Catalog, from: &str, to: &str) -> Result<()> {
    caller.require_reach()?;
    if !catalog.holds(from) {
        return Err(not_found(from));
    }
    if Catalog::ships(from) {
        return Err(Refusal::new(
            Code::CoreTypeImmutable,
            format!("Marfa ships \"{from}\", and its items stay in it."),
        ));
    }
    check_id(to, "/to")?;
    if to == from {
        return Err(
            Refusal::invalid_at("/to", "to names the type the items are in.")
                .with_detail("field", "to"),
        );
    }
    if !catalog.holds(to) {
        return Err(unknown_type(to));
    }
    caller.require_type(from, Level::Write)?;
    caller.require_type(to, Level::Write)
}

pub(crate) fn plan_digest(
    from: &str,
    to: &str,
    properties: Option<&Map<String, Value>>,
    taking: &Taking<'_>,
) -> String {
    let mut hash = Sha256::new();
    hash.update(digest(&json!({
        "from": from,
        "to": to,
        "properties": properties,
        "settings": taking.settings,
        "subtypes": taking.subtypes,
    })));
    // One at a time, so the digest costs no memory that grows with the items.
    for id in taking.ids {
        hash.update(id);
        hash.update("\n");
    }
    hex::encode(hash.finalize())
}

pub(crate) async fn dry_run(
    app: &App,
    caller: &Caller,
    from: String,
    to: String,
    properties: Option<Map<String, Value>>,
) -> Result<(Value, String)> {
    let at = app.clock.stamp();
    crate::app::items::reading(app, caller, move |read| {
        let (caller, tx) = (&read.caller, read.tx);
        judge(caller, &read.catalog, &from, &to)?;
        crate::app::tables::refuse_moving_type(tx, &read.catalog, &from, &to)?;
        let plan = plan(tx, caller, &from, &to, None)?;
        if plan.blocked() {
            return Err(plan.refusal(&from, None));
        }
        let ids = query::of_exact_type(tx, caller, &read.catalog, &from)?;
        let settings = plan.settings();
        let digest = plan_digest(
            &from,
            &to,
            properties.as_ref(),
            &Taking {
                ids: &ids,
                settings: &settings,
                subtypes: plan.subtypes,
            },
        );
        let answer = json!({
            "dry_run": true,
            "from": from,
            "to": to,
            "matched": ids.len(),
            "ids": ids,
            "settings": settings,
            "grants": grants(tx, caller, &from, &at)?,
        });
        Ok((answer, digest))
    })
    .await
}

pub async fn move_type(
    app: &Arc<App>,
    caller: &Caller,
    from: String,
    asked: Move,
    claim: Option<Claim>,
) -> Result<(u16, String)> {
    let cache = app.catalog_handle();
    if asked.dry_run {
        let named = [from.clone(), asked.to.clone()];
        // `properties` is the caller's own to choose, so a dry run's `confirm` does not cover it.
        let (mut answer, digest) = dry_run(app, caller, from, asked.to, None).await?;
        answer["confirm"] = digest.into();
        let body = answer.to_string();
        let Some(claim) = claim else {
            return Ok((200, body));
        };
        let kept = app
            .write(caller, "items.bulk_action", move |unit| {
                claim.note(Need::Reach);
                for name in named {
                    claim.note(Need::Type {
                        name,
                        write: true,
                        under: None,
                    });
                }
                idempotency::complete(unit, &claim, 200, body.as_bytes())?;
                Ok(body)
            })
            .await?;
        return Ok((200, kept));
    }
    let (door, who) = (app.clone(), caller.clone());
    let queued = jobs::written(app, async move {
        door.write(&who, "items.bulk_action", move |unit| {
            queue(unit, &cache, from, asked, claim.as_ref(), None)
        })
        .await
    })
    .await?;
    let body = queued.ok_or_else(|| Refusal::internal("a move without a guard did not start"))?;
    Ok((202, body))
}

pub(crate) struct Taking<'a> {
    pub ids: &'a [String],
    pub settings: &'a Value,
    pub subtypes: bool,
}

/// Decides, on the state the write commits, whether the move may start.
pub(crate) type Guard<'a> = Box<dyn FnOnce(&Unit<'_, '_>, &Taking<'_>) -> Result<bool> + Send + 'a>;

pub(crate) async fn start_guarded(
    app: &Arc<App>,
    caller: &Caller,
    from: String,
    asked: Move,
    guard: Guard<'static>,
) -> Result<Option<String>> {
    let cache = app.catalog_handle();
    let (door, who) = (app.clone(), caller.clone());
    jobs::written(app, async move {
        door.write(&who, "items.bulk_action", move |unit| {
            queue(unit, &cache, from, asked, None, Some(guard))
        })
        .await
    })
    .await
}

fn queue(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    from: String,
    asked: Move,
    claim: Option<&Claim>,
    guard: Option<Guard<'_>>,
) -> Result<Option<String>> {
    let tx = unit.tx();
    let guarded = guard.is_some();
    let catalog = catalog::current(cache, tx, Snapshot::Pending)?;
    judge(&unit.caller, &catalog, &from, &asked.to)?;
    crate::app::tables::refuse_moving_type(tx, &catalog, &from, &asked.to)?;
    let plan = plan(tx, &unit.caller, &from, &asked.to, None)?;
    if guard.is_none() && plan.blocked() {
        return Err(plan.refusal(&from, None));
    }
    let ids = query::of_exact_type(tx, &unit.caller, &catalog, &from)?;
    let settings = plan.settings();
    let taking = Taking {
        ids: &ids,
        settings: &settings,
        subtypes: plan.subtypes,
    };
    if let Some(confirm) = &asked.confirm
        && plan_digest(&from, &asked.to, None, &taking) != *confirm
    {
        return Err(Refusal::new(
            Code::ConfirmationStale,
            format!(
                "The move is not what its dry run found: the items or settings that name \"{from}\" changed, or `to` did. Nothing moved. Dry run the move again."
            ),
        ));
    }
    if let Some(guard) = guard
        && !guard(unit, &taking)?
    {
        return Ok(None);
    }
    let selected = items::selected(tx, &ids)?;
    if let Some(claim) = claim {
        claim.note(Need::Reach);
        for name in [&from, &asked.to] {
            claim.note(Need::Type {
                name: name.clone(),
                write: true,
                under: None,
            });
        }
    }
    let queued = Queued {
        action: Action::TypeMove {
            from,
            to: asked.to,
            properties: asked.properties,
            listed: (asked.confirm.is_some() || guarded).then(|| plan.listed()),
        },
        fanout: false,
    };
    let body = jobs::enqueue(unit, &queued, &selected)?;
    if let Some(claim) = claim {
        idempotency::complete(unit, claim, 202, body.as_bytes())?;
    }
    Ok(Some(body))
}

pub(crate) fn finish_move(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    from: &str,
    to: &str,
    listed: Option<&[Listed]>,
    result: &mut Map<String, Value>,
) -> Result<()> {
    let tx = unit.tx();
    let catalog = catalog::current(cache, tx, Snapshot::Pending)?;
    let remaining = query::count_of_exact_type(tx, &unit.caller, &catalog, from)?;
    let hidden = items::count_of_type(tx, from)? > remaining;
    let mut plan = plan(tx, &unit.caller, from, to, listed)?;
    let mut rewritten = false;
    if remaining == 0 && !hidden {
        let stopped = if !catalog.holds(to) {
            Some(unknown_type(to))
        } else if listed.is_some() {
            rewrite_each(unit, cache, &catalog, &mut plan, from, to)?;
            None
        } else if plan.blocked() {
            Some(plan.refusal(from, None))
        } else {
            rewrite(unit, cache, &catalog, &plan.rewrites, to)?
        };
        rewritten = stopped.is_none();
        if let Some(refusal) = stopped {
            result.insert("settings_error".into(), refusal_entry(&refusal));
        }
    }
    result.insert("settings".into(), plan.settings());
    if listed.is_some() {
        result.insert("settings_left".into(), plan.left());
    }
    result.insert("remaining".into(), json!(remaining));
    result.insert("remaining_hidden".into(), json!(hidden));
    result.insert("settings_rewritten".into(), json!(rewritten));
    Ok(())
}

// Each holder alone, so one that refuses holds back no other.
fn rewrite_each(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    catalog: &Catalog,
    plan: &mut Plan,
    from: &str,
    to: &str,
) -> Result<()> {
    for one in std::mem::take(&mut plan.rewrites) {
        let refused = if plan.blocks(one.id()) {
            Some(plan.refusal(from, Some(one.id())))
        } else {
            rewrite(unit, cache, catalog, std::slice::from_ref(&one), to)?
        };
        if let Some(refusal) = refused {
            plan.leave(one.id(), &refusal);
        }
    }
    Ok(())
}

// All of `rewrites` or, with the refusal answered, none of them.
fn rewrite(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    catalog: &Catalog,
    rewrites: &[Rewrite],
    to: &str,
) -> Result<Option<Refusal>> {
    let tx = unit.tx();
    tx.execute_batch("SAVEPOINT type_move_settings")?;
    let applied = rewrites.iter().try_for_each(|rewrite| match rewrite {
        Rewrite::Settings { id, settings } => apply_server_own(
            unit,
            cache,
            Change::Retarget {
                id: id.clone(),
                settings: settings.clone(),
            },
        )
        .map(drop),
        Rewrite::Webhook { id } => webhooks::retarget(unit, &catalog.rules, id, to),
    });
    match applied {
        Ok(()) => {
            tx.execute_batch("RELEASE type_move_settings")?;
            Ok(None)
        }
        Err(refusal) if !refusal.commit_failed && refusal.code.status() < 500 => {
            tx.execute_batch("ROLLBACK TO type_move_settings; RELEASE type_move_settings")?;
            Ok(Some(refusal))
        }
        Err(refusal) => Err(refusal),
    }
}

fn unknown_type(type_id: &str) -> Refusal {
    Refusal::new(Code::UnknownType, format!("Unknown type: {type_id}")).with_detail("type", type_id)
}

fn refusal_entry(refusal: &Refusal) -> Value {
    let mut entry = json!({ "code": refusal.code.wire(), "message": refusal.message.to_string() });
    if let Some(details) = &refusal.details {
        entry["details"] = Value::Object((**details).clone());
    }
    entry
}
