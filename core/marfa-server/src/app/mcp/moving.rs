use std::sync::Arc;

use serde_json::{Map, Value};

use super::confirm::{self, Check};
use crate::app::App;
use crate::app::access::Caller;
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::types::{self, Move};

pub const TOOL: &str = "marfa_move_items";

pub struct Preview {
    pub body: Map<String, Value>,
    digest: String,
}

pub enum Fresh {
    Open(Preview),
    Blocked(Map<String, Value>),
}

pub enum Confirmed {
    Started(String),
    Stale,
}

fn subject(digest: &str) -> String {
    confirm::subject_digest(&[], digest)
}

pub async fn preview(
    app: &Arc<App>,
    caller: &Caller,
    from: &str,
    to: &str,
    properties: Option<&Map<String, Value>>,
) -> Result<Preview> {
    let (body, digest) = types::dry_run(
        app,
        caller,
        from.to_string(),
        to.to_string(),
        properties.cloned(),
    )
    .await?;
    let Value::Object(body) = body else {
        return Err(Refusal::internal("a move preview did not read"));
    };
    Ok(Preview { body, digest })
}

pub async fn fresh(
    app: &Arc<App>,
    caller: &Caller,
    from: &str,
    to: &str,
    properties: Option<&Map<String, Value>>,
) -> Result<Fresh> {
    match preview(app, caller, from, to, properties).await {
        Ok(preview) => Ok(Fresh::Open(preview)),
        Err(refusal) if matches!(refusal.code, Code::TypeMoveBlocked) => {
            let settings = refusal
                .details
                .as_ref()
                .and_then(|details| details.get("settings"))
                .cloned()
                .ok_or_else(|| Refusal::internal("a blocked move named no settings"))?;
            let mut body = Map::new();
            body.insert("from".into(), from.into());
            body.insert("to".into(), to.into());
            body.insert("settings".into(), settings);
            Ok(Fresh::Blocked(body))
        }
        Err(refusal) => Err(refusal),
    }
}

pub fn token_for(app: &App, caller: &Caller, preview: &Preview) -> Result<confirm::Token> {
    app.mcp.signer.issue(
        TOOL,
        &caller.credential_handle(),
        &subject(&preview.digest),
        app.clock.now_ms(),
    )
}

/// Judged, with what the move would take, in the write that starts the job.
pub async fn confirmed(
    app: &Arc<App>,
    caller: &Caller,
    from: &str,
    to: &str,
    properties: Option<Map<String, Value>>,
    token: &str,
) -> Result<Confirmed> {
    let Some(parsed) = confirm::parse(token) else {
        return Ok(Confirmed::Stale);
    };
    let credential = caller.credential_handle();
    let signer = app.mcp.signer.clone();
    let token = token.to_string();
    let (named_from, named_to, named_properties) =
        (from.to_string(), to.to_string(), properties.clone());
    let guard: types::Guard<'static> = Box::new(move |unit, taking| {
        let now_ms = unit.instant.ms();
        if parsed.expires_at_ms <= now_ms {
            return Ok(false);
        }
        confirm::sweep(unit.tx(), unit.instant)?;
        if confirm::spent(unit.tx(), &parsed.signature)?.is_some() {
            return Ok(false);
        }
        let digest = types::plan_digest(&named_from, &named_to, named_properties.as_ref(), taking);
        let subject = subject(&digest);
        if signer.check(TOOL, &credential, &subject, &token, now_ms)? != Check::Valid {
            return Ok(false);
        }
        let total = i64::try_from(taking.ids.len()).unwrap_or(i64::MAX);
        confirm::spend(unit.tx(), &parsed, &credential, &subject, total)?;
        Ok(true)
    });
    let asked = Move {
        to: to.to_string(),
        properties,
        dry_run: false,
        confirm: None,
    };
    Ok(
        match types::start_guarded(app, caller, from.to_string(), asked, guard).await? {
            Some(job) => Confirmed::Started(job),
            None => Confirmed::Stale,
        },
    )
}
