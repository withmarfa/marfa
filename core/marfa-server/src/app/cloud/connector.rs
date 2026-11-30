//! Runs and supervises the tunnel connector that carries a linked instance's traffic through Marfa Cloud.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::process::{Child, ChildStderr, ChildStdout, Command};
use tokio::sync::watch;
use tokio::time::Instant;

use super::client::{self, Answer, Method};
use super::connector_guard::{EXITED, SPAWN_FAILED, SPAWNED};
use super::store::{self, State};
use super::worker::{end_by_service, unauthorized, write_link};
use super::{LINK_CREDENTIAL, TUNNEL_TOKEN, announce_if_linked, seal, text_at};
use crate::app::App;
use crate::app::access::Caller;
use crate::app::clock::Stamp;
use crate::settings::sealed::Secret;
use crate::settings::start::DatabasePath;

const PROGRAM: &str = "cloudflared";
pub(super) const TOKEN_FILE: &str = "tunnel-token";
const FIRST_WAIT: Duration = Duration::from_secs(1);
const MOST_WAIT: Duration = Duration::from_secs(60);
/// Caps the wait requested by Marfa Cloud before the next token request.
const MOST_TOKEN_WAIT: Duration = Duration::from_secs(60 * 60);
const START_FAILURE_LIMIT: u32 = 3;
const POLL_UNTIL_READY: Duration = Duration::from_secs(1);
const POLL_WHILE_READY: Duration = Duration::from_secs(5);
const POLL_TIMEOUT: Duration = Duration::from_secs(1);
const DRAIN_FOR: Duration = Duration::from_millis(500);
const MOST_LINE: usize = 2_000;
/// What the connector prints when the edge refuses its token or has no tunnel for it.
const REFUSALS: [&str; 2] = [
    "Unauthorized: Invalid tunnel secret",
    "Failed to get tunnel",
];
/// The only variables of the server's own environment the connector gets.
const KEPT_ENVIRONMENT: [&str; 5] = ["HOME", "TMPDIR", "TZ", "SSL_CERT_FILE", "SSL_CERT_DIR"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Condition {
    Stopped,
    Starting,
    Connected,
    Reconnecting,
    Failed,
}

impl Condition {
    fn word(self) -> &'static str {
        match self {
            Condition::Stopped => "stopped",
            Condition::Starting => "starting",
            Condition::Connected => "connected",
            Condition::Reconnecting => "reconnecting",
            Condition::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy)]
struct Shown {
    condition: Condition,
    since: Stamp,
    reason: Option<&'static str>,
}

pub struct Connector {
    shown: Mutex<Shown>,
    /// The link the connector is to run for, if any.
    wanted: watch::Sender<Option<String>>,
    stopped: watch::Sender<bool>,
    running: watch::Sender<bool>,
    /// Whether a connector is being run or supervised for a link.
    serving: watch::Sender<bool>,
}

impl Connector {
    pub fn new(since: Stamp) -> Connector {
        Connector {
            shown: Mutex::new(Shown {
                condition: Condition::Stopped,
                since,
                reason: None,
            }),
            wanted: watch::Sender::new(None),
            stopped: watch::Sender::new(false),
            running: watch::Sender::new(false),
            serving: watch::Sender::new(false),
        }
    }

    pub fn to_json(&self) -> Value {
        let shown = *self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let mut body = json!({ "state": shown.condition.word(), "since": shown.since.text() });
        if let Some(reason) = shown.reason {
            body["reason"] = reason.into();
        }
        body
    }

    /// Says which link the connector is to run for; none stops it.
    pub fn want(&self, link_id: Option<String>) {
        self.wanted.send_if_modified(|wanted| {
            let changed = *wanted != link_id;
            *wanted = link_id;
            changed
        });
    }

    pub fn stop(&self) {
        self.stopped.send_replace(true);
    }

    /// Waits until no connector is run or supervised.
    pub async fn quiet(&self) {
        let mut serving = self.serving.subscribe();
        let _ = serving.wait_for(|serving| !*serving).await;
    }

    pub async fn idle(&self) {
        let mut running = self.running.subscribe();
        let _ = running.wait_for(|running| !*running).await;
    }

    fn take(&self, condition: Condition, reason: Option<&'static str>, since: Stamp) -> bool {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        if shown.condition == condition && shown.reason == reason {
            return false;
        }
        *shown = Shown {
            condition,
            since,
            reason,
        };
        true
    }
}

pub fn start(app: &Arc<App>) {
    let app = app.clone();
    app.cloud.connector.running.send_replace(true);
    let mut watching = Watching {
        wanted: app.cloud.connector.wanted.subscribe(),
        stopped: app.cloud.connector.stopped.subscribe(),
    };
    tokio::spawn(async move {
        let path = token_path(&app.settings.start.database);
        let _ = tokio::task::spawn_blocking(move || {
            if path.exists()
                && let Ok(_lock) = crate::server_lock::take(&path.with_file_name("connector.lock"))
            {
                remove_token_file(&path);
            }
        })
        .await;
        while let Some(link_id) = watching.next_link().await {
            app.cloud.connector.serving.send_replace(true);
            serve(&app, &mut watching, &link_id).await;
            app.cloud.connector.serving.send_replace(false);
        }
        app.cloud.connector.running.send_replace(false);
    });
}

struct Watching {
    wanted: watch::Receiver<Option<String>>,
    stopped: watch::Receiver<bool>,
}

impl Watching {
    fn gone(&self, link_id: &str) -> bool {
        *self.stopped.borrow() || self.wanted.borrow().as_deref() != Some(link_id)
    }

    async fn until_gone(&mut self, link_id: &str) {
        let Watching { wanted, stopped } = self;
        tokio::select! {
            () = async { let _ = wanted.wait_for(|wanted| wanted.as_deref() != Some(link_id)).await; } => {}
            () = async { let _ = stopped.wait_for(|stopped| *stopped).await; } => {}
        }
    }

    async fn next_link(&mut self) -> Option<String> {
        if *self.stopped.borrow() {
            return None;
        }
        let Watching { wanted, stopped } = self;
        tokio::select! {
            link_id = async { wanted.wait_for(Option::is_some).await.ok().and_then(|link_id| link_id.clone()) } => link_id,
            () = async { let _ = stopped.wait_for(|stopped| *stopped).await; } => None,
        }
    }

    async fn pause(&mut self, link_id: &str, wait: Duration) -> bool {
        tokio::select! {
            () = self.until_gone(link_id) => false,
            () = tokio::time::sleep(wait) => true,
        }
    }
}

struct Backoff(Duration);

impl Backoff {
    fn new() -> Backoff {
        Backoff(FIRST_WAIT)
    }

    fn next(&mut self) -> Duration {
        let wait = self.0;
        self.0 = (self.0 * 2).min(MOST_WAIT);
        wait
    }

    fn reset(&mut self) {
        self.0 = FIRST_WAIT;
    }
}

enum Ended {
    /// The link is no longer wanted, or the server stops.
    Unwanted,
    /// The connector could not be run.
    Missing,
    /// The link has no tunnel token that opens, or the connector could not be given one.
    Token,
    Retry,
    SocketUnavailable,
    Configuring(Option<Duration>),
    Exited {
        connected: bool,
    },
    Refused,
}

async fn serve(app: &Arc<App>, watching: &mut Watching, link_id: &str) {
    let mut waits = Backoff::new();
    // Honor Marfa Cloud's retry delay before restarting with a refused token.
    let mut asking = false;
    let mut ever_connected = false;
    let mut failed_starts = 0u32;
    while !watching.gone(link_id) {
        let ended = match tunnel_token(app, link_id).await {
            Ok(token) => {
                let tried = if std::mem::take(&mut asking) {
                    Ended::Refused
                } else {
                    attempt(
                        app,
                        watching,
                        link_id,
                        &token,
                        failed_starts == 0,
                        &mut ever_connected,
                    )
                    .await
                };
                match tried {
                    Ended::Refused => match renew(app, link_id, &token).await {
                        Renewed::Changed => {
                            waits.reset();
                            continue;
                        }
                        Renewed::Wait(wait) => {
                            asking = true;
                            report(app, Condition::Failed, Some("refused")).await;
                            if !watching.pause(link_id, wait).await {
                                break;
                            }
                            continue;
                        }
                        Renewed::Same | Renewed::Gone => Ended::Refused,
                    },
                    other => other,
                }
            }
            Err(ended) => ended,
        };
        match ended {
            Ended::Unwanted => break,
            Ended::Retry => {
                if ever_connected {
                    report(app, Condition::Reconnecting, None).await;
                }
            }
            Ended::Missing => report(app, Condition::Failed, Some("missing")).await,
            Ended::Token => report(app, Condition::Failed, Some("token")).await,
            Ended::SocketUnavailable => {
                report(app, Condition::Failed, Some("socket_unavailable")).await
            }
            Ended::Configuring(wait) => {
                report(app, Condition::Failed, Some("origin_unconfirmed")).await;
                if let Some(wait) = wait {
                    if !watching.pause(link_id, wait).await {
                        break;
                    }
                    continue;
                }
            }
            Ended::Refused => report(app, Condition::Failed, Some("refused")).await,
            Ended::Exited { connected } => {
                if connected {
                    waits.reset();
                }
                failed_starts = failed_starts.saturating_add(1);
                if ever_connected {
                    report(app, Condition::Reconnecting, None).await;
                } else if failed_starts >= START_FAILURE_LIMIT {
                    report(app, Condition::Failed, Some("never_connected")).await;
                }
            }
        }
        if !watching.pause(link_id, waits.next()).await {
            break;
        }
    }
    report(app, Condition::Stopped, None).await;
}

async fn report(app: &Arc<App>, condition: Condition, reason: Option<&'static str>) {
    if !app
        .cloud
        .connector
        .take(condition, reason, app.clock.instant())
    {
        return;
    }
    tracing::info!(
        state = condition.word(),
        "The tunnel connector changed state"
    );
    if condition == Condition::Stopped {
        return;
    }
    let writing = app.clone();
    let announced = app
        .write(&Caller::Server, "cloud.connector", move |unit| {
            announce_if_linked(unit, &writing)
        })
        .await;
    if let Err(refusal) = announced {
        tracing::warn!(
            code = refusal.code.wire(),
            "The state of the tunnel connector could not be announced"
        );
    }
}

async fn tunnel_token(app: &Arc<App>, link_id: &str) -> Result<Secret, Ended> {
    let link = match app.db.read(store::read).await {
        Ok(link) => link,
        Err(refusal) => {
            tracing::warn!(
                code = refusal.code.wire(),
                "The link could not be read to start the tunnel connector, which is tried again"
            );
            return Err(Ended::Retry);
        }
    }
    .filter(|link| link.link_id == link_id && link.state == State::Linked)
    .ok_or(Ended::Token)?;
    let path = app
        .cloud
        .tunnel
        .open(app, None)
        .await
        .ok_or(Ended::SocketUnavailable)?;
    let path = path.to_str().ok_or(Ended::SocketUnavailable)?;
    if link.origin_socket.as_deref() != Some(path) {
        let credential = link
            .link_credential
            .as_ref()
            .and_then(|s| app.settings.sealer().open(LINK_CREDENTIAL, s))
            .ok_or(Ended::Token)?;
        let answer = client::send(
            app,
            Method::Post(json!({"origin_socket": path})),
            "/link/token",
            Some(&credential),
        )
        .await
        .map_err(|_| Ended::Configuring(None))?;
        if unauthorized(&answer) {
            end_by_service(app, &link, false)
                .await
                .map_err(|_| Ended::Configuring(None))?;
            app.cloud.wake();
            return Err(Ended::Unwanted);
        }
        if answer.status != 200
            || answer.body.get("origin_socket").and_then(Value::as_str) != Some(path)
        {
            return Err(Ended::Configuring(token_delay(&answer)));
        }
        let fresh = text_at(&answer.body, "tunnel_token").ok_or(Ended::Configuring(None))?;
        let sealed =
            seal(app.settings.sealer(), TUNNEL_TOKEN, fresh.clone()).map_err(|_| Ended::Token)?;
        let socket = path.to_owned();
        let kept = write_link(app, "cloud.link_token", link_id, move |_, link| {
            if link.state != State::Linked {
                return Err(crate::app::refusal::Refusal::new(
                    crate::app::refusal::Code::Conflict,
                    "The Cloud link changed.",
                ));
            }
            link.tunnel_token = Some(sealed);
            link.origin_socket = Some(socket);
            Ok(())
        })
        .await;
        if !matches!(kept, Ok(true)) {
            return Err(Ended::Configuring(None));
        }
        return Ok(Secret::new(fresh));
    }
    let token = link
        .tunnel_token
        .as_ref()
        .and_then(|sealed| app.settings.sealer().open(TUNNEL_TOKEN, sealed))
        .ok_or(Ended::Token)?;
    Ok(token)
}

enum Renewed {
    /// Marfa Cloud gave another token, which is kept.
    Changed,
    Same,
    /// Marfa Cloud does not know the link, which is ended here.
    Gone,
    Wait(Duration),
}

/// What Marfa Cloud's answer to the request for the link's tunnel token says.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Fresh(String),
    Same,
    Ended,
    Wait(Duration),
}

fn token_delay(answer: &Answer) -> Option<Duration> {
    matches!(answer.status, 429 | 503).then(|| {
        answer
            .retry_after
            .unwrap_or(MOST_WAIT)
            .clamp(FIRST_WAIT, MOST_TOKEN_WAIT)
    })
}

fn read_of(answer: &Answer, refused: &str) -> Asked {
    if let Some(wait) = token_delay(answer) {
        return Asked::Wait(wait);
    }
    match answer.status {
        200 => match text_at(&answer.body, "tunnel_token").filter(|fresh| fresh != refused) {
            Some(fresh) => Asked::Fresh(fresh),
            None => Asked::Same,
        },
        401 if unauthorized(answer) => Asked::Ended,
        _ => Asked::Same,
    }
}

async fn renew(app: &Arc<App>, link_id: &str, refused: &Secret) -> Renewed {
    let link = match app.db.read(store::read).await {
        Ok(link) => link,
        Err(refusal) => {
            tracing::warn!(
                code = refusal.code.wire(),
                "The link could not be read to ask Marfa Cloud for a new tunnel token"
            );
            return Renewed::Same;
        }
    };
    let Some(link) = link.filter(|link| link.link_id == link_id && link.state == State::Linked)
    else {
        return Renewed::Same;
    };
    let Some(credential) = link
        .link_credential
        .as_ref()
        .and_then(|sealed| app.settings.sealer().open(LINK_CREDENTIAL, sealed))
    else {
        return Renewed::Same;
    };
    let answer = client::send(
        app,
        Method::Post(json!({})),
        "/link/token",
        Some(&credential),
    )
    .await;
    match answer.map(|answer| read_of(&answer, refused.expose())) {
        Ok(Asked::Fresh(fresh)) => keep(app, link_id, fresh).await,
        Ok(Asked::Ended) => {
            if let Err(refusal) = end_by_service(app, &link, false).await {
                tracing::warn!(
                    code = refusal.code.wire(),
                    "The link Marfa Cloud ended could not be ended here"
                );
            }
            app.cloud.wake();
            Renewed::Gone
        }
        Ok(Asked::Wait(wait)) => Renewed::Wait(wait),
        Ok(Asked::Same) | Err(_) => Renewed::Same,
    }
}

async fn keep(app: &Arc<App>, link_id: &str, fresh: String) -> Renewed {
    let Ok(sealed) = seal(app.settings.sealer(), TUNNEL_TOKEN, fresh) else {
        return Renewed::Same;
    };
    let kept = write_link(app, "cloud.link_token", link_id, move |_, link| {
        if link.state == State::Linked {
            link.tunnel_token = Some(sealed);
        }
        Ok(())
    })
    .await;
    match kept {
        Ok(true) => Renewed::Changed,
        Ok(false) | Err(_) => Renewed::Same,
    }
}

/// Runs the connector once, and leaves it ended and its token file removed.
async fn attempt(
    app: &Arc<App>,
    watching: &mut Watching,
    link_id: &str,
    token: &Secret,
    first_start: bool,
    ever_connected: &mut bool,
) -> Ended {
    let configured = app.settings.start.connector.clone();
    let Ok(Some(program)) =
        tokio::task::spawn_blocking(move || locate(configured.as_deref())).await
    else {
        return Ended::Missing;
    };
    let database = app.settings.start.database.clone();
    let Ok(Ok((file, lock))) = tokio::task::spawn_blocking(move || {
        let file = prepare_token_file(&database)?;
        let lock = crate::server_lock::take(&file.with_file_name("connector.lock"))
            .map_err(|error| io::Error::other(format!("connector lock: {error:?}")))?;
        Ok::<_, io::Error>((file, lock))
    })
    .await
    else {
        return Ended::Token;
    };
    let Some(port) = free_port().await else {
        return Ended::Retry;
    };
    let mut guard = match spawn(&program, port, &file, &lock) {
        Ok(child) => child,
        Err(error) => {
            tracing::warn!(error = %error, "The tunnel connector could not be run");
            return Ended::Missing;
        }
    };
    let path = file.clone();
    let text = token.expose().to_owned();
    let written = tokio::task::spawn_blocking(move || write_token_file(&path, &text)).await;
    let ended = if !matches!(written, Ok(Ok(()))) {
        Ended::Token
    } else if let Err(ended) = guard.launch().await {
        ended
    } else {
        if first_start && !*ever_connected {
            report(app, Condition::Starting, None).await;
        }
        run(app, watching, link_id, token, &mut guard, ever_connected).await
    };
    guard.finish().await;
    let _ = tokio::task::spawn_blocking(move || {
        remove_token_file(&file);
        drop(lock);
    })
    .await;
    ended
}

async fn run(
    app: &Arc<App>,
    watching: &mut Watching,
    link_id: &str,
    token: &Secret,
    guard: &mut Guard,
    ever_connected: &mut bool,
) -> Ended {
    let Guard {
        child, pipe, port, ..
    } = guard;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Ended::Retry;
    };
    let mut output = Output::new(stdout, stderr, token);
    let mut connected = false;
    let mut ever = false;
    let mut poll_at = Instant::now() + POLL_UNTIL_READY;
    loop {
        tokio::select! {
            () = watching.until_gone(link_id) => break Ended::Unwanted,
            line = output.next() => {
                if let Some(refused) = line && refused {
                    break Ended::Refused;
                }
            }
            message = pipe.read_u8() => {
                output.drain().await;
                break if output.refused {
                    Ended::Refused
                } else if matches!(message, Ok(EXITED)) {
                    Ended::Exited { connected: ever }
                } else {
                    Ended::Retry
                };
            }
            () = tokio::time::sleep_until(poll_at) => {
                let ready = ready(*port).await;
                let next = match (connected, ready) {
                    (false, true) => Some(Condition::Connected),
                    (true, false) => Some(Condition::Reconnecting),
                    _ => None,
                };
                connected = ready;
                ever |= ready;
                *ever_connected |= ready;
                if let Some(condition) = next {
                    report(app, condition, None).await;
                }
                poll_at = Instant::now() + if connected { POLL_WHILE_READY } else { POLL_UNTIL_READY };
            }
        }
    }
}

/// The connector's output, read a line at a time, with the token kept out of what is logged.
struct Output<'a> {
    stdout: Option<Lines<BufReader<ChildStdout>>>,
    stderr: Option<Lines<BufReader<ChildStderr>>>,
    token: &'a Secret,
    refused: bool,
}

impl<'a> Output<'a> {
    fn new(stdout: ChildStdout, stderr: ChildStderr, token: &'a Secret) -> Output<'a> {
        Output {
            stdout: Some(BufReader::new(stdout).lines()),
            stderr: Some(BufReader::new(stderr).lines()),
            token,
            refused: false,
        }
    }

    /// The caller must bound the wait because both streams can close.
    async fn next(&mut self) -> Option<bool> {
        let Output { stdout, stderr, .. } = self;
        let line = tokio::select! {
            line = next_line(stdout) => line,
            line = next_line(stderr) => line,
        };
        let text = line?;
        let refused = self.note(&text);
        Some(refused)
    }

    fn note(&mut self, text: &str) -> bool {
        let line = tidy(text, self.token.expose());
        if REFUSALS.iter().any(|text| line.contains(text)) {
            self.refused = true;
        }
        if line.contains(" ERR ") || line.contains(" WRN ") {
            tracing::warn!(line = %line, "The tunnel connector printed a line");
        } else {
            tracing::info!(line = %line, "The tunnel connector printed a line");
        }
        self.refused
    }

    async fn drain(&mut self) {
        let _ = tokio::time::timeout(DRAIN_FOR, async {
            while let Some(refused) = self.next_or_end().await {
                let _ = refused;
            }
        })
        .await;
    }

    async fn next_or_end(&mut self) -> Option<bool> {
        if self.stdout.is_none() && self.stderr.is_none() {
            return None;
        }
        self.next().await
    }
}

/// The next line of `lines`, never after it ends or fails: that stream is closed and the other goes on.
async fn next_line<R: tokio::io::AsyncRead + Unpin>(
    lines: &mut Option<Lines<BufReader<R>>>,
) -> Option<String> {
    let Some(open) = lines else {
        return std::future::pending().await;
    };
    match open.next_line().await {
        Ok(Some(line)) => Some(line),
        Ok(None) | Err(_) => {
            *lines = None;
            std::future::pending().await
        }
    }
}

/// A line as it is logged: no control characters, no longer than it need be, and no token.
fn tidy(text: &str, token: &str) -> String {
    let mut line: String = text
        .chars()
        .filter(|character| !character.is_control() || *character == '\t')
        .take(MOST_LINE)
        .collect();
    if !token.is_empty() {
        line = line.replace(token, "[token]");
    }
    line
}

struct Guard {
    leader: Child,
    lifetime: UnixStream,
    child: Child,
    pipe: UnixStream,
    port: u16,
}

impl Guard {
    async fn launch(&mut self) -> Result<(), Ended> {
        self.pipe.write_u8(1).await.map_err(|_| Ended::Retry)?;
        match self.pipe.read_u8().await {
            Ok(SPAWNED) => Ok(()),
            Ok(SPAWN_FAILED) => Err(Ended::Missing),
            _ => Err(Ended::Retry),
        }
    }

    async fn finish(mut self) {
        let _ = self.pipe.shutdown().await;
        let _ = tokio::io::copy(&mut self.pipe, &mut tokio::io::sink()).await;
        let _ = self.lifetime.shutdown().await;
        let _ = tokio::io::copy(&mut self.lifetime, &mut tokio::io::sink()).await;
        // An unreaped leader reserves the group even if it died before cleanup.
        if let Some(group) = self
            .leader
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        let _ = self.child.wait().await;
        let _ = self.leader.wait().await;
    }
}

fn spawn(program: &Path, port: u16, file: &Path, lock: &fs::File) -> io::Result<Guard> {
    use std::os::unix::fs::PermissionsExt;
    let executable = fs::metadata(program)?;
    if !executable.is_file() || executable.permissions().mode() & 0o111 == 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "the connector is not executable",
        ));
    }
    let (mut group, lifetime) = supervisor(super::connector_guard::GROUP_ARG, lock)?;
    let (mut command, pipe) = supervisor(super::connector_guard::ARG, lock)?;
    let leader = group.arg(file).process_group(0).spawn()?;
    let group_id = leader
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .ok_or_else(|| io::Error::other("missing connector group leader"))?;
    command
        .arg(program)
        .arg(format!("127.0.0.1:{port}"))
        .arg(file)
        .process_group(group_id)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in KEPT_ENVIRONMENT {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    Ok(Guard {
        child: command.spawn()?,
        pipe,
        port,
        leader,
        lifetime,
    })
}

fn supervisor(mode: &str, lock: &fs::File) -> io::Result<(Command, UnixStream)> {
    let (parent, child) = std::os::unix::net::UnixStream::pair()?;
    parent.set_nonblocking(true)?;
    let pipe = UnixStream::from_std(parent)?;
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg(mode)
        .env_clear()
        .stdin(Stdio::from(OwnedFd::from(child)))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // The lock follows the group leader, guard and connector until cleanup.
    let inherited = lock.try_clone()?;
    // SAFETY: fcntl is async-signal-safe and changes only the child's descriptor.
    unsafe {
        command.pre_exec(move || {
            rustix::io::fcntl_setfd(&inherited, rustix::io::FdFlags::empty()).map_err(Into::into)
        });
    }
    Ok((command, pipe))
}

/// A loopback port that was free.
async fn free_port() -> Option<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.ok()?;
    listener.local_addr().ok().map(|address| address.port())
}

/// Asks the connector's `/ready`, which reports each change in both directions; any answer but 200, or none, is no.
async fn ready(port: u16) -> bool {
    let asked = async {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        stream
            .write_all(b"GET /ready HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
            .await
            .ok()?;
        let mut start = [0u8; 12];
        stream.read_exact(&mut start).await.ok()?;
        Some(is_ok(&start))
    };
    tokio::time::timeout(POLL_TIMEOUT, asked)
        .await
        .ok()
        .flatten()
        .unwrap_or(false)
}

fn is_ok(start: &[u8]) -> bool {
    start.starts_with(b"HTTP/1.") && start.get(8..12) == Some(b" 200")
}

/// The file to run, which is only ever one the owner or the installation put in place.
fn locate(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = configured {
        return Some(path.to_path_buf());
    }
    beside(&std::env::current_exe().ok()?)
}

/// The connector in the folder of `executable` itself, after every link to it is followed.
fn beside(executable: &Path) -> Option<PathBuf> {
    Some(fs::canonicalize(executable).ok()?.parent()?.join(PROGRAM))
}

/// Where the token's file is: in a folder of its own beside the database, which only the server's account reaches.
fn token_folder(database: &DatabasePath) -> PathBuf {
    match database.file() {
        Some(file) => file
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .join("connector"),
        None => std::env::temp_dir().join(format!("marfa-connector-{}", std::process::id())),
    }
}

fn token_path(database: &DatabasePath) -> PathBuf {
    token_folder(database).join(TOKEN_FILE)
}

fn prepare_token_file(database: &DatabasePath) -> io::Result<PathBuf> {
    let folder = std::path::absolute(token_folder(database))?;
    match DirBuilder::new().mode(0o700).create(&folder) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let found = fs::symlink_metadata(&folder)?;
    if !found.is_dir()
        || found.uid() != rustix::process::geteuid().as_raw()
        || found.mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "the folder is not the server's alone",
        ));
    }
    Ok(folder.join(TOKEN_FILE))
}

fn write_token_file(path: &Path, token: &str) -> io::Result<()> {
    write_token_with(path, token, |file, text| file.write_all(text.as_bytes()))
}

fn write_token_with(
    path: &Path,
    token: &str,
    fill: impl FnOnce(&mut fs::File, &str) -> io::Result<()>,
) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    if let Err(error) = fill(&mut file, token) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

pub(super) fn remove_token_file(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != ErrorKind::NotFound
    {
        tracing::warn!(error = %error, "The file of the tunnel token could not be removed");
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn a_failure_waits_twice_as_long_each_time_up_to_a_minute_and_a_good_run_starts_over() {
        let mut waits = Backoff::new();
        let seconds: Vec<u64> = (0..9).map(|_| waits.next().as_secs()).collect();
        assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        waits.reset();
        assert_eq!(waits.next().as_secs(), 1);
    }

    #[test]
    fn a_line_loses_its_token_and_its_control_characters_and_is_cut_short() {
        let token = "eyJhIjoiYWNjb3VudCJ9";
        assert_eq!(
            tidy(&format!("INF token {token} used {token}"), token),
            "INF token [token] used [token]"
        );
        assert_eq!(tidy("one\u{1b}[31m\ttwo\r", token), "one[31m\ttwo");
        assert_eq!(tidy(&"x".repeat(5_000), token).len(), MOST_LINE);
        assert_eq!(tidy("anything", ""), "anything");
    }

    #[test]
    fn only_a_200_from_the_connector_reads_as_ready() {
        assert!(is_ok(b"HTTP/1.1 200 "));
        assert!(is_ok(b"HTTP/1.0 200 "));
        assert!(!is_ok(b"HTTP/1.1 503 "));
        assert!(!is_ok(b"HTTP/1.1 204 "));
        assert!(!is_ok(b"SSH-2.0-open"));
        assert!(!is_ok(b""));
    }

    #[test]
    fn the_connector_beside_the_server_is_found_through_every_link_and_one_that_is_named_is_used_as_named()
     {
        let named = PathBuf::from("/opt/connector/cloudflared");
        assert_eq!(locate(Some(&named)), Some(named));
        let found = locate(None).unwrap();
        assert_eq!(found.file_name().unwrap(), PROGRAM);
        assert!(found.is_absolute());

        let dir = TempDir::new().unwrap();
        let real = dir.path().join("libexec");
        fs::create_dir(&real).unwrap();
        fs::create_dir(dir.path().join("bin")).unwrap();
        fs::write(real.join("marfa-server"), "").unwrap();
        std::os::unix::fs::symlink(
            "../libexec/marfa-server",
            dir.path().join("bin").join("marfa"),
        )
        .unwrap();
        assert_eq!(
            beside(&dir.path().join("bin").join("marfa")),
            Some(fs::canonicalize(&real).unwrap().join(PROGRAM))
        );
        assert_eq!(beside(&dir.path().join("bin").join("missing")), None);
    }

    #[test]
    fn the_token_is_written_to_a_file_only_the_server_reads_and_replaces_one_left_behind() {
        let dir = TempDir::new().unwrap();
        let database = DatabasePath::File(dir.path().join("marfa.db"));
        let first = prepare_token_file(&database).unwrap();
        write_token_file(&first, "first").unwrap();
        assert_eq!(
            first.canonicalize().unwrap(),
            token_path(&database).canonicalize().unwrap()
        );
        assert_eq!(fs::read_to_string(&first).unwrap(), "first");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&first), 0o600);
        assert_eq!(mode(first.parent().unwrap()), 0o700);
        write_token_file(&first, "second").unwrap();
        assert_eq!(fs::read_to_string(&first).unwrap(), "second");
    }

    #[test]
    fn a_token_file_that_could_not_be_filled_is_removed() {
        let dir = TempDir::new().unwrap();
        let database = DatabasePath::File(dir.path().join("marfa.db"));
        let path = prepare_token_file(&database).unwrap();
        let failed = write_token_with(&path, "token", |file, _| {
            file.write_all(b"tok")?;
            Err(io::Error::new(ErrorKind::StorageFull, "the disk is full"))
        })
        .unwrap_err();
        assert_eq!(failed.kind(), ErrorKind::StorageFull);
        assert!(!token_path(&database).exists());
        // The witness: the same write that does not fail leaves the file.
        write_token_with(&path, "token", |file, text| file.write_all(text.as_bytes())).unwrap();
        assert!(path.exists());
    }

    fn answered(status: u16, body: Value, retry_after: Option<u64>) -> Answer {
        Answer {
            status,
            body,
            retry_after: retry_after.map(Duration::from_secs),
        }
    }

    #[test]
    fn only_marfa_clouds_own_401_ends_the_link_and_a_limit_is_waited_out() {
        let seconds = |count: u64| Asked::Wait(Duration::from_secs(count));
        let unauthorized = json!({ "error": { "code": "unauthorized" } });
        let proxy = json!({ "error": { "code": "proxy_auth_required" } });
        let cases = [
            (
                "a new token",
                answered(200, json!({ "tunnel_token": "new" }), None),
                Asked::Fresh("new".into()),
            ),
            (
                "the same token",
                answered(200, json!({ "tunnel_token": "old" }), None),
                Asked::Same,
            ),
            ("no token", answered(200, json!({}), None), Asked::Same),
            (
                "its own 401",
                answered(401, unauthorized, None),
                Asked::Ended,
            ),
            ("a proxy's 401", answered(401, proxy, None), Asked::Same),
            (
                "a 401 with no body",
                answered(401, Value::Null, None),
                Asked::Same,
            ),
            ("a limit", answered(429, json!({}), Some(37)), seconds(37)),
            (
                "a limit with no wait",
                answered(429, json!({}), None),
                seconds(60),
            ),
            (
                "a limit with no seconds",
                answered(429, json!({}), Some(0)),
                seconds(1),
            ),
            (
                "a limit that is absurd",
                answered(429, json!({}), Some(u64::MAX / 2)),
                seconds(3600),
            ),
            (
                "no answer from Cloudflare",
                answered(503, json!({}), Some(60)),
                seconds(60),
            ),
            (
                "no answer and no wait",
                answered(503, Value::Null, None),
                seconds(60),
            ),
            ("a fault", answered(500, json!({}), Some(60)), Asked::Same),
            ("no such route", answered(404, json!({}), None), Asked::Same),
        ];
        for (what, answer, wanted) in cases {
            assert_eq!(read_of(&answer, "old"), wanted, "{what}");
        }
    }

    #[test]
    fn a_folder_others_can_reach_is_not_one_the_token_is_written_in() {
        let dir = TempDir::new().unwrap();
        let database = DatabasePath::File(dir.path().join("marfa.db"));
        let folder = dir.path().join("connector");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        let refused = prepare_token_file(&database).unwrap_err();
        assert_eq!(refused.kind(), ErrorKind::PermissionDenied);
        assert!(!folder.join(TOKEN_FILE).exists());
    }
}
