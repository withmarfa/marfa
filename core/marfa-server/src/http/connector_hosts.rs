use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};

use super::answer::{Answer, json_answer, sliced_answer};
use super::body::JsonBody;
use super::named_instance;
use super::query;
use crate::app::App;
use crate::app::access::Caller;
use crate::app::answers::listed;
use crate::app::auth::Visit;
use crate::app::connector_hosts::{self, ConnectorHosts};
use crate::app::refusal::Refusal;
use crate::app::whole::{whole_of, whole_range};

pub async fn create(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    connector_hosts::require_manager(&caller)?;
    let mut body = body.object(&["name"]).await?;
    let made = connector_hosts::create(&app, &caller, body.remove("name")).await?;
    Ok(json_answer(StatusCode::CREATED, &made))
}

pub async fn list(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Answer {
    query::only(&uri, &[])?;
    Ok(sliced_answer(listed(&app, &caller, ConnectorHosts).await?))
}

pub async fn read(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    uri: Uri,
) -> Answer {
    query::only(&uri, &[])?;
    Ok(json_answer(
        StatusCode::OK,
        &connector_hosts::get(&app, &caller, id).await?,
    ))
}

pub async fn link(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    uri: Uri,
) -> Answer {
    query::only(&uri, &[])?;
    Ok(json_answer(
        StatusCode::OK,
        &connector_hosts::link(&app, &caller, id).await?,
    ))
}

pub async fn remove(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    uri: Uri,
) -> Answer {
    query::only(&uri, &[])?;
    Ok(json_answer(
        StatusCode::OK,
        &connector_hosts::remove(&app, &caller, id).await?,
    ))
}

pub async fn redeem(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    visit: Visit,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    connector_hosts::hold_redeem(&app, visit.address)?;
    named_instance::judge(&app, &headers)?;
    let mut body = body.object(&["code"]).await?;
    let redeemed = connector_hosts::redeem(&app, body.remove("code")).await?;
    Ok(json_answer(StatusCode::CREATED, &redeemed))
}

pub async fn own(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Answer {
    query::only(&uri, &[])?;
    Ok(json_answer(
        StatusCode::OK,
        &connector_hosts::own(&app, &caller).await?,
    ))
}

pub async fn report_sandbox(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(plugin): Path<String>,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    connector_hosts::own_host(&caller)?;
    let fields = body.object(&["key_id", "mode", "start_sequence"]).await?;
    let text = |name: &str| {
        fields
            .get(name)
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| Refusal::validation(format!("{name} must be nonempty text.")))
    };
    let sequence = fields
        .get("start_sequence")
        .and_then(whole_of)
        .filter(|n| *n > 0)
        .ok_or_else(|| Refusal::validation(whole_range("start_sequence", 1)))?;
    let report = connector_hosts::report_sandbox(
        &app,
        &caller,
        plugin,
        text("key_id")?,
        text("mode")?,
        sequence,
    )
    .await?;
    Ok(json_answer(StatusCode::OK, &report))
}

pub async fn mint(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(plugin): Path<String>,
    uri: Uri,
) -> Answer {
    query::only(&uri, &[])?;
    Ok(json_answer(
        StatusCode::CREATED,
        &connector_hosts::mint(&app, &caller, plugin).await?,
    ))
}

pub async fn assign(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(plugin): Path<String>,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    connector_hosts::require_manager(&caller)?;
    let body = body.object(&["host"]).await?;
    let host = match body.get("host") {
        Some(serde_json::Value::String(id)) => Some(id.clone()),
        Some(serde_json::Value::Null) => None,
        _ => {
            return Err(crate::app::refusal::Refusal::validation(
                "host must name a connector host's id, or be null.",
            )
            .into());
        }
    };
    Ok(json_answer(
        StatusCode::OK,
        &connector_hosts::assign(&app, &caller, plugin, host).await?,
    ))
}
