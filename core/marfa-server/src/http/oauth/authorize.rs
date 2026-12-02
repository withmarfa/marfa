use std::sync::Arc;

use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use serde_json::json;

use super::{Browser, Fields, drawn_again, problem_answer, sign_in_to_allow};
use crate::app::App;
use crate::app::auth::Visit;
use crate::app::oauth::authorize::{self, Decided, Screen};
use crate::app::refusal::{Code, Refusal};
use crate::http::answer::{Answer, json_answer, names};
use crate::http::auth::redirect;
use crate::http::body::JsonBody;
use crate::http::pages::{self, Answering, Consent, Notice};

pub async fn begin(
    State(app): State<Arc<App>>,
    visit: Visit,
    Browser(owner): Browser,
    RawQuery(query): RawQuery,
) -> Answer {
    let query = query.unwrap_or_default();
    match authorize::begin(&app, &query, owner, &visit).await? {
        Ok(location) => redirect(StatusCode::FOUND, &location),
        Err(problem) => problem_answer(&problem),
    }
}

fn refused_link(expired: bool) -> Answer {
    let notice = if expired {
        Notice::expired_request()
    } else {
        Notice::unverified_request()
    };
    Ok(pages::notice(&notice)?.into_response())
}

pub async fn screen(
    State(app): State<Arc<App>>,
    Browser(owner): Browser,
    RawQuery(query): RawQuery,
) -> Answer {
    let query = query.unwrap_or_default();
    match authorize::screen(&app, &query, owner.as_ref()).await? {
        Screen::Unverified => refused_link(false),
        Screen::Expired => refused_link(true),
        Screen::SignIn(location) => redirect(StatusCode::FOUND, &location),
        Screen::ClientGone => Err(Refusal::new(Code::NotFound, "This app is gone.").into()),
        Screen::Offered(offer) => {
            let view = Consent {
                offer: *offer,
                answering: Answering::Authorization(query),
                again: None,
            };
            Ok(pages::consent(&view)?.into_response())
        }
    }
}

fn asks_for_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::ACCEPT)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|accept| names(accept, "application/json"))
}

pub async fn decide(
    State(app): State<Arc<App>>,
    Browser(owner): Browser,
    headers: HeaderMap,
    body: JsonBody,
) -> Answer {
    let fields = Fields(body.form_pairs().await?);
    let link = fields
        .get("authorization_request")
        .ok_or_else(|| Refusal::validation("Provide `authorization_request` as text."))?;
    let approve = match fields.get("decision") {
        Some("approve") => true,
        Some("deny") => false,
        _ => return Err(Refusal::validation("Provide `decision` as approve or deny.").into()),
    };
    let post = fields.post();
    let decided = authorize::decide(&app, owner.as_ref(), link, approve, post.clone()).await;
    let decided = match decided {
        Ok(decided) => decided,
        Err(refusal) => {
            let again = authorize::sign_in_to_consent(&app, link);
            return sign_in_to_allow(refusal, &headers, &again);
        }
    };
    match decided {
        Decided::Unverified => refused_link(false),
        Decided::Expired => refused_link(true),
        Decided::SignIn(location) => redirect(StatusCode::FOUND, &location),
        Decided::Answered(url) if asks_for_json(&headers) => {
            Ok(json_answer(StatusCode::OK, &json!({ "url": url })))
        }
        Decided::Answered(location) => redirect(StatusCode::FOUND, &location),
        Decided::Changed(offer) => {
            let view = Consent {
                offer: *offer,
                answering: Answering::Authorization(link.to_string()),
                again: Some(post),
            };
            drawn_again(&view, &headers)
        }
    }
}
