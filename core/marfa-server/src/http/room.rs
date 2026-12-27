//! Bounds the memory each credential's requests hold at once (`app/room.rs`). A request takes room
//! for its body, then for the values in it, then for its answer. What holds one of them never waits
//! for one before it, so no two requests wait for each other.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{MatchedPath, Request, State};
use axum::http::Method;
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::response::Response;
use http_body::{Frame, SizeHint};
use marfa_rules::json_text;

use super::answer::refusal_answer;
use super::body::reads_its_own_body;
use super::caller::{find_holder, forget};
use crate::app::App;
use crate::app::refusal::{Code, Refusal};
use crate::app::room::{Held, ROOM_BYTES, Rooms, SMALL_BYTES, leaving};

const RETRY_AFTER_SECONDS: i64 = 5;
/// A value takes at least 72 bytes once it is read, however few it was sent in, so the values of a
/// credential's bodies are bounded together too. The largest bulk write the settings start with
/// has four bytes for each of these, which only lists of one- and two-digit numbers are under.
const MAX_VALUES: usize = 4 * 1024 * 1024;

/// What a write holds for its answer until it has one. Eight at once keep the one writer busy.
const WRITE_ANSWER_BYTES: usize = 8 * 1024 * 1024;

/// What only reads, so that it can be run again. It reads with a body to name what it reads.
const READS: [&str; 8] = [
    "/items/addresses",
    "/items/blobs",
    "/items/bulk-get",
    "/items/counts",
    "/items/lookup",
    "/items/titles",
    "/items/trash-preview",
    "/items/{id}/tables/{table}/groups",
];

/// How much longer a request can wait for room. A request of the server's own has none, since its
/// body and answer never leave the server.
#[derive(Clone, Copy)]
pub struct CanWait(pub Duration);

/// What a response sent in parts holds at once, where the length of its body doesn't say.
#[derive(Clone, Copy)]
pub struct Holds(pub usize);

fn refused(taken: &str, instead: &str) -> Refusal {
    Refusal::new(
        Code::RateLimited,
        format!(
            "{taken} take all the memory the server gives this credential, and nothing was done. {instead}"
        ),
    )
    .with_detail("retry_after_seconds", RETRY_AFTER_SECONDS)
}

/// The wait for a body and the wait for an answer share the request's time.
async fn waited(
    app: &App,
    rooms: &Rooms,
    parts: &mut Parts,
    holder: &str,
    bytes: usize,
) -> Option<Held> {
    if let Some(held) = rooms.take(holder, bytes) {
        return Some(held);
    }
    let within = parts
        .extensions
        .get()
        .map_or(Duration::ZERO, |CanWait(within)| *within);
    let began = Instant::now();
    let mut stopping = app.stopping();
    let held = tokio::select! {
        held = rooms.hold(holder, bytes, within) => held,
        _ = stopping.wait_for(|stopping| *stopping) => None,
    };
    let left = within.saturating_sub(began.elapsed());
    parts.extensions.insert(CanWait(left));
    // The credential can have changed meanwhile, so whoever asks next finds it again.
    forget(parts);
    held
}

/// The room a body takes, from when it can no longer be small.
pub struct BodyRoom<'a> {
    app: &'a App,
    parts: &'a mut Parts,
    holder: Option<String>,
    most: usize,
    held: Option<Held>,
}

impl<'a> BodyRoom<'a> {
    /// `most` is what is kept of the body where it declares no length, or a greater one.
    pub async fn of(
        app: &'a App,
        parts: &'a mut Parts,
        holder: Option<String>,
        most: usize,
    ) -> Result<BodyRoom<'a>, Refusal> {
        let counted = parts.extensions.get::<CanWait>().is_some();
        let declared = super::body::declared_length(&parts.headers).map(|bytes| bytes.min(most));
        let mut room = BodyRoom {
            app,
            parts,
            holder: holder.filter(|_| counted),
            most: declared.unwrap_or(most),
            held: None,
        };
        room.reach(declared.unwrap_or(0)).await?;
        Ok(room)
    }

    /// Asked before `bytes` of the body are kept. A body of no declared length takes all it can
    /// need at once: two that each held a part of it would wait for each other.
    pub async fn reach(&mut self, bytes: usize) -> Result<(), Refusal> {
        let (None, Some(holder)) = (&self.held, &self.holder) else {
            return Ok(());
        };
        if bytes.min(self.most) <= SMALL_BYTES {
            return Ok(());
        }
        let held = waited(self.app, &self.app.bodies, self.parts, holder, self.most).await;
        self.held = Some(held.ok_or_else(no_room_for_body)?);
        Ok(())
    }

    pub fn of_whole(self, bytes: usize) -> Option<Held> {
        let mut held = self.held?;
        held.resize(bytes);
        Some(held)
    }

    /// A small body holds too few values to count.
    pub async fn of_json(self, bytes: &[u8]) -> Result<HeldBody, Refusal> {
        let mut held_values = None;
        if bytes.len() > SMALL_BYTES {
            let values = json_text::values(bytes);
            if values > MAX_VALUES {
                return Err(Refusal::new(
                    Code::RequestTooLarge,
                    format!("The body holds more than {MAX_VALUES} JSON values."),
                ));
            }
            if let Some(holder) = &self.holder {
                let share = values * (ROOM_BYTES / MAX_VALUES);
                let rooms = &self.app.values;
                let held = waited(self.app, rooms, self.parts, holder, share).await;
                held_values = Some(held.ok_or_else(no_room_for_body)?);
            }
        }
        Ok(HeldBody {
            _bytes: self.of_whole(bytes.len()),
            _values: held_values,
        })
    }
}

/// What a body takes as it was sent, and as the values it is read into.
pub struct HeldBody {
    _bytes: Option<Held>,
    _values: Option<Held>,
}

fn no_room_for_body() -> Refusal {
    refused(
        "The bodies of its other requests",
        "Send fewer large requests at once.",
    )
}

fn no_room_to_answer() -> Refusal {
    refused(
        "The answers it has yet to read",
        "Read them, or send fewer requests at once.",
    )
}

/// The room for the answer of a request that can't be run again, taken before it runs. It is apart
/// from the room for reads, so that a save never waits behind what its credential is reading.
pub async fn before_answer(app: &App, parts: &mut Parts, holder: &str) -> Result<Held, Refusal> {
    waited(app, &app.write_answers, parts, holder, WRITE_ANSWER_BYTES)
        .await
        .ok_or_else(no_room_to_answer)
}

fn held_by(response: &Response) -> usize {
    let bytes = match response.extensions().get::<Holds>() {
        Some(Holds(bytes)) => *bytes,
        None => usize::try_from(response.body().size_hint().lower()).unwrap_or(usize::MAX),
    };
    if bytes <= SMALL_BYTES { 0 } else { bytes }
}

/// Holds what the answer takes until its last byte is written. One larger than the room `held`
/// takes what more there is, since what the request did can't be undone.
pub fn until_sent(response: Response, mut held: Held) -> Response {
    let bytes = held_by(&response);
    if bytes == 0 {
        return response;
    }
    held.resize(bytes);
    let held = Arc::new(held);
    response.map(|body| Body::new(Unsent { body, held, bytes }))
}

struct Unsent {
    body: Body,
    held: Arc<Held>,
    bytes: usize,
}

impl HttpBody for Unsent {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let (held, bytes) = (self.held.clone(), self.bytes);
        Pin::new(&mut self.body)
            .poll_frame(context)
            .map_ok(|frame| {
                frame.map_data(|data| {
                    let more = data.len().checked_sub(bytes).filter(|more| *more > 0);
                    let more = more.and_then(|more| held.more(more));
                    leaving(data, (held, more))
                })
            })
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

fn only_reads(parts: &Parts) -> bool {
    let matched = parts.extensions.get::<MatchedPath>();
    parts.method == Method::GET
        || (parts.method == Method::POST
            && matched.is_some_and(|matched| READS.contains(&matched.as_str())))
}

/// A read whose answer finds no room is let go, waits for as much room as it took and is run
/// again, so what waits holds nothing and is judged as the credential then stands. Anything else
/// takes room before it runs.
pub async fn answered(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    if request.extensions().get::<CanWait>().is_none()
        || request.method() == Method::HEAD
        || reads_its_own_body(&request)
    {
        return next.run(request).await;
    }
    let (mut parts, body) = request.into_parts();
    // Found before it runs, and handed on: finding it after would leave the answer in memory
    // behind every read that waits for the database.
    let Some(holder) = find_holder(&mut parts, &app).await else {
        return next.run(Request::from_parts(parts, body)).await;
    };
    if !only_reads(&parts) {
        let held = match before_answer(&app, &mut parts, &holder).await {
            Ok(held) => held,
            Err(refusal) => return refusal_answer(&refusal),
        };
        let response = next.run(Request::from_parts(parts, body)).await;
        return until_sent(response, held);
    }
    let sent = match parts.method {
        Method::GET => Bytes::new(),
        // Read whole already, so this takes the one frame it is in.
        _ => match axum::body::to_bytes(body, usize::MAX).await {
            Ok(sent) => sent,
            Err(_) => return refusal_answer(&Refusal::internal("a body in memory did not read")),
        },
    };
    let again = |parts: &Parts| Request::from_parts(parts.clone(), Body::from(sent.clone()));
    let response = next.clone().run(again(&parts)).await;
    let bytes = held_by(&response);
    if bytes == 0 {
        return response;
    }
    if let Some(held) = app.answers.take(&holder, bytes) {
        return until_sent(response, held);
    }
    drop(response);
    let Some(held) = waited(&app, &app.answers, &mut parts, &holder, bytes).await else {
        return refusal_answer(&no_room_to_answer());
    };
    until_sent(next.run(again(&parts)).await, held)
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::http::{StatusCode, header};
    use axum::middleware::from_fn_with_state;
    use axum::routing::{get, post};
    use axum::{Extension, Router};
    use futures_util::{StreamExt, stream};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::*;
    use crate::db::Write;
    use crate::http::observe::RequestContext;
    use crate::http::test_instance::{Instance, start_with};
    use crate::listener::Transport;

    const ORIGIN: &str = "http://127.0.0.1:8600";
    const LARGE: usize = 1 << 20;
    const NOTE: usize = 900_000;
    /// Long enough for whatever doesn't wait to be answered.
    const PROMPT: Duration = Duration::from_secs(5);
    const LOOK: Duration = Duration::from_millis(300);

    struct Writer {
        id: String,
        key: String,
    }

    fn sent(method: &str, path: &str, key: Option<&str>, body: impl Into<Body>) -> Request {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(key) = key {
            request = request.header(header::AUTHORIZATION, format!("Bearer {key}"));
        }
        request.body(body.into()).unwrap()
    }

    fn padded(text: &str, bytes: usize) -> String {
        format!("{text}{}", " ".repeat(bytes - text.len()))
    }

    async fn json_of(response: Response) -> Value {
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert!(status.is_success(), "{status} {bytes:?}");
        serde_json::from_slice(&bytes).unwrap()
    }

    async fn instance(wait_ms: u64) -> Instance {
        let tuning = format!("room_wait_ms={wait_ms}");
        start_with(&[
            ("MARFA_TEST_HOOKS", "true"),
            ("MARFA_TEST_TUNING", &tuning),
            ("MARFA_SIGN_IN_ADDRESS", ORIGIN),
        ])
        .await
    }

    async fn writer(instance: &Instance, label: &str) -> Writer {
        let asked = json!({
            "label": label,
            "source": label,
            "permissions": ["blobs.manage"],
            "type_permissions": { "core.note": "write" },
            "profile_permissions": { "avatar": "write" },
        });
        let minted = sent("POST", "/keys", None, asked.to_string());
        let minted = json_of(instance.control.clone().oneshot(minted).await.unwrap()).await;
        let text = |name: &str| minted[name].as_str().unwrap().to_owned();
        Writer {
            id: text("id"),
            key: text("key"),
        }
    }

    impl Instance {
        async fn ask(&self, request: Request) -> Response {
            self.public.clone().oneshot(request).await.unwrap()
        }

        async fn note(&self, by: &Writer, bytes: usize) -> String {
            let note = json!({ "items": [{
                "type": "core.note", "properties": { "body": "a".repeat(bytes) },
            }] });
            let written = sent("POST", "/items/bulk", Some(&by.key), note.to_string());
            let written = json_of(self.ask(written).await).await;
            written["results"][0]["id"].as_str().unwrap().to_owned()
        }

        fn answers_free(&self, holder: &str) -> bool {
            self.app.answers.take(holder, ROOM_BYTES).is_some()
        }

        fn bodies_free(&self, holder: &str) -> bool {
            self.app.bodies.take(holder, ROOM_BYTES).is_some()
        }
    }

    async fn prompt(work: impl Future<Output = Response>) -> StatusCode {
        tokio::time::timeout(PROMPT, work)
            .await
            .expect("it waited")
            .status()
    }

    async fn still_waits<F: Future + Unpin>(work: &mut F) -> bool {
        tokio::time::timeout(LOOK, work).await.is_err()
    }

    async fn until(what: impl Fn() -> bool) {
        tokio::time::timeout(PROMPT, async {
            while !what() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("it never came to be");
    }

    /// Doors of any size, behind the layer as the server's own are.
    fn doors(instance: &Instance, ran: &Arc<AtomicUsize>) -> Router {
        let counted = ran.clone();
        let whole = move |Extension(size): Extension<usize>| async move {
            counted.fetch_add(1, Ordering::SeqCst);
            Response::new(Body::from(vec![b'a'; size]))
        };
        let parts = || async {
            let part = |size| Ok::<_, std::io::Error>(Bytes::from(vec![b'a'; size]));
            let sent = stream::iter([part(LARGE), part(3 * LARGE)]);
            let mut response = Response::new(Body::from_stream(sent));
            response.extensions_mut().insert(Holds(LARGE));
            response
        };
        let unchanged = || async { StatusCode::NOT_MODIFIED };
        Router::new()
            .route("/whole", get(whole.clone()).post(whole))
            .route("/parts", get(parts))
            .route("/unchanged", get(unchanged))
            .route("/items/lookup", post(|sent: Bytes| async { sent }))
            .route_layer(from_fn_with_state(instance.app.clone(), answered))
            .layer(Extension(CanWait(Duration::from_secs(60))))
    }

    fn sized(mut request: Request, size: usize) -> Request {
        request.extensions_mut().insert(size);
        request
    }

    #[tokio::test]
    async fn an_answer_holds_its_size_until_its_last_bytes_are_let_go() {
        let instance = instance(60_000).await;
        let by = writer(&instance, "a").await;
        let ran = Arc::new(AtomicUsize::new(0));
        let doors = doors(&instance, &ran);
        let ask = |method: &str, path: &str, size: usize| {
            doors
                .clone()
                .oneshot(sized(sent(method, path, Some(&by.key), "{}"), size))
        };
        let fits = |bytes: usize| instance.app.answers.take(&by.id, bytes).is_some();
        let rooms = [&instance.app.answers, &instance.app.write_answers];

        for (method, rooms) in ["GET", "POST"].into_iter().zip(rooms) {
            let fits = |bytes: usize| rooms.take(&by.id, bytes).is_some();
            let mut answer = ask(method, "/whole", LARGE).await.unwrap();
            assert_eq!(
                answer.headers().get(header::CONTENT_LENGTH).unwrap(),
                "1048576"
            );
            assert!(fits(ROOM_BYTES - LARGE) && !fits(ROOM_BYTES - LARGE + 1));
            let frame = answer.body_mut().frame().await.unwrap().unwrap();
            drop(answer);
            assert!(
                !fits(ROOM_BYTES),
                "{method}: the bytes are still to be written"
            );
            drop(frame);
            assert!(fits(ROOM_BYTES), "{method}");
        }

        let mut answer = ask("GET", "/parts", 0).await.unwrap();
        assert!(fits(ROOM_BYTES - LARGE) && !fits(ROOM_BYTES - LARGE + 1));
        drop(answer.body_mut().frame().await);
        assert!(!fits(ROOM_BYTES), "the next part has its room");
        let larger = answer.body_mut().frame().await.unwrap().unwrap();
        assert!(fits(ROOM_BYTES - 3 * LARGE) && !fits(ROOM_BYTES - 3 * LARGE + 1));
        drop((answer, larger));
        assert!(fits(ROOM_BYTES));

        for (path, size, status) in [
            ("/whole", SMALL_BYTES, StatusCode::OK),
            ("/unchanged", 0, StatusCode::NOT_MODIFIED),
        ] {
            let small = ask("GET", path, size).await.unwrap();
            assert_eq!(small.status(), status);
            assert!(fits(ROOM_BYTES), "{path}");
        }
    }

    #[tokio::test]
    async fn an_answer_larger_than_the_whole_room_is_sent_once_nothing_else_is_held() {
        let instance = instance(60_000).await;
        let by = writer(&instance, "a").await;
        let ran = Arc::new(AtomicUsize::new(0));
        let doors = doors(&instance, &ran);
        let huge = ROOM_BYTES + LARGE;
        let ask = |method: &str, size| {
            doors
                .clone()
                .oneshot(sized(sent(method, "/whole", Some(&by.key), "{}"), size))
        };
        let alone = ask("GET", huge).await.unwrap();
        assert!(!instance.answers_free(&by.id));
        let read = alone.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(read.len(), huge);
        drop(read);

        let unread = ask("GET", LARGE).await.unwrap();
        let ran_before = ran.load(Ordering::SeqCst);
        let mut waiting = Box::pin(ask("GET", huge));
        assert!(still_waits(&mut waiting).await);
        assert_eq!(ran.load(Ordering::SeqCst), ran_before + 1);
        drop(unread);
        let sent = waiting.await.unwrap();
        assert_eq!(
            ran.load(Ordering::SeqCst),
            ran_before + 2,
            "it was read again"
        );
        assert_eq!(
            sent.into_body().collect().await.unwrap().to_bytes().len(),
            huge
        );

        // What a write did can't be undone, so its answer is sent past the room.
        let most = instance
            .app
            .write_answers
            .take(&by.id, ROOM_BYTES - WRITE_ANSWER_BYTES)
            .unwrap();
        let written = tokio::time::timeout(PROMPT, ask("POST", huge))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            written
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .len(),
            huge
        );
        drop(most);
        assert!(
            instance
                .app
                .write_answers
                .take(&by.id, ROOM_BYTES)
                .is_some()
        );
    }

    #[tokio::test]
    async fn a_read_with_a_body_is_run_again_with_it_and_a_head_holds_and_waits_for_nothing() {
        let instance = instance(60_000).await;
        let by = writer(&instance, "a").await;
        let ran = Arc::new(AtomicUsize::new(0));
        let doors = doors(&instance, &ran);
        let all = instance.app.answers.take(&by.id, ROOM_BYTES).unwrap();
        let named = "n".repeat(LARGE);
        let asked = sent("POST", "/items/lookup", Some(&by.key), named.clone());
        let mut waiting = Box::pin(doors.clone().oneshot(asked));
        assert!(still_waits(&mut waiting).await);
        let head = sized(sent("HEAD", "/whole", Some(&by.key), ""), LARGE);
        let head = doors.clone().oneshot(head).await.unwrap();
        assert_eq!(
            head.headers().get(header::CONTENT_LENGTH).unwrap(),
            "1048576"
        );
        drop(all);
        let answered = waiting.await.unwrap().into_body().collect().await.unwrap();
        assert_eq!(answered.to_bytes(), named.as_bytes());
    }

    #[tokio::test]
    async fn while_a_credentials_answers_fill_a_room_only_what_takes_room_there_waits() {
        let instance = instance(60_000).await;
        let (by, other) = (writer(&instance, "a").await, writer(&instance, "b").await);
        let note = instance.note(&by, NOTE).await;
        let upload = sent("POST", "/blobs", Some(&by.key), vec![b'x'; LARGE]);
        let blob = json_of(instance.ask(upload).await).await;
        let blob = blob["hash"].as_str().unwrap().to_owned();
        let bound = json!({ "ids": [note], "include": ["metadata"] }).to_string();
        let call = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "marfa_get", "arguments": { "ids": [note] } },
        });
        let (item, copied) = (format!("/items/{note}"), format!("/blobs/{blob}"));
        let small = json!({ "type": "core.note", "properties": { "body": "x" } }).to_string();

        let all = instance.app.answers.take(&by.id, ROOM_BYTES).unwrap();
        for path in ["/keys/current", "/events", "/export", copied.as_str()] {
            let asked = sent("GET", path, Some(&by.key), "");
            assert_eq!(prompt(instance.ask(asked)).await, StatusCode::OK, "{path}");
        }
        let upload = sent("POST", "/blobs", Some(&by.key), vec![b'y'; LARGE]);
        assert_eq!(prompt(instance.ask(upload)).await, StatusCode::CREATED);
        let others = sent("GET", &item, Some(&other.key), "");
        assert_eq!(prompt(instance.ask(others)).await, StatusCode::OK);

        drop(all);

        let reads = [
            ("GET", item.as_str(), String::new()),
            ("GET", "/items?limit=50", String::new()),
            ("POST", "/items/bulk-get", bound),
        ];
        let writes = [
            ("POST", "/items", small),
            ("POST", "/mcp", call.to_string()),
        ];
        let app = &instance.app;
        for (rooms, waits, runs) in [
            (&app.answers, &reads[..], &writes[..]),
            (&app.write_answers, &writes[..], &reads[..]),
        ] {
            let all = rooms.take(&by.id, ROOM_BYTES).unwrap();
            let ask = |(method, path, body): &(&str, &str, String)| {
                Box::pin(instance.ask(sent(method, path, Some(&by.key), body.clone())))
            };
            let mut waiting: Vec<_> = waits.iter().map(ask).collect();
            for (door, work) in waits.iter().zip(&mut waiting) {
                assert!(still_waits(work).await, "{door:?}");
            }
            for door in runs {
                assert!(prompt(ask(door)).await.is_success(), "{door:?}");
            }
            drop(all);
            for work in waiting {
                assert!(prompt(work).await.is_success());
            }
            assert!(rooms.take(&by.id, ROOM_BYTES).is_some());
        }
    }

    #[tokio::test]
    async fn the_private_socket_and_the_owners_browser_are_credentials_of_their_own() {
        let instance = instance(60_000).await;
        let ran = Arc::new(AtomicUsize::new(0));
        let mut local = sized(sent("GET", "/whole", None, ""), LARGE);
        local.extensions_mut().insert(RequestContext {
            transport: Transport::LocalSocket,
            peer: None,
            caller_address: None,
            notes: Arc::default(),
        });
        let local = doors(&instance, &ran).oneshot(local).await.unwrap();
        assert!(!instance.answers_free("local"));
        drop(local);
        assert!(instance.answers_free("local"));

        let claim = json!({ "username": "owner", "password": "a throwaway password" });
        let claim = sent("POST", "/_control/setup/claim", None, claim.to_string());
        json_of(instance.control.clone().oneshot(claim).await.unwrap()).await;
        let form = "username=owner&password=a+throwaway+password";
        let mut form = sent("POST", "/auth/sign-in", None, form);
        let headers = form.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            "application/x-www-form-urlencoded".parse().unwrap(),
        );
        headers.insert(header::ORIGIN, ORIGIN.parse().unwrap());
        let signed_in = instance.ask(form).await;
        let cookie = signed_in.headers()[header::SET_COOKIE].to_str().unwrap();
        let cookie = cookie.split(';').next().unwrap().parse().unwrap();

        let mut browser = sized(sent("GET", "/whole", None, ""), LARGE);
        browser.headers_mut().insert(header::COOKIE, cookie);
        let (mut parts, _) = {
            let mut again = Request::new(Body::empty());
            *again.headers_mut() = browser.headers().clone();
            again.into_parts()
        };
        let session = find_holder(&mut parts, &instance.app).await.unwrap();
        assert!(session.starts_with("owner:"), "{session}");
        let page = doors(&instance, &ran).oneshot(browser).await.unwrap();
        assert!(!instance.answers_free(&session));
        drop(page);
        assert!(instance.answers_free(&session));

        let nobody = sized(sent("GET", "/whole", None, ""), ROOM_BYTES);
        let nobody = doors(&instance, &ran).oneshot(nobody).await.unwrap();
        assert_eq!(nobody.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn a_waiting_answer_is_judged_again_and_one_whose_client_leaves_holds_nothing() {
        let instance = instance(60_000).await;
        let by = writer(&instance, "a").await;
        let path = format!("/items/{}", instance.note(&by, NOTE).await);
        let ask = || Box::pin(instance.ask(sent("GET", &path, Some(&by.key), "")));
        let all = instance.app.answers.take(&by.id, ROOM_BYTES).unwrap();
        let (mut leaves, mut stays) = (ask(), ask());
        assert!(still_waits(&mut leaves).await && still_waits(&mut stays).await);
        drop(leaves);
        let revoked = sent("DELETE", &format!("/keys/{}", by.id), None, "");
        json_of(instance.control.clone().oneshot(revoked).await.unwrap()).await;
        drop(all);
        assert_eq!(prompt(stays).await, StatusCode::UNAUTHORIZED);
        assert!(instance.answers_free(&by.id));
    }

    #[tokio::test]
    async fn a_wait_that_runs_out_is_refused_and_does_nothing_and_a_stop_ends_one() {
        let short = instance(50).await;
        let by = writer(&short, "a").await;
        let path = format!("/items/{}", short.note(&by, NOTE).await);
        let rooms = [&short.app.answers, &short.app.write_answers];
        let all = rooms.map(|rooms| rooms.take(&by.id, ROOM_BYTES).unwrap());
        let note = json!({ "type": "core.note", "properties": { "body": "refused" } });
        for (method, path, body) in [
            ("GET", path.as_str(), String::new()),
            ("POST", "/items", note.to_string()),
        ] {
            let refused = short.ask(sent(method, path, Some(&by.key), body)).await;
            assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS, "{path}");
            assert_eq!(refused.headers()[header::RETRY_AFTER], "5");
        }
        drop(all);
        let held = short.ask(sent("GET", "/items", Some(&by.key), "")).await;
        let held = json_of(held).await;
        assert_eq!(held["data"].as_array().map(Vec::len), Some(1));

        let long = instance(60_000).await;
        let by = writer(&long, "a").await;
        let path = format!("/items/{}", long.note(&by, NOTE).await);
        let _all = long.app.answers.take(&by.id, ROOM_BYTES).unwrap();
        let mut waiting = Box::pin(long.ask(sent("GET", &path, Some(&by.key), "")));
        assert!(still_waits(&mut waiting).await);
        long.app.begin_stop();
        assert_eq!(prompt(waiting).await, StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn requests_that_hold_bodies_while_they_wait_to_answer_all_end() {
        let instance = instance(60_000).await;
        let by = writer(&instance, "a").await;
        let largest = instance.app.bulk_cap();
        let page = padded(r#"{"items":[]}"#, largest);
        let rooms = &instance.app.write_answers;
        let answers = rooms.take(&by.id, ROOM_BYTES).unwrap();
        // Twice as many as have room for their bodies, so half wait for a body behind those that
        // wait for an answer.
        let count = 2 * ROOM_BYTES / largest;
        let mut waiting: Vec<_> = (0..count)
            .map(|_| {
                let asked = sent("POST", "/items/bulk", Some(&by.key), page.clone());
                Box::pin(instance.ask(asked))
            })
            .collect();
        for work in &mut waiting {
            assert!(still_waits(work).await);
        }
        assert!(instance.app.bodies.take(&by.id, 1).is_none());
        let small = sent("GET", "/keys/current", Some(&by.key), "");
        assert_eq!(prompt(instance.ask(small)).await, StatusCode::OK);
        drop(answers);
        let mut answered = stream::iter(waiting).buffer_unordered(count);
        while let Some(answer) = answered.next().await {
            assert_eq!(answer.status(), StatusCode::OK);
        }
        drop(answered);
        assert!(instance.bodies_free(&by.id) && rooms.take(&by.id, ROOM_BYTES).is_some());
    }

    #[tokio::test]
    async fn every_door_that_holds_a_body_waits_for_room_for_a_large_one_and_not_for_a_small_one() {
        let instance = instance(60_000).await;
        let by = writer(&instance, "a").await;
        let large = padded("{}", SMALL_BYTES + 1);
        let doors = [
            ("POST", "/items"),
            ("POST", "/items/bulk-get"),
            ("POST", "/mcp"),
            ("PUT", "/profile/avatar"),
        ];
        let all = instance.app.bodies.take(&by.id, ROOM_BYTES).unwrap();
        for (method, path) in doors {
            let small = sent(method, path, Some(&by.key), padded("{}", SMALL_BYTES));
            prompt(instance.ask(small)).await;
        }
        let ask = |(method, path), sized: bool| {
            let body = if sized {
                Body::from(large.clone())
            } else {
                Body::from_stream(stream::iter(
                    large
                        .clone()
                        .into_bytes()
                        .chunks(1024)
                        .map(|part| Ok::<_, std::io::Error>(Bytes::copy_from_slice(part)))
                        .collect::<Vec<_>>(),
                ))
            };
            let mut request = sent(method, path, Some(&by.key), body);
            if sized {
                request
                    .headers_mut()
                    .insert(header::CONTENT_LENGTH, large.len().into());
            }
            Box::pin(instance.ask(request))
        };
        let mut waiting: Vec<_> = doors
            .into_iter()
            .flat_map(|door| [ask(door, true), ask(door, false)])
            .collect();
        for work in &mut waiting {
            assert!(still_waits(work).await);
        }
        let upload = sent("POST", "/blobs", Some(&by.key), large.clone());
        assert_eq!(prompt(instance.ask(upload)).await, StatusCode::CREATED);
        drop(all);
        for work in waiting {
            prompt(work).await;
        }
        assert!(instance.bodies_free(&by.id));
    }

    #[tokio::test]
    async fn a_queued_write_keeps_its_bodys_room_when_its_client_leaves() {
        let instance = instance(60_000).await;
        let by = writer(&instance, "a").await;
        let (end, ended) = std::sync::mpsc::channel::<()>();
        let app = instance.app.clone();
        let busy = tokio::spawn(async move {
            app.db
                .write(Write::own(), move |_| {
                    let _ = ended.recv();
                    Ok(())
                })
                .await
        });
        let note = json!({ "type": "core.note", "properties": { "body": "a".repeat(LARGE / 2) } });
        let mut queued =
            Box::pin(instance.ask(sent("POST", "/items", Some(&by.key), note.to_string())));
        assert!(still_waits(&mut queued).await);
        drop(queued);
        assert!(
            !instance.bodies_free(&by.id),
            "its body is still in the queue"
        );
        let answers = &instance.app.write_answers;
        assert!(answers.take(&by.id, ROOM_BYTES).is_some());
        end.send(()).unwrap();
        busy.await.unwrap().unwrap();
        until(|| instance.bodies_free(&by.id)).await;
    }

    async fn piece(stream: &mut Body) -> Bytes {
        tokio::time::timeout(PROMPT, stream.frame())
            .await
            .expect("it waited")
            .unwrap()
            .unwrap()
            .into_data()
            .unwrap()
    }

    #[tokio::test]
    async fn a_stream_with_no_room_sends_small_events_one_short_page_at_a_time_and_waits_with_a_large_one()
     {
        let instance = instance(60_000).await;
        let by = writer(&instance, "a").await;
        for bytes in [40_000, 40_000, NOTE, 10] {
            instance.note(&by, bytes).await;
        }
        let rooms = &instance.app.streams;
        let all = rooms.take(&by.id, ROOM_BYTES).unwrap();
        let mut asked = sent("GET", "/events", Some(&by.key), "");
        let from = "0".parse().unwrap();
        asked.headers_mut().insert("last-event-id", from);
        let mut stream = instance.ask(asked).await.into_body();
        assert!(
            piece(&mut stream)
                .await
                .starts_with(b"event: stream_cursor")
        );

        let first = piece(&mut stream).await;
        assert!((40_000..SMALL_BYTES).contains(&first.len()));
        assert!(
            still_waits(&mut stream.frame()).await,
            "it is not taken yet"
        );
        drop(first);
        let second = piece(&mut stream).await;
        assert!(second.starts_with(b"id: "));
        drop(second);
        assert!(still_waits(&mut stream.frame()).await, "the next is large");

        drop(all);
        let cut = piece(&mut stream).await;
        assert!(cut.starts_with(b"id: "));
        assert!(rooms.take(&by.id, ROOM_BYTES - NOTE).is_none());
        let mut left = NOTE - cut.len();
        while left > 0 {
            left = left.saturating_sub(piece(&mut stream).await.len());
        }
        drop(cut);
        // The small event after it is held by now.
        until(|| rooms.take(&by.id, ROOM_BYTES - SMALL_BYTES).is_some()).await;
        drop(stream);
        until(|| rooms.take(&by.id, ROOM_BYTES).is_some()).await;
    }
}
