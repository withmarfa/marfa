use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{StatusCode, Uri};
use serde_json::json;

use super::answer::{Answer, json_answer};
use super::body::JsonBody;
use super::items::invalid_field;
use super::query;
use crate::app::App;
use crate::app::access::{Caller, Door, SchemaKind};
use crate::app::edge_types;
use crate::app::refusal::Result;

/// Whether `include` asks for each edge type's count.
fn counted(uri: &Uri) -> Result<bool> {
    query::only(uri, &["include"])?;
    let mut counted = false;
    for (name, value) in query::pairs(uri)? {
        if name != "include" {
            continue;
        }
        for token in value.split(',').map(str::trim) {
            match token {
                "" => {}
                "counts" => counted = true,
                other => {
                    return Err(invalid_field(
                        "include",
                        format!("include does not take {other}."),
                    ));
                }
            }
        }
    }
    Ok(counted)
}

pub async fn list(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Answer {
    let data = edge_types::list(&app, &caller, counted(&uri)?).await?;
    Ok(json_answer(
        StatusCode::OK,
        &json!({ "data": data, "next_cursor": null }),
    ))
}

pub async fn register(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    caller.require_door(SchemaKind::EdgeTypes, Door::Register)?;
    query::only(&uri, &[])?;
    let (created, edge_type) =
        edge_types::register(&app, &caller, body.open_object().await?).await?;
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok(json_answer(status, &edge_type))
}

pub async fn delete(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    uri: Uri,
) -> Answer {
    caller.require_door(SchemaKind::EdgeTypes, Door::Change)?;
    query::only(&uri, &["force"])?;
    let force = query::flag(&uri, "force")?.unwrap_or(false);
    edge_types::delete(&app, &caller, id, force).await?;
    Ok(json_answer(StatusCode::OK, &json!({ "ok": true })))
}
