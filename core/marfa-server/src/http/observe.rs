use std::net::IpAddr;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use axum::body::Body;
use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;

use super::answer::{
    EndedShort, Endless, Page, Unhandled, asks_for_html, fault_of, refusal_answer,
};
use super::body::Shared;
use super::caller_address::caller_address;
use super::listening::Peer;
use super::pages::{self, Notice};
use crate::app::App;
use crate::app::attention::faults::Place;
use crate::app::provenance::{self, Origin};
use crate::app::refusal::{Code, INTERNAL_MESSAGE, Refusal};
use crate::listener::{Declaration, Transport};
use crate::log;
use crate::telemetry::{Finished, Served};

#[derive(Default)]
pub struct Notes {
    pub key_id: OnceLock<String>,
    pub renewal: OnceLock<HeaderValue>,
    route: OnceLock<String>,
}

#[derive(Clone)]
pub struct RequestContext {
    pub transport: Transport,
    pub peer: Option<IpAddr>,
    pub caller_address: Option<IpAddr>,
    pub notes: Arc<Notes>,
}

#[derive(Clone, Copy)]
pub struct Unmatched;

#[derive(Clone)]
pub struct Observed {
    pub app: Arc<App>,
    pub listener: Arc<Declaration>,
}

fn acceptable_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn keeps_its_envelope(code: Code) -> bool {
    matches!(code, Code::VersionConflict | Code::AncestorUnavailable)
}

fn offer_page(response: &mut Response) {
    let Some(page) = response.extensions().get::<Page>().cloned() else {
        return;
    };
    if keeps_its_envelope(page.code) {
        return;
    }
    let notice = if response.extensions().get::<Unmatched>().is_some() {
        Notice::missing_page()
    } else if page.code == Code::InternalError && page.message == INTERNAL_MESSAGE {
        Notice::fault()
    } else {
        Notice::refusal(response.status(), &page.message)
    };
    if let Ok(rendered) = pages::notice(&notice) {
        rendered.write_over(response);
    }
}

const CONTRACT_HEADER: &str = "x-marfa-contract";

fn judge_contract(app: &App, headers: &HeaderMap) -> Result<(), Refusal> {
    let mut named = headers.get_all(CONTRACT_HEADER).iter();
    match (named.next(), named.next()) {
        (None, _) => Ok(()),
        (Some(value), None) if is_number(value.as_bytes(), app.contract()) => Ok(()),
        _ => Err(Refusal::new(
            Code::ContractMismatch,
            "X-Marfa-Contract names another contract than this server speaks. Nothing was done.",
        )),
    }
}

fn is_number(digits: &[u8], number: u32) -> bool {
    let mut rest = number;
    let mut at = digits.len();
    loop {
        let Some(previous) = at.checked_sub(1) else {
            return false;
        };
        if digits[previous] != b'0' + (rest % 10) as u8 {
            return false;
        }
        at = previous;
        rest /= 10;
        if rest == 0 {
            return at == 0;
        }
    }
}

pub async fn observe(State(observed): State<Observed>, request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let body = Shared::new(body);
    let mut request = Request::from_parts(parts, Body::new(body.clone()));
    let started = Instant::now();
    let method = request.method().to_string();
    let path = request.uri().path().to_string();
    let logged = crate::app::inbound::loggable(&path);
    // A sender's headers are its content, so nothing from them reaches the log or a span.
    let from_sender = crate::app::inbound::is_address(&path);
    let wants_html = asks_for_html(
        request
            .headers()
            .get(header::ACCEPT)
            .and_then(|value| value.to_str().ok()),
    );
    let request_id = request
        .headers()
        .get("x-request-id")
        .filter(|_| !from_sender)
        .and_then(|value| value.to_str().ok())
        .filter(|id| acceptable_id(id))
        .map(str::to_string)
        .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    let notes = Arc::new(Notes::default());
    let peer = request
        .extensions()
        .get::<ConnectInfo<Peer>>()
        .and_then(|ConnectInfo(Peer(address))| *address);
    let caller_address = peer
        .or_else(|| {
            (observed.listener.name == "tunnel").then_some(std::net::Ipv4Addr::LOCALHOST.into())
        })
        .map(|peer| caller_address(peer, &observed.listener.trust, request.headers()));
    let transport = observed.listener.transport;
    request.extensions_mut().insert(RequestContext {
        transport,
        peer: peer.map(|peer| peer.to_canonical()),
        caller_address,
        notes: notes.clone(),
    });

    let span = if from_sender {
        observed.app.telemetry.begin(&HeaderMap::new(), &method)
    } else {
        observed.app.telemetry.begin(request.headers(), &method)
    };
    let upload = super::blobs::is_upload(&request) || super::restore::is_restore(&request);
    let origin = Origin {
        client_ip: caller_address.map(|address| address.to_string()),
        via: None,
    };
    let mut response = match judge_contract(&observed.app, request.headers()) {
        Ok(()) => provenance::within(origin, next.run(request)).await,
        Err(refusal) => refusal_answer(&refusal),
    };
    if upload && !body.is_whole() {
        // An upload refused before its body was read drops the body with the connection.
        response
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    } else {
        body.finish();
    }

    if wants_html {
        offer_page(&mut response);
    }
    let unanswered = !response.headers().contains_key(header::SET_COOKIE);
    if let Some(cookie) = notes.renewal.get()
        && unanswered
        && response.status() != StatusCode::UNAUTHORIZED
        && !response.status().is_server_error()
    {
        response
            .headers_mut()
            .insert(header::SET_COOKIE, cookie.clone());
    }
    let headers = response.headers_mut();
    headers.insert(
        "x-marfa-contract",
        HeaderValue::from(observed.app.contract()),
    );
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        headers.insert("x-request-id", value);
    }
    let error_code = response
        .headers()
        .get("x-error-code")
        .and_then(|value| value.to_str().ok());
    let timestamp = log::now();
    let route = notes.route.get().map(String::as_str);
    let fault = response
        .extensions()
        .get::<Unhandled>()
        .map(|held| held.0.clone());
    if let Some(fault) = &fault {
        log::unhandled(&request_id, &method, &logged, route, &fault.message);
    }
    let status = response.status().as_u16();
    log::request(&log::Request {
        timestamp: &timestamp,
        request_id: &request_id,
        method: &method,
        transport: transport.name(),
        path: &logged,
        route,
        status,
        duration_ms: (started.elapsed().as_secs_f64() * 1_000_000.0).round() / 1000.0,
        key_id: notes.key_id.get().map(String::as_str),
        error_code,
    });
    if response.extensions().get::<Endless>().is_none() {
        observed.app.telemetry.record_request(&Served {
            method: &method,
            route,
            status,
            elapsed: started.elapsed(),
        });
    }
    let live = observed.app.settings.live();
    let done = Finished {
        request_id: &request_id,
        method: &method,
        path: &logged,
        route,
        transport: observed.listener.transport.name(),
        status,
        error_code,
        fault: fault.as_ref(),
        settings: &live,
        timestamp: &timestamp,
    };
    if fault.is_some() {
        let place = Place::Request {
            method: &method,
            route,
        };
        observed.app.report_fault(place, span, &done);
    } else {
        observed.app.telemetry.finish(span, &done);
    }
    if let Some(ended_short) = response.extensions().get::<EndedShort>() {
        let route = route.map(str::to_string);
        ended_short.report_with(move |refusal| {
            let route = route.as_deref();
            let error_code = refusal.code.wire();
            log::ended_short(&request_id, &method, &logged, route, error_code);
            let Some(fault) = fault_of(refusal) else {
                return;
            };
            log::unhandled(&request_id, &method, &logged, route, &fault.message);
            let done = Finished {
                request_id: &request_id,
                method: &method,
                path: &logged,
                route,
                transport: transport.name(),
                status,
                error_code: Some(error_code),
                fault: Some(&fault),
                settings: &observed.app.settings.live(),
                timestamp: &log::now(),
            };
            let place = Place::Request {
                method: &method,
                route,
            };
            observed.app.report_fault(place, None, &done);
        });
    }
    response
}

/// Layered on the routes alone, so a request no route answers has no route.
pub async fn remember_route(matched: MatchedPath, request: Request, next: Next) -> Response {
    let notes = request
        .extensions()
        .get::<RequestContext>()
        .map(|context| context.notes.clone());
    let response = next.run(request).await;
    if let Some(notes) = notes
        && response.extensions().get::<Unmatched>().is_none()
    {
        let _ = notes.route.set(matched.as_str().to_string());
    }
    response
}

#[cfg(test)]
mod tests {
    use super::is_number;

    #[test]
    fn a_number_is_only_the_plain_digits_that_write_it() {
        for (digits, number, is) in [
            ("0", 0, true),
            ("1", 1, true),
            ("10", 10, true),
            ("4294967295", u32::MAX, true),
            ("", 0, false),
            ("00", 0, false),
            ("01", 1, false),
            ("010", 10, false),
            ("0", 10, false),
            ("1", 10, false),
            ("100", 10, false),
            ("+1", 1, false),
            (" 1", 1, false),
            ("1 ", 1, false),
            ("11", 1, false),
            ("1", 11, false),
        ] {
            assert_eq!(
                is_number(digits.as_bytes(), number),
                is,
                "{digits} {number}"
            );
        }
    }
}
