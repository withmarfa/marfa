use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use axum::Extension;
use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use http_body::Frame;
use marfa_rules::query::type_entries;
use tokio::sync::mpsc;

use super::answer::{Answer, Endless};
use super::conditional;
use super::items::invalid_field;
use super::listening;
use super::listing;
use super::query;
use crate::app::App;
use crate::app::access::Caller;
use crate::app::access::reach::Judge;
use crate::app::events::fingerprint::Sent;
use crate::app::events::{self, Filter, Opening};
use crate::app::faults::HOLD_STREAM_OPEN;
use crate::app::refusal::{Code, Refusal, Result};
use crate::settings::registry::EVENT_STREAM_MAX_VIEWERS;

const DECLARED: [&str; 3] = ["type", "edges", "copy"];
const FINGERPRINT_HEADER: &str = "x-marfa-cursor-fingerprint";
const NO_FINGERPRINT: &str = "none";
const COPY_DECLARED: [&str; 2] = ["edges", "copy"];

struct Feed(mpsc::Receiver<Bytes>);

impl http_body::Body for Feed {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<std::result::Result<Frame<Bytes>, Infallible>>> {
        self.0
            .poll_recv(cx)
            .map(|piece| piece.map(|piece| Ok(Frame::data(piece))))
    }
}

fn types_of(uri: &Uri) -> Result<Vec<String>> {
    let mut sent = Vec::new();
    for (name, value) in query::pairs(uri)? {
        if name == "type" {
            sent.extend(value.split(',').map(str::to_string));
        }
    }
    if sent.is_empty() {
        return Ok(sent);
    }
    type_entries(&sent)
        .map(|entries| entries.into_iter().map(str::to_string).collect())
        .map_err(|error| invalid_field("type", error.message))
}

fn edges_of(uri: &Uri) -> Result<bool> {
    let named = query::pairs(uri)?
        .into_iter()
        .find(|(name, _)| name == "edges");
    match named.as_ref().map(|(_, value)| value.as_str()) {
        None | Some("all") => Ok(true),
        Some("none") => Ok(false),
        Some(_) => Err(Refusal::validation("edges must be all or none.")),
    }
}

fn cursor_of(headers: &HeaderMap) -> Result<Option<i64>> {
    let mut sent = headers.get_all("last-event-id").iter();
    let (Some(value), None) = (sent.next(), sent.next()) else {
        return match headers.contains_key("last-event-id") {
            true => Err(malformed()),
            false => Ok(None),
        };
    };
    let text = value.to_str().map_err(|_| malformed())?;
    if text.is_empty() {
        return Ok(None);
    }
    let plain =
        text.bytes().all(|byte| byte.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    match plain.then(|| text.parse::<i64>().ok()).flatten() {
        Some(cursor) => Ok(Some(cursor)),
        None => Err(malformed()),
    }
}

fn fingerprint_of(headers: &HeaderMap, cursor: Option<i64>) -> Result<Sent> {
    if !headers.contains_key(FINGERPRINT_HEADER) {
        return Ok(Sent::Absent);
    }
    let mut sent = headers.get_all(FINGERPRINT_HEADER).iter();
    let text = match (sent.next(), sent.next()) {
        (Some(value), None) => value.to_str().ok(),
        _ => None,
    };
    match text {
        Some(NO_FINGERPRINT) => Ok(Sent::Nothing),
        Some(text)
            if text.len() == 32
                && text
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) =>
        {
            match cursor {
                Some(_) => Ok(Sent::Fingerprint(text.to_string())),
                None => Err(Refusal::validation(
                    "X-Marfa-Cursor-Fingerprint names an event only with the Last-Event-ID it \
                     belongs to.",
                )),
            }
        }
        _ => Err(invalid_field(
            "X-Marfa-Cursor-Fingerprint",
            "X-Marfa-Cursor-Fingerprint takes one value: 32 lowercase hexadecimal characters, or \
             none.",
        )),
    }
}

fn malformed() -> Refusal {
    invalid_field(
        "Last-Event-ID",
        "Last-Event-ID is the id of an event: digits only, without a sign or leading zeros.",
    )
}

fn at_capacity() -> Refusal {
    Refusal::new(
        Code::StreamCapacityExhausted,
        "This instance serves as many event streams as it is set to. Ask again once one ends.",
    )
    .with_detail("reason", "viewer_cap")
}

fn once<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut named = pairs.iter().filter(|(key, _)| key == name);
    match (named.next(), named.next()) {
        (Some((_, value)), None) => Some(value),
        _ => None,
    }
}

struct CopyResume {
    cursor: i64,
    reach: String,
}

fn copy_resume(uri: &Uri, headers: &HeaderMap) -> Result<(Option<CopyResume>, Sent)> {
    query::only(uri, &COPY_DECLARED)?;
    let pairs = query::pairs(uri)?;
    if once(&pairs, "edges") != Some("all") {
        return Err(invalid_field("edges", "A copy stream takes edges=all."));
    }
    let cursor = match headers.contains_key("last-event-id") {
        false => None,
        true => Some(cursor_of(headers)?.ok_or_else(malformed)?),
    };
    let reach = match headers.contains_key(conditional::REACH_HEADER) {
        false => None,
        true => Some(
            conditional::proof_of(headers)
                .ok_or_else(|| {
                    invalid_field(
                        "X-Marfa-Reach",
                        "X-Marfa-Reach takes one value of 64 lowercase hexadecimal characters.",
                    )
                })?
                .to_string(),
        ),
    };
    let sent = fingerprint_of(headers, cursor)?;
    match (cursor, reach) {
        (None, None) => Ok((None, sent)),
        (Some(cursor), Some(reach)) => Ok((Some(CopyResume { cursor, reach }), sent)),
        _ => Err(Refusal::validation(
            "Last-Event-ID and X-Marfa-Reach resume a copy stream together.",
        )),
    }
}

/// A log put back behind the cursor takes precedence over a stale reach, and a stale reach over a valid request's type denial.
async fn copy(
    app: Arc<App>,
    caller: Caller,
    hangup: Option<Extension<listening::Hangup>>,
    uri: Uri,
    headers: HeaderMap,
) -> Answer {
    let (resume, sent) = match copy_resume(&uri, &headers) {
        Ok(resume) => resume,
        Err(refusal) => {
            caller.require_reach()?;
            return Err(refusal.into());
        }
    };
    let mut compared = None;
    if let Some(resume) = &resume {
        let judge = Judge::of(&app);
        let (secret, sent) = (app.cursor_secret.clone(), sent.clone());
        let (caller, asked, cursor) = (caller.clone(), resume.reach.clone(), resume.cursor);
        let clock = app.clock.clone();
        compared = app
            .db
            .read(move |tx| {
                let compared = sent.compare(tx, &secret, cursor)?;
                let caller = caller.current(tx, &clock.stamp())?;
                judge.require(tx, &caller, &asked)?;
                Ok(compared)
            })
            .await?;
    }
    let markers = sent.markers(resume.is_some(), compared);
    caller.require_reach()?;
    app.faults.hold(HOLD_STREAM_OPEN, None).await;
    let viewer = app
        .viewers
        .admit(app.settings.live().get(EVENT_STREAM_MAX_VIEWERS))
        .ok_or_else(at_capacity)?;
    let (resume, reach) = match resume {
        Some(resume) => (Some(resume.cursor), Some(resume.reach)),
        None => (None, None),
    };
    let feed = events::open(
        app,
        caller,
        Opening {
            filter: Filter {
                types: Vec::new(),
                edges: true,
                copy: true,
            },
            resume,
            markers,
            reach,
        },
        viewer,
        hangup_of(hangup),
    );
    Ok(streaming(feed))
}

fn hangup_of(hangup: Option<Extension<listening::Hangup>>) -> Option<events::Hangup> {
    hangup.map(|Extension(hangup)| events::Hangup {
        close: Box::new({
            let hangup = hangup.clone();
            move || hangup.now()
        }),
        closed: Box::pin(hangup.closed()),
    })
}

fn streaming(feed: mpsc::Receiver<Bytes>) -> Response {
    let mut response = Response::new(Body::new(Feed(feed)));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    // A stream's end then closes its connection, which `Hangup::closed` sees.
    headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    response.extensions_mut().insert(Endless);
    response
}

pub async fn open(
    State(app): State<Arc<App>>,
    caller: Caller,
    hangup: Option<Extension<listening::Hangup>>,
    uri: Uri,
    headers: HeaderMap,
) -> Answer {
    if query::flag(&uri, "copy")? == Some(true) {
        return copy(app, caller, hangup, uri, headers).await;
    }
    caller.require_reach()?;
    app.faults.hold(HOLD_STREAM_OPEN, None).await;
    if headers.contains_key(conditional::REACH_HEADER) {
        return Err(Refusal::validation(
            "X-Marfa-Reach belongs to the copy stream, GET /events?edges=all&copy=true.",
        )
        .into());
    }
    listing::Params::read(&uri, &DECLARED, false)?;
    let types = types_of(&uri)?;
    events::judge_types(&app, &caller, types.clone()).await?;
    let filter = Filter {
        types,
        edges: edges_of(&uri)?,
        copy: false,
    };
    let resume = cursor_of(&headers)?;
    let sent = fingerprint_of(&headers, resume)?;
    let compared = match (resume, &sent) {
        (Some(cursor), Sent::Fingerprint(_)) => {
            let (secret, sent) = (app.cursor_secret.clone(), sent.clone());
            app.db
                .read(move |tx| sent.compare(tx, &secret, cursor))
                .await?
        }
        _ => None,
    };
    let markers = sent.markers(resume.is_some(), compared);
    let viewer = app
        .viewers
        .admit(app.settings.live().get(EVENT_STREAM_MAX_VIEWERS))
        .ok_or_else(at_capacity)?;
    let feed = events::open(
        app,
        caller,
        Opening {
            filter,
            resume,
            markers,
            reach: None,
        },
        viewer,
        hangup_of(hangup),
    );
    Ok(streaming(feed))
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use axum::extract::Request;
    use serde_json::Value;
    use tower::ServiceExt;

    use super::*;
    use crate::http::test_instance::start;

    const STALE_REACH: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    async fn refused(router: &axum::Router, key: &str, fingerprint: Option<&str>) -> (u16, String) {
        let mut request = Request::builder()
            .uri("/events?edges=all&copy=true")
            .header(header::AUTHORIZATION, format!("Bearer {key}"))
            .header("last-event-id", "1000000")
            .header(conditional::REACH_HEADER, STALE_REACH);
        if let Some(fingerprint) = fingerprint {
            request = request.header(FINGERPRINT_HEADER, fingerprint);
        }
        let answer = router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = answer.status().as_u16();
        let body = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        (status, body["error"]["code"].as_str().unwrap().to_owned())
    }

    #[tokio::test]
    async fn a_copy_stream_checks_the_log_before_the_reach() {
        let instance = start().await;
        assert_eq!(
            refused(&instance.public, &instance.key, None).await,
            (409, "reach_changed".to_owned()),
            "the reach is stale"
        );
        assert_eq!(
            refused(&instance.public, &instance.key, Some(NO_FINGERPRINT)).await,
            (409, "reach_changed".to_owned()),
            "none compares nothing"
        );
        assert_eq!(
            refused(&instance.public, &instance.key, Some(&"a".repeat(32))).await,
            (409, "log_went_back".to_owned())
        );
    }

    async fn opened(router: &axum::Router, key: &str, headers: &[(&str, &str)]) -> (u16, String) {
        let mut request = Request::builder()
            .uri("/events")
            .header(header::AUTHORIZATION, format!("Bearer {key}"));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let answer = router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = answer.status().as_u16();
        let body = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let code = body["error"]["code"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        (status, code)
    }

    // A key that reaches no type is refused 403 before its request's grammar is read.
    async fn reader(control: &axum::Router) -> String {
        let minted = control
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/keys")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "label": "reader",
                            "source": "reader",
                            "permissions": [],
                            "type_permissions": {"*": "read"},
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = to_bytes(minted.into_body(), usize::MAX).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        body["key"].as_str().unwrap().to_owned()
    }

    #[tokio::test]
    async fn a_cursor_fingerprint_is_32_lowercase_hexadecimal_characters() {
        let instance = start().await;
        let key = reader(&instance.control).await;
        for sent in [
            "A".repeat(32),
            "a".repeat(31),
            "a".repeat(33),
            "g".repeat(32),
            "NONE".to_owned(),
            String::new(),
        ] {
            assert_eq!(
                opened(
                    &instance.public,
                    &key,
                    &[("last-event-id", "0"), (FINGERPRINT_HEADER, &sent)]
                )
                .await,
                (400, "validation_error".to_owned()),
                "{sent}"
            );
        }
        assert_eq!(
            opened(
                &instance.public,
                &key,
                &[(FINGERPRINT_HEADER, &"a".repeat(32))]
            )
            .await,
            (400, "validation_error".to_owned()),
            "without its cursor"
        );
        assert_eq!(
            opened(
                &instance.public,
                &key,
                &[
                    ("last-event-id", "1000000"),
                    (FINGERPRINT_HEADER, &"a".repeat(32))
                ]
            )
            .await,
            (409, "log_went_back".to_owned()),
            "a cursor past the head"
        );
    }

    async fn ended(router: &axum::Router, key: &str, fingerprint: Option<&str>) -> String {
        let mut request = Request::builder()
            .uri("/events")
            .header(header::AUTHORIZATION, format!("Bearer {key}"))
            .header("last-event-id", "1000000");
        if let Some(fingerprint) = fingerprint {
            request = request.header(FINGERPRINT_HEADER, fingerprint);
        }
        let answer = router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(answer.status().as_u16(), 200);
        let body = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(body.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn none_asks_for_the_markers_fingerprint_and_compares_nothing() {
        let instance = start().await;
        let key = reader(&instance.control).await;
        let bare = ended(&instance.public, &key, None).await;
        assert!(bare.contains("cursor_ahead"), "{bare}");
        assert!(!bare.contains("cursor_fingerprint"), "{bare}");
        let asked = ended(&instance.public, &key, Some(NO_FINGERPRINT)).await;
        assert!(asked.contains("cursor_ahead"), "{asked}");
        assert!(asked.contains("\"cursor_fingerprint\""), "{asked}");
        assert!(asked.contains("\"resume_checked\":false"), "{asked}");
    }
}
