pub mod renewal;
pub mod request;

use std::fs::File;
use std::io::Read;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use marfa_core::contract::CONTRACT_VERSION;
use marfa_core::http::{Call, CallBody, Http, Renew, Reply, ReplyBody};
use marfa_core::{ContractRefusal, Core, CoreError, Server};
use serde_json::Value;

use crate::auth;
use crate::cleartext;
use crate::credentials::{self, Kept};
use crate::error::CliError;
#[cfg(test)]
use crate::error::Exit;
use crate::profiles::{Chosen, ChosenBy, Profile};
use request::{Body, Request};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialSource {
    Flag,
    Environment,
    Keychain,
    KeyCommand,
}

impl CredentialSource {
    pub fn as_str(self) -> &'static str {
        match self {
            CredentialSource::Flag => "--key",
            CredentialSource::Environment => "MARFA_API_KEY",
            CredentialSource::Keychain => "keychain",
            CredentialSource::KeyCommand => "key_command",
        }
    }
}

pub struct Remote {
    http: Http,
    url: String,
    origin: String,
    credential: Option<CredentialSource>,
    held: Arc<Held>,
    local: bool,
    profile: Option<Arc<Profile>>,
    keyed: Mutex<Option<Http>>,
}

/// Some doors do their work before they answer: a restore, a bulk write, a housekeeping job run on the spot.
const ANSWER_BUDGET: Duration = Duration::from_secs(90);

/// The event stream's keepalive comes well inside it, so a connection that has dropped without a word ends the command instead of holding it.
const STREAM_IDLE: Duration = Duration::from_secs(45);

/// A renewal replaces it while a command runs, so what the command reports afterward is the credential that was sent last.
#[derive(Default)]
struct Held {
    bearer: Mutex<Option<String>>,
    kept: Mutex<Option<Kept>>,
}

impl Held {
    fn of(bearer: Option<String>, kept: Option<Kept>) -> Arc<Held> {
        Arc::new(Held {
            bearer: Mutex::new(bearer),
            kept: Mutex::new(kept),
        })
    }

    fn bearer(&self) -> Option<String> {
        lock(&self.bearer).clone()
    }

    fn kept(&self) -> Option<Kept> {
        lock(&self.kept).clone()
    }

    fn refreshable(&self) -> bool {
        matches!(
            &*lock(&self.kept),
            Some(Kept::Token {
                refresh_token: Some(_),
                ..
            })
        )
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// `profile` is set only where neither `--url` nor `--key` is, and then the other two are not read.
#[derive(Default, Clone)]
pub struct Named {
    pub url: Option<String>,
    pub key: Option<String>,
    pub profile: Option<Chosen>,
}

impl std::fmt::Debug for Named {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Named")
            .field("url", &self.url)
            .field("key", &self.key.as_ref().map(|_| ".."))
            .field("profile", &self.profile)
            .finish()
    }
}

impl Named {
    /// `MARFA_PROFILE` is not counted: such a command does not read it.
    pub fn on_command_line(&self) -> bool {
        self.url.is_some()
            || self.key.is_some()
            || self
                .profile
                .as_ref()
                .is_some_and(|chosen| chosen.by == ChosenBy::Flag)
    }

    pub fn chosen_profile(&self) -> Result<Option<Arc<Profile>>, CliError> {
        self.profile.as_ref().map(Chosen::profile).transpose()
    }

    pub fn session(&self) -> Result<Session, CliError> {
        match crate::keyfile::active() {
            Some(held) => Named::of(held?).own_session(),
            None => self.own_session(),
        }
    }

    fn of(held: crate::keyfile::KeyFile) -> Named {
        Named {
            url: Some(held.url),
            key: Some(held.key),
            profile: None,
        }
    }

    fn own_session(&self) -> Result<Session, CliError> {
        // Opening a working copy is offline. Its transport verifies a new
        // origin before the first call, including a refused token's renewal.
        let remote = Remote::resolve_with_renewal(self, false)?;
        let key = remote.key_now()?.ok_or_else(|| remote.no_credential())?;
        Ok(Session {
            server: Server {
                url: remote.url().to_string(),
                key,
            },
            renew: renewal(&remote),
        })
    }

    /// A key named for one server is never sent to another: otherwise the credential is the keychain's for `origin`. A copy that records none takes this command's.
    pub fn session_for(&self, origin: Option<&str>) -> Result<Session, CliError> {
        match crate::keyfile::active() {
            Some(held) => Named::of(held?).own_session_for(origin),
            None => self.own_session_for(origin),
        }
    }

    fn own_session_for(&self, origin: Option<&str>) -> Result<Session, CliError> {
        let Some(origin) = origin else {
            return self.own_session();
        };
        // A key in hand with no server named is refused here, not looked up:
        // one key cannot serve every folder's server.
        match Remote::url_for_call(self) {
            Ok(url) if marfa_core::http::origin_of(&url)? == origin => return self.own_session(),
            Ok(_) | Err(CliError::NoServerNamed) => {}
            Err(error) => return Err(error),
        }
        let kept =
            auth::resolve_credential(origin, false)?.ok_or_else(|| CliError::NoCredential {
                origin: origin.to_string(),
                profile: None,
            })?;
        let bearer = kept.bearer().to_string();
        let remote = Remote::keeping(
            origin,
            origin.to_string(),
            Some(CredentialSource::Keychain),
            Some(bearer.clone()),
            Some(kept),
        )?;
        Ok(Session {
            server: Server {
                url: remote.url().to_string(),
                key: bearer,
            },
            renew: renewal(&remote),
        })
    }

    /// A key in hand with no server is refused, so it is never dropped without a word.
    pub fn session_if_named(&self) -> Result<Option<Session>, CliError> {
        match self.session() {
            Ok(session) => Ok(Some(session)),
            Err(CliError::NoServerNamed | CliError::NoKeychain(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// A hydration, a push or a watch can outlive the signed-in token it started with, so a session carries the way to renew it.
pub struct Session {
    pub server: Server,
    pub renew: Option<Renew>,
}

impl Session {
    pub fn split(session: Option<Session>) -> (Option<Server>, Option<Renew>) {
        match session {
            Some(Session { server, renew }) => (Some(server), renew),
            None => (None, None),
        }
    }
}

pub fn renewing(core: &Core, renew: Option<Renew>) {
    if let Some(renew) = renew {
        core.renew_credential_with(renew);
    }
}

/// Keyed by the bearer refused, so a token another process already rotated is taken as it is rather than refreshed again.
fn renewal(remote: &Remote) -> Option<Renew> {
    if !remote.held.refreshable() {
        return None;
    }
    let origin = remote.origin().to_string();
    let held = Arc::clone(&remote.held);
    Some(Box::new(move |refused: &str| {
        let kept = auth::refresh(&origin, Some(refused)).map_err(renewal_error)?;
        let bearer = kept.bearer().to_string();
        *lock(&held.bearer) = Some(bearer.clone());
        *lock(&held.kept) = Some(kept);
        Ok(bearer)
    }))
}

pub fn renewal_error(error: CliError) -> CoreError {
    match error {
        CliError::Core(core) => core,
        CliError::SignedOut { origin } => CoreError::SignedOut { origin },
        CliError::NoKeychain(reason) => CoreError::NoKeychain(reason),
        CliError::Io(error) => CoreError::Io(error.to_string()),
        CliError::Refused {
            status: 401,
            code,
            message,
            details,
            request_id,
            ..
        } => CoreError::Unauthorized {
            server: Some(Box::new(marfa_core::ServerAnswer {
                status: 401,
                code: (code != marfa_core::UNREAD_CODE).then(|| code.clone()),
                details: details.as_deref().cloned(),
                request_id,
            })),
            code,
            message,
        },
        CliError::Refused {
            status: 429,
            code,
            message,
            retry_after_seconds,
            details,
            request_id,
        } => CoreError::RateLimited {
            code,
            message,
            retry_after_seconds,
            details,
            request_id,
        },
        CliError::Refused {
            status,
            code,
            message,
            details,
            request_id,
            ..
        } => CoreError::Server {
            status,
            code,
            message,
            details,
            request_id,
        },
        CliError::ContractMismatch {
            origin,
            served,
            expected,
            write_sent,
            refusal,
            status,
        } => CoreError::ContractMismatch {
            origin,
            served,
            expected,
            write_sent,
            refusal,
            status,
        },
        CliError::Redirected {
            origin,
            status,
            location,
        } => CoreError::Redirected {
            origin,
            status,
            location,
        },
        other => CoreError::Invalid(other.to_string()),
    }
}

impl Remote {
    pub fn resolve(named: &Named) -> Result<Remote, CliError> {
        Self::resolve_with_renewal(named, true)
    }

    fn resolve_with_renewal(named: &Named, renew_stale: bool) -> Result<Remote, CliError> {
        if let Some(chosen) = &named.profile {
            return Self::for_profile(chosen.profile()?, renew_stale);
        }
        let url = Self::url_for_call(named)?;
        let origin = marfa_core::http::origin_of(&url)?;
        let mut kept = None;
        let (key, credential) = match named.key.clone() {
            Some(key) => (Some(key), Some(CredentialSource::Flag)),
            None => match non_empty(std::env::var("MARFA_API_KEY").ok()) {
                Some(key) => {
                    Self::refuse_key_for_another_server(
                        named,
                        &origin,
                        non_empty(std::env::var("MARFA_API_URL").ok()),
                    )?;
                    (Some(key), Some(CredentialSource::Environment))
                }
                None => match auth::resolve_credential(&origin, renew_stale) {
                    Ok(Some(found)) => {
                        let bearer = found.bearer().to_string();
                        kept = Some(found);
                        (Some(bearer), Some(CredentialSource::Keychain))
                    }
                    Ok(None) => (None, None),
                    Err(error) => return Err(error),
                },
            },
        };
        Remote::keeping(&url, origin, credential, key, kept)
    }

    /// The environment exports the server and its key as a pair.
    fn refuse_key_for_another_server(
        named: &Named,
        origin: &str,
        exported: Option<String>,
    ) -> Result<(), CliError> {
        if named.url.is_none() {
            return Ok(());
        }
        let why = match exported.as_deref().map(marfa_core::http::origin_of) {
            Some(Ok(exported)) if exported == origin => return Ok(()),
            Some(Ok(_)) => format!("not {origin}"),
            Some(Err(_)) => "and MARFA_API_URL is not a server address".to_string(),
            None => "and MARFA_API_URL is unset or empty".to_string(),
        };
        Err(CliError::Usage(format!(
            "MARFA_API_KEY is for the server MARFA_API_URL names, {why}: set MARFA_API_URL to {origin} or pass --key"
        )))
    }

    pub fn handed_key(named: &Named) -> Result<Option<(String, String)>, CliError> {
        Self::handed_key_with(
            named,
            non_empty(std::env::var("MARFA_API_KEY").ok()),
            non_empty(std::env::var("MARFA_API_URL").ok()),
        )
    }

    fn handed_key_with(
        named: &Named,
        environment_key: Option<String>,
        environment_url: Option<String>,
    ) -> Result<Option<(String, String)>, CliError> {
        if named.profile.is_some() {
            return Ok(None);
        }
        // As `resolve` does, an empty `--key` is a key given: no token goes, and the environment's
        // does not stand in for it.
        if named.key.as_deref() == Some("") {
            return Ok(None);
        }
        let from_environment = named.key.is_none();
        let Some(key) = named.key.clone().or(environment_key.clone()) else {
            return Ok(None);
        };
        let url = Self::url_named_with(named, environment_url.clone(), environment_key.is_some())?;
        if from_environment {
            let origin = marfa_core::http::origin_of(&url)?;
            Self::refuse_key_for_another_server(named, &origin, environment_url)?;
        }
        Ok(Some((url, key)))
    }

    /// A profile's server, with the credential the keychain keeps for it or
    /// its key command, and never a key from anywhere else.
    fn for_profile(profile: Arc<Profile>, renew_stale: bool) -> Result<Remote, CliError> {
        let (url, origin) = (profile.url.as_str(), profile.origin.clone());
        let mut remote = if profile.has_key_command() {
            Remote::keeping(url, origin, Some(CredentialSource::KeyCommand), None, None)?
        } else {
            match auth::resolve_credential(&origin, renew_stale)? {
                Some(found) => {
                    let bearer = found.bearer().to_string();
                    Remote::keeping(
                        url,
                        origin,
                        Some(CredentialSource::Keychain),
                        Some(bearer),
                        Some(found),
                    )?
                }
                None => Remote::keeping(url, origin, None, None, None)?,
            }
        };
        remote.profile = Some(profile);
        Ok(remote)
    }

    fn keeping(
        url: &str,
        origin: String,
        credential: Option<CredentialSource>,
        bearer: Option<String>,
        kept: Option<Kept>,
    ) -> Result<Remote, CliError> {
        if bearer.as_deref().is_some_and(|bearer| !bearer.is_empty()) {
            cleartext::guard(url);
        }
        let http = Http::with_timeouts(
            url,
            bearer.as_deref().unwrap_or_default(),
            ANSWER_BUDGET,
            ANSWER_BUDGET,
        )?;
        let remote = Remote {
            http,
            url: url.to_string(),
            origin,
            credential,
            held: Held::of(bearer, kept),
            local: false,
            profile: None,
            keyed: Mutex::new(None),
        };
        if let Some(renew) = renewal(&remote) {
            remote.http.renew_with(renew);
        }
        Ok(remote)
    }

    pub fn local(path: &std::path::Path) -> Result<Remote, CliError> {
        Ok(Remote {
            http: crate::local::http(path)?,
            url: "http://127.0.0.1".into(),
            origin: format!("unix:{}", path.display()),
            credential: None,
            held: Held::of(None, None),
            local: true,
            profile: None,
            keyed: Mutex::new(None),
        })
    }

    pub fn is_local(&self) -> bool {
        self.local
    }

    pub fn url_named(named: &Named) -> Result<String, CliError> {
        Self::url_named_with(named, non_empty(std::env::var("MARFA_API_URL").ok()), false)
    }

    /// A key from `--key` or `MARFA_API_KEY` belongs to the server named with it, so it is never sent to one found in the keychain.
    pub fn url_for_call(named: &Named) -> Result<String, CliError> {
        Self::url_named_with(
            named,
            non_empty(std::env::var("MARFA_API_URL").ok()),
            non_empty(std::env::var("MARFA_API_KEY").ok()).is_some(),
        )
    }

    fn url_named_with(
        named: &Named,
        environment_url: Option<String>,
        environment_key: bool,
    ) -> Result<String, CliError> {
        if let Some(chosen) = &named.profile {
            return Ok(chosen.profile()?.url.clone());
        }
        if let Some(url) = named.url.clone().or(environment_url) {
            return Ok(url);
        }
        if named.key.is_some() || environment_key {
            return Err(CliError::NoServerForKey);
        }
        match credentials::current() {
            Ok(Some(origin)) => Ok(origin),
            // Nothing kept, or a keychain that is off: naming a server is the
            // way on. A keychain that fails to answer may hold one, so its
            // reason is the answer.
            Ok(None) => Err(CliError::NoServerNamed),
            Err(error) => Err(error),
        }
    }

    pub fn bearer(&self) -> Option<String> {
        self.held.bearer()
    }

    pub fn kept(&self) -> Option<Kept> {
        self.held.kept()
    }

    pub fn key_now(&self) -> Result<Option<String>, CliError> {
        self.transport(true)?;
        Ok(self.bearer())
    }

    pub fn profile(&self) -> Option<&Profile> {
        self.profile.as_deref()
    }

    fn no_credential(&self) -> CliError {
        CliError::NoCredential {
            origin: self.origin.clone(),
            profile: self.profile.as_ref().map(|profile| profile.name.clone()),
        }
    }

    /// A key command's key is fetched the first time a request sends a key, so a command that sends none never runs it.
    fn transport(&self, credential: bool) -> Result<Http, CliError> {
        let Some(profile) = self
            .profile
            .as_ref()
            .filter(|profile| credential && !self.local && profile.has_key_command())
        else {
            return Ok(self.http.clone());
        };
        let mut keyed = lock(&self.keyed);
        if let Some(http) = keyed.as_ref() {
            return Ok(http.clone());
        }
        let Some(key) = profile.key_from_command() else {
            return Ok(self.http.clone());
        };
        let key = key?;
        cleartext::guard(&self.url);
        let http = Http::with_timeouts(&self.url, key.expose(), ANSWER_BUDGET, ANSWER_BUDGET)?;
        *lock(&self.held.bearer) = Some(key.expose().to_string());
        *keyed = Some(http.clone());
        Ok(http)
    }

    #[cfg(test)]
    pub(crate) fn holding(url: &str, kept: Kept) -> Result<Remote, CliError> {
        let origin = marfa_core::http::origin_of(url)?;
        Remote::keeping(
            url,
            origin,
            Some(CredentialSource::Keychain),
            Some(kept.bearer().to_string()),
            Some(kept),
        )
    }

    pub fn public_at(url: &str) -> Result<Remote, CliError> {
        let origin = marfa_core::http::origin_of(url)?;
        Remote::keeping(url, origin, None, None, None)
    }

    pub fn keyed(url: &str, key: &str) -> Result<Remote, CliError> {
        let origin = marfa_core::http::origin_of(url)?;
        Remote::keeping(url, origin, None, Some(key.to_string()), None)
    }

    #[cfg(test)]
    pub fn with_http(http: Http, bearer: Option<&str>) -> Remote {
        let origin = http.origin();
        Remote {
            url: origin.clone(),
            http,
            origin,
            credential: None,
            held: Held::of(bearer.map(str::to_string), None),
            local: false,
            profile: None,
            keyed: Mutex::new(None),
        }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn credential(&self) -> Option<CredentialSource> {
        self.credential
    }

    /// A refusal that names no contract is handed on, since a proxy in front of the server answers without one.
    pub fn call(&self, request: &Request) -> Result<Reply, CliError> {
        if request.mints {
            self.hold_root()?;
        }
        self.send(request, true)
    }

    /// An answer on another contract is not read, so for a write whose answer is the only copy of what it mints the root is checked first.
    pub fn hold_root(&self) -> Result<(), CliError> {
        let instance = self.root()?;
        let served = instance.get("contract");
        if served.and_then(Value::as_u64) == Some(CONTRACT_VERSION) {
            return Ok(());
        }
        Err(CliError::ContractMismatch {
            origin: self.origin.clone(),
            served: served.map(|served| match served {
                Value::String(served) => served.clone(),
                other => other.to_string(),
            }),
            expected: CONTRACT_VERSION,
            write_sent: false,
            refusal: ContractRefusal::Unread,
            status: None,
        })
    }

    /// A file is opened afresh for each send, so one refused for an expired token is sent again once it has been renewed.
    fn send(&self, request: &Request, held: bool) -> Result<Reply, CliError> {
        let before = self.bearer();
        let reply = self.send_once(request, held)?;
        if matches!(request.body, Body::File { .. })
            && reply.status == 401
            && self.bearer() != before
        {
            return self.send_once(request, held);
        }
        Ok(reply)
    }

    fn send_once(&self, request: &Request, held: bool) -> Result<Reply, CliError> {
        let sends_key = request.credential && !self.local;
        let http = self.transport(sends_key)?;
        let http = match request.wait {
            Some(wait) => http.awaiting(wait),
            None => http,
        };
        let http = match &request.working {
            Some(check) => http.working(check),
            None => http,
        };
        let http = if request.proving {
            http.without_renewal()
        } else {
            http
        };
        if sends_key && self.bearer().is_none() {
            return Err(self.no_credential());
        }
        if request.writes {
            crate::writing::announce(&self.origin);
        }
        let segments: Vec<&str> = request.segments.iter().map(String::as_str).collect();
        let params: Vec<(&str, &str)> = request
            .query
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        let mut headers: Vec<(&str, &str)> = request
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        let json_text;
        let form_text;
        let body = match &request.body {
            Body::None => CallBody::None,
            Body::Json(value) => {
                json_text = serde_json::to_string(value)?;
                CallBody::Json(&json_text)
            }
            Body::JsonText(text) => CallBody::Json(text),
            Body::File { path, content_type } => {
                let file = File::open(path).map_err(|error| {
                    CliError::Invalid(format!("cannot read {}: {error}", path.display()))
                })?;
                headers.push(("Content-Type", content_type.as_str()));
                CallBody::Reader(Box::new(file))
            }
            Body::Form(pairs) => {
                form_text = url::form_urlencoded::Serializer::new(String::new())
                    .extend_pairs(
                        pairs
                            .iter()
                            .map(|(key, value)| (key.as_str(), value.as_str())),
                    )
                    .finish();
                headers.push(("Content-Type", "application/x-www-form-urlencoded"));
                CallBody::Text(&form_text)
            }
        };
        let reply = http
            .fetch(
                Call {
                    method: request.method,
                    segments: &segments,
                    params: &params,
                    headers: &headers,
                    body,
                    credential: request.credential && !self.local,
                    stream: request.stream,
                },
                held,
            )
            .map_err(CliError::direct)?;
        if !(200..300).contains(&reply.status) && reply.contract.is_none() {
            return Err(CliError::Core(CoreError::Unnamed {
                origin: self.origin.clone(),
                status: reply.status,
                retry_after_seconds: reply.retry_after_seconds,
            }));
        }
        Ok(reply)
    }

    pub fn json(&self, request: &Request) -> Result<Value, CliError> {
        self.read_json(self.call(request)?, request)
    }

    pub fn pages(&self, request: &Request, all: bool) -> Result<Value, CliError> {
        let first = self.json(request)?;
        if !all {
            return Ok(first);
        }
        join_pages(first, |cursor| {
            let mut following = request.clone();
            following.query.retain(|(name, _)| name != "cursor");
            self.json(&following.query("cursor", cursor.to_string()))
        })
    }

    /// `contract` is taken from the header, never the body: a body claiming
    /// the built-for contract must not let a command or a mint go on.
    pub fn root(&self) -> Result<Value, CliError> {
        let (mut instance, served) = self.describe(&crate::commands::status::root_request())?;
        if let Some(fields) = instance.as_object_mut() {
            match served {
                Some(served) => {
                    let value = match served.parse::<u64>() {
                        Ok(number) if number.to_string() == served => Value::from(number),
                        _ => Value::String(served),
                    };
                    fields.insert("contract".into(), value);
                }
                None => {
                    fields.remove("contract");
                }
            }
        }
        Ok(instance)
    }

    pub fn health(&self) -> Result<Value, CliError> {
        Ok(self.describe(&crate::commands::status::health_request())?.0)
    }

    /// The one read that skips the contract check, since the root and the
    /// health door are what say a server speaks another contract. Keep it
    /// private to them: any other door read this way would print an answer
    /// this binary cannot read.
    fn describe(&self, request: &Request) -> Result<(Value, Option<String>), CliError> {
        let reply = self.send(request, false)?;
        let served = reply.contract.clone();
        Ok((self.read_json(reply, request)?, served))
    }

    /// Direct local authority carries no key, so a `401` through the socket is not a spent or wrong key: the message says what is missing.
    fn refusal(
        &self,
        request: &Request,
        status: u16,
        text: &str,
        retry_after_seconds: Option<u64>,
        request_id: Option<String>,
    ) -> CliError {
        let mut error = refused(status, text, retry_after_seconds, request_id);
        if self.local
            && !request.proving
            && let CliError::Refused {
                status: 401,
                message,
                ..
            } = &mut error
        {
            *message = "this operation needs a key or a token, which --socket does not carry; run it without --socket. \
                        Item properties, edges, tags, search, counts, events and exports need a key. \
                        `items summaries`, `items bin`, `items trash`, `items restore` and `items purge` of one \
                        item, the `blobs` commands, and `items bulk-action job` \
                        and `items bulk-action cancel` work through --socket without one"
                .into();
        }
        if request.proving && status == 401 {
            return CliError::SecretRefused {
                error: Box::new(error),
            };
        }
        error
    }

    fn read_json(&self, reply: Reply, request: &Request) -> Result<Value, CliError> {
        let text = match reply.body {
            ReplyBody::Text(text) => text,
            ReplyBody::Stream(_) => {
                return Err(CliError::Invalid(format!(
                    "{} was sent as a stream and read as JSON",
                    request.path()
                )));
            }
        };
        if !(200..300).contains(&reply.status) {
            return Err(self.refusal(
                request,
                reply.status,
                &text,
                reply.retry_after_seconds,
                reply.request_id.clone(),
            ));
        }
        if text.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&text).map_err(|error| {
            CliError::Core(marfa_core::CoreError::Decoding(format!(
                "{}: {error}",
                request.path()
            )))
        })
    }

    pub fn stream(&self, request: &Request) -> Result<(String, Box<dyn Read + Send>), CliError> {
        let (content_type, reader) = self.stream_within(request, STREAM_IDLE)?;
        Ok((content_type, Box::new(reader)))
    }

    /// A stream whose reads can also end on a stop, for a command that must answer Ctrl-C while the server is silent.
    pub fn watched(&self, request: &Request) -> Result<(String, Watched), CliError> {
        self.stream_within(request, STREAM_IDLE)
    }

    fn stream_within(
        &self,
        request: &Request,
        idle: Duration,
    ) -> Result<(String, Watched), CliError> {
        let reply = self.call(request)?;
        match reply.body {
            ReplyBody::Stream(reader) => Ok((reply.content_type, Watched::new(reader, idle))),
            ReplyBody::Text(text) => Err(self.refusal(
                request,
                reply.status,
                &text,
                reply.retry_after_seconds,
                reply.request_id.clone(),
            )),
        }
    }
}

/// The HTTP client bounds a phase, not a silence, and a stream meant to outlast any phase has none. The source is read on a thread of its own, left behind when a read gives up on it.
pub struct Watched {
    chunks: mpsc::Receiver<std::io::Result<Vec<u8>>>,
    idle: Duration,
    held: Vec<u8>,
    at: usize,
    /// Set once the reading thread's end-of-stream marker arrived: a closed channel without it is a stream that was cut.
    ended: bool,
}

impl Watched {
    fn new(mut source: Box<dyn Read + Send>, idle: Duration) -> Watched {
        let (sender, chunks) = mpsc::sync_channel(4);
        // Apart from Ctrl-C, which a command that takes it itself installs
        // after this thread is made.
        crate::interrupt::spawn_apart("stream", move || {
            let mut buffer = vec![0u8; 64 * 1024];
            loop {
                let chunk = match source.read(&mut buffer) {
                    Ok(0) => Ok(Vec::new()),
                    Ok(n) => Ok(buffer[..n].to_vec()),
                    Err(error) => Err(error),
                };
                let last = !matches!(&chunk, Ok(bytes) if !bytes.is_empty());
                if sender.send(chunk).is_err() || last {
                    return;
                }
            }
        })
        .expect("the thread that reads the stream starts");
        Watched {
            chunks,
            idle,
            held: Vec::new(),
            at: 0,
            ended: false,
        }
    }
}

/// How often a read that watches a stop looks at it while the server is silent.
const STOP_LOOK: Duration = Duration::from_millis(100);

impl Watched {
    /// Reads as `read` does, or answers `None` once `stop` is raised, looking at it while the server is silent.
    pub fn read_watching(
        &mut self,
        into: &mut [u8],
        stop: &std::sync::atomic::AtomicBool,
    ) -> std::io::Result<Option<usize>> {
        let until = std::time::Instant::now() + self.idle;
        while self.at == self.held.len() {
            if stop.load(std::sync::atomic::Ordering::Acquire) {
                return Ok(None);
            }
            let left = until.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return Err(silent());
            }
            match self.chunks.recv_timeout(left.min(STOP_LOOK)) {
                Ok(chunk) => {
                    self.held = chunk?;
                    self.at = 0;
                    if self.held.is_empty() {
                        self.ended = true;
                        return Ok(Some(0));
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => return self.closed().map(Some),
            }
        }
        Ok(Some(self.take(into)))
    }

    fn closed(&self) -> std::io::Result<usize> {
        if self.ended {
            Ok(0)
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "the stream ended before its end",
            ))
        }
    }

    fn take(&mut self, into: &mut [u8]) -> usize {
        let n = into.len().min(self.held.len() - self.at);
        into[..n].copy_from_slice(&self.held[self.at..self.at + n]);
        self.at += n;
        n
    }
}

fn silent() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::TimedOut, "the server went silent")
}

impl Read for Watched {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.held.len() {
            match self.chunks.recv_timeout(self.idle) {
                Ok(chunk) => {
                    self.held = chunk?;
                    self.at = 0;
                    self.ended = self.held.is_empty();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(silent()),
                Err(mpsc::RecvTimeoutError::Disconnected) => return self.closed(),
            }
        }
        Ok(self.take(into))
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

#[derive(serde::Deserialize)]
struct Envelope {
    error: EnvelopeError,
}

#[derive(serde::Deserialize)]
struct EnvelopeError {
    code: String,
    message: Option<String>,
    details: Option<Value>,
}

pub fn refused(
    status: u16,
    text: &str,
    retry_after_seconds: Option<u64>,
    request_id: Option<String>,
) -> CliError {
    let (code, message, details) = match serde_json::from_str::<Envelope>(text) {
        Ok(envelope) => (
            envelope.error.code,
            envelope.error.message.unwrap_or_default(),
            envelope.error.details.map(Box::new),
        ),
        // The OAuth doors answer `{error, error_description}` rather than
        // the standard envelope.
        Err(_) => match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => (
                map.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_string(),
                map.get("error_description")
                    .or_else(|| map.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                None,
            ),
            _ => (
                "unknown".to_string(),
                text.chars().take(200).collect(),
                None,
            ),
        },
    };
    CliError::Refused {
        status,
        code,
        message,
        retry_after_seconds,
        details,
        request_id,
    }
}

pub fn join_pages(
    first: Value,
    mut read_after: impl FnMut(&str) -> Result<Value, CliError>,
) -> Result<Value, CliError> {
    let mut joined = first;
    let mut seen: Vec<String> = Vec::new();
    while let Some(next) = joined
        .get("next_cursor")
        .and_then(Value::as_str)
        .map(str::to_string)
    {
        if seen.contains(&next) {
            return Err(CliError::Invalid(
                "the listing named a cursor it had named before, so paging stopped rather than go round again".into(),
            ));
        }
        seen.push(next.clone());
        let page = read_after(&next)?;
        let (Some(Value::Array(rows)), Some(map)) =
            (joined.get_mut("data"), page.as_object().cloned())
        else {
            return Err(CliError::Invalid(
                "this listing has no `data` to join, so --all cannot page it".into(),
            ));
        };
        if let Some(Value::Array(more)) = map.get("data") {
            rows.extend(more.iter().cloned());
        }
        joined["next_cursor"] = map.get("next_cursor").cloned().unwrap_or(Value::Null);
    }
    Ok(joined)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::door::{Answer, Door, another_contract};

    struct Scripted(Vec<std::io::Result<Vec<u8>>>);

    impl Read for Scripted {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                panic!("the stream's reader died");
            }
            let bytes = self.0.remove(0)?;
            into[..bytes.len()].copy_from_slice(&bytes);
            Ok(bytes.len())
        }
    }

    fn drain(watched: &mut Watched) -> std::io::Result<Vec<u8>> {
        let stop = std::sync::atomic::AtomicBool::new(false);
        let mut got = Vec::new();
        let mut buffer = [0u8; 16];
        loop {
            match watched.read_watching(&mut buffer, &stop)? {
                Some(0) | None => return Ok(got),
                Some(n) => got.extend_from_slice(&buffer[..n]),
            }
        }
    }

    #[test]
    fn a_stream_whose_reader_ends_without_the_end_marker_is_an_error_not_a_whole_file() {
        let source = Scripted(vec![Ok(b"half".to_vec())]);
        let mut watched = Watched::new(Box::new(source), Duration::from_secs(5));
        assert!(drain(&mut watched).is_err());
        let source = Scripted(vec![Ok(b"all".to_vec()), Ok(Vec::new())]);
        let mut watched = Watched::new(Box::new(source), Duration::from_secs(5));
        assert_eq!(drain(&mut watched).unwrap(), b"all");
    }

    #[test]
    fn a_stream_that_failed_stays_failed_when_it_is_read_again() {
        let error = std::io::Error::from(std::io::ErrorKind::Interrupted);
        let source = Scripted(vec![Ok(b"half".to_vec()), Err(error)]);
        let mut watched = Watched::new(Box::new(source), Duration::from_secs(5));
        let first = drain(&mut watched).unwrap_err();
        assert_eq!(first.kind(), std::io::ErrorKind::Interrupted);
        assert!(drain(&mut watched).is_err());
    }

    fn remote_at(door: &Door, key: Option<&str>) -> Remote {
        match key {
            Some(key) => Remote::keyed(&door.url, key).unwrap(),
            None => Remote::public_at(&door.url).unwrap(),
        }
    }

    fn handed(
        named: &Named,
        key: Option<&str>,
        url: Option<&str>,
    ) -> Result<Option<(String, String)>, CliError> {
        Remote::handed_key_with(named, key.map(str::to_string), url.map(str::to_string))
    }

    #[test]
    fn an_environment_token_goes_only_to_the_server_the_environment_names() {
        let at = |url: &str| Named {
            url: Some(url.to_string()),
            ..Named::default()
        };
        // The witness: the pair the environment exports is handed on whole.
        let found = handed(
            &at("https://b.example"),
            Some("marfa_at_a"),
            Some("https://b.example"),
        );
        assert!(
            matches!(&found, Ok(Some((url, key))) if url == "https://b.example" && key == "marfa_at_a"),
            "{found:?}"
        );
        // --url B beside MARFA_API_URL A is the other server's token.
        let refused = handed(
            &at("https://b.example"),
            Some("marfa_at_a"),
            Some("https://a.example"),
        );
        assert!(
            matches!(&refused, Err(CliError::Usage(message)) if message.contains("not https://b.example")),
            "{refused:?}"
        );
        // A key passed with --key belongs to the server --url names, whatever the environment says.
        let flagged = Named {
            key: Some("marfa_at_flag".into()),
            ..at("https://b.example")
        };
        let found = handed(&flagged, Some("marfa_at_a"), Some("https://a.example"));
        assert!(
            matches!(&found, Ok(Some((url, key))) if url == "https://b.example" && key == "marfa_at_flag"),
            "{found:?}"
        );
        assert!(matches!(
            handed(&at("https://b.example"), None, None),
            Ok(None)
        ));
        // An empty --key is a key given, as it is to `resolve`: no token goes, and the
        // environment's does not stand in for it.
        let emptied = Named {
            key: Some(String::new()),
            ..at("https://b.example")
        };
        let found = handed(&emptied, Some("marfa_at_a"), Some("https://b.example"));
        assert!(matches!(found, Ok(None)), "{found:?}");
    }

    #[test]
    fn a_profile_is_handed_no_token_from_the_environment() {
        let profile = Named {
            profile: Some(Chosen::new("demo".into(), ChosenBy::Flag)),
            ..Named::default()
        };
        let found = handed(&profile, Some("marfa_at_a"), Some("https://a.example"));
        assert!(matches!(found, Ok(None)), "{found:?}");
        // The witness: the same environment without the profile is handed on.
        let bare = Named {
            url: Some("https://a.example".into()),
            ..Named::default()
        };
        let found = handed(&bare, Some("marfa_at_a"), Some("https://a.example"));
        assert!(matches!(found, Ok(Some(_))), "{found:?}");
    }

    #[test]
    fn a_refused_secret_is_not_a_sign_out() {
        let refusal =
            r#"{"error":{"code":"unauthorized","message":"Current password is incorrect"}}"#;
        let door = Door::open(vec![
            Answer::json("401 Unauthorized", refusal),
            Answer::json("401 Unauthorized", refusal),
        ]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        let proving = Request::put(&["owner", "password"])
            .proving()
            .json(serde_json::json!({"current_password":"a","new_password":"b"}));
        let error = remote.json(&proving).unwrap_err();
        assert_eq!(error.exit(), Exit::Refused);
        assert_eq!(error.code(), "unauthorized");
        assert_eq!(error.envelope()["error"]["server"]["status"], 401);
        assert_eq!(error.envelope()["error"]["server"]["code"], "unauthorized");
        // The witness: a request that proves nothing is a credential's refusal.
        let plain = Request::get(&["items"]);
        assert_eq!(remote.json(&plain).unwrap_err().exit(), Exit::Credential);
        door.received();
    }

    #[test]
    fn an_unnamed_gateway_refusal_is_environmental_for_json_and_streams() {
        for streamed in [false, true] {
            let answer = || {
                Answer::json(
                    "404 Not Found",
                    r#"{"error":{"code":"not_found","message":"gateway"}}"#,
                )
            };
            let door = Door::open(vec![answer(), answer().on_contract(None)]);
            let remote = remote_at(&door, Some("marfa_k1_x"));
            let request = Request::get(&["items"]);
            let refused = |request: &Request| {
                if streamed {
                    remote.stream(&request.clone().streamed()).err().unwrap()
                } else {
                    remote.json(request).unwrap_err()
                }
            };
            assert_eq!(refused(&request).code(), "not_found");
            let error = refused(&request);
            assert_eq!(error.code(), "unnamed_answer");
            assert_eq!(error.exit(), Exit::Environment);
            assert_eq!(error.envelope()["error"]["server"]["status"], 404);
            assert!(error.envelope()["error"]["server"]["code"].is_null());
            door.received();
        }
    }

    #[test]
    fn renewal_adapter_preserves_refusal_and_local_provenance() {
        for status in [None, Some(200)] {
            let error = CliError::ContractMismatch {
                origin: "https://marfa.example".into(),
                served: Some("other".into()),
                expected: 1,
                write_sent: false,
                refusal: ContractRefusal::Unread,
                status,
            };
            let expected = error.envelope();
            let crossed = CliError::from(CoreError::RenewalFailed(Box::new(renewal_error(error))));
            assert_eq!(crossed.envelope(), expected);
        }
        let errors = [
            CliError::Redirected {
                origin: "https://marfa.example".into(),
                status: 302,
                location: Some("/other".into()),
            },
            CliError::Invalid("unsafe credential lock".into()),
            CliError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied)),
            CliError::Core(CoreError::Decoding("malformed token".into())),
            CliError::Core(CoreError::RenewalUnsure {
                cause: Box::new(CoreError::Unnamed {
                    origin: "https://marfa.example".into(),
                    status: 502,
                    retry_after_seconds: None,
                }),
                message: "the sign-in may have ended".into(),
            }),
            CliError::Refused {
                status: 400,
                code: "invalid_scope".into(),
                message: "refused scope".into(),
                retry_after_seconds: None,
                request_id: None,
                details: None,
            },
            CliError::Refused {
                status: 400,
                code: "invalid_scope".into(),
                message: "refused scope".into(),
                retry_after_seconds: None,
                request_id: Some("req-renew-400".into()),
                details: Some(Box::new(
                    serde_json::json!({ "required_scope": "items.read" }),
                )),
            },
            CliError::Refused {
                status: 429,
                code: "rate_limited".into(),
                message: "slow down".into(),
                retry_after_seconds: Some(30),
                request_id: Some("req-renew-429".into()),
                details: None,
            },
        ];
        for error in errors {
            let expected = error.envelope();
            let crossed = CliError::from(CoreError::RenewalFailed(Box::new(renewal_error(error))));
            assert_eq!(crossed.envelope(), expected);
        }
        let ended = CliError::Refused {
            status: 401,
            code: "invalid_grant".into(),
            message: "the refresh token ended".into(),
            retry_after_seconds: None,
            request_id: Some("req-renew-401".into()),
            details: None,
        };
        let crossed = CliError::from(CoreError::RenewalFailed(Box::new(renewal_error(ended))));
        assert_eq!(crossed.request_id().as_deref(), Some("req-renew-401"));
    }

    #[test]
    fn renewal_adapter_preserves_local_credential_failures() {
        for (error, code, exit) in [
            (
                CliError::SignedOut {
                    origin: "https://marfa.example".into(),
                },
                "signed_out",
                Exit::Credential,
            ),
            (
                CliError::NoKeychain("locked".into()),
                "no_keychain",
                Exit::Local,
            ),
        ] {
            let crossed = CliError::from(renewal_error(error));
            assert_eq!(crossed.code(), code);
            assert_eq!(crossed.exit(), exit);
            assert!(crossed.envelope()["error"]["server"].is_null());
        }
    }

    #[test]
    fn a_refused_renewal_keeps_the_structured_details_of_the_server_refusal() {
        let present = serde_json::json!({ "required_scope": "items.read" });
        for expected in [Some(present), None] {
            let details = match &expected {
                Some(details) => format!(r#","details":{details}"#),
                None => String::new(),
            };
            let refusal = format!(
                r#"{{"error":{{"code":"invalid_scope","message":"scope refused"{details}}}}}"#
            );
            let door = Door::open(vec![
                Answer::json(
                    "401 Unauthorized",
                    r#"{"error":{"code":"unauthorized","message":"expired"}}"#,
                ),
                root(&marfa_core::contract::CONTRACT_VERSION.to_string()),
                Answer::json("400 Bad Request", &refusal),
            ]);
            let kept = Kept::Token {
                access_token: "marfa_at_old".into(),
                refresh_token: Some("marfa_rt_old".into()),
                expires_at: Some(crate::auth::now_seconds() + 3600),
                client_id: "client".into(),
                scope: None,
                token_endpoint: format!("{}/oauth/token", door.url),
                revocation_endpoint: None,
            };
            let origin = marfa_core::http::origin_of(&door.url).unwrap();
            let _keychain = credentials::hold(&origin);
            credentials::keep(&origin, &kept).unwrap();
            let remote = Remote::holding(&door.url, kept).unwrap();
            let error = remote.json(&Request::get(&["items"])).unwrap_err();
            match &error {
                CliError::Refused {
                    status,
                    code,
                    message,
                    retry_after_seconds,
                    details,
                    ..
                } => {
                    assert_eq!((*status, code.as_str()), (400, "invalid_scope"));
                    assert_eq!(message, "scope refused");
                    assert_eq!(*retry_after_seconds, None);
                    assert_eq!(details.as_deref(), expected.as_ref());
                }
                other => panic!("{other:?}"),
            }
            let server = &error.envelope()["error"]["server"];
            assert_eq!(server["status"], 400);
            assert_eq!(server["code"], "invalid_scope");
            assert_eq!(server["details"], expected.unwrap_or(Value::Null));
            door.received();
        }
    }

    #[test]
    fn a_refusal_keeps_the_envelope_and_reads_the_oauth_shape_too() {
        match refused(
            422,
            r#"{"error":{"code":"bulk_atomic_rollback","message":"entry 3","details":{"index":3}}}"#,
            None,
            None,
        ) {
            CliError::Refused {
                status,
                code,
                message,
                details,
                ..
            } => {
                assert_eq!(
                    (status, code.as_str(), message.as_str()),
                    (422, "bulk_atomic_rollback", "entry 3")
                );
                assert_eq!(details.unwrap()["index"], 3);
            }
            other => panic!("{other:?}"),
        }
        match refused(
            400,
            r#"{"error":"invalid_grant","error_description":"revoked"}"#,
            None,
            None,
        ) {
            CliError::Refused { code, message, .. } => {
                assert_eq!(
                    (code.as_str(), message.as_str()),
                    ("invalid_grant", "revoked")
                );
            }
            other => panic!("{other:?}"),
        }
        match refused(502, "<html>bad gateway</html>", Some(3), None) {
            CliError::Refused {
                code,
                message,
                retry_after_seconds,
                ..
            } => {
                assert_eq!(code, "unknown");
                assert_eq!(message, "<html>bad gateway</html>");
                assert_eq!(retry_after_seconds, Some(3));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_credential_rides_only_where_the_door_needs_it() {
        let door = Door::open(vec![
            Answer::json("200 OK", r#"{"name":"marfa"}"#),
            Answer::json("200 OK", r#"{"data":[]}"#),
        ]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        remote.json(&Request::get(&[]).public()).unwrap();
        remote.json(&Request::get(&["items"])).unwrap();
        let received = door.received();
        assert_eq!(received[0].path(), "/");
        assert_eq!(received[0].header("authorization"), None);
        assert_eq!(received[0].header("accept"), Some("application/json"));
        assert_eq!(received[1].path(), "/items");
        assert_eq!(
            received[1].header("authorization"),
            Some("Bearer marfa_k1_x")
        );
    }

    #[test]
    fn a_remote_guards_its_address_only_where_it_holds_a_credential() {
        let door = Door::open(vec![]);
        Remote::public_at(&door.url).unwrap();
        Remote::keeping(&door.url, "o".into(), None, Some(String::new()), None).unwrap();
        assert_eq!(cleartext::guarded(), Vec::<String>::new());
        Remote::keyed(&door.url, "marfa_k1_x").unwrap();
        assert_eq!(cleartext::guarded(), vec![door.url.clone()]);
    }

    fn with_key_command(door: &Door, script: &str) -> Remote {
        let profile =
            crate::profiles::for_test("example", &door.url, Some(&["sh", "-c", script][..]));
        let mut remote = Remote::keeping(
            &door.url,
            profile.origin.clone(),
            Some(CredentialSource::KeyCommand),
            None,
            None,
        )
        .unwrap();
        remote.profile = Some(profile);
        remote
    }

    #[test]
    fn a_key_command_runs_once_and_only_when_a_request_sends_the_key() {
        let scratch = tempfile::Builder::new()
            .prefix("marfa-remote-key-command-")
            .tempdir()
            .unwrap();
        let folder = scratch.path();
        let count = folder.join("count");
        let door = Door::open(vec![
            Answer::json("200 OK", r#"{"name":"marfa"}"#),
            Answer::json("200 OK", r#"{"data":[]}"#),
            Answer::json("200 OK", r#"{"data":[]}"#),
        ]);
        let remote = with_key_command(
            &door,
            &format!(
                "echo x >> '{}'; printf marfa_k1_from_command",
                count.display()
            ),
        );
        assert_eq!(remote.credential(), Some(CredentialSource::KeyCommand));
        remote.json(&Request::get(&[]).public()).unwrap();
        assert!(
            !count.exists(),
            "a request that sends no key ran the key command"
        );
        remote.json(&Request::get(&["items"])).unwrap();
        remote.json(&Request::get(&["items"])).unwrap();
        assert_eq!(std::fs::read_to_string(&count).unwrap(), "x\n");
        let received = door.received();
        assert_eq!(received[0].header("authorization"), None);
        for sent in &received[1..] {
            assert_eq!(
                sent.header("authorization"),
                Some("Bearer marfa_k1_from_command")
            );
        }
    }

    #[test]
    fn a_failing_key_command_sends_nothing_and_names_the_profile() {
        let door = Door::open(vec![]);
        let remote = with_key_command(&door, "printf marfa_k1_not_a_key; exit 1");
        match remote.json(&Request::get(&["items"])) {
            Err(CliError::KeyCommand(message)) => {
                assert!(message.contains("profile example (sh)"), "{message}");
                assert!(!message.contains("marfa_k1_not_a_key"), "{message}");
            }
            other => panic!("{other:?}"),
        }
        assert!(door.received().is_empty());
    }

    #[test]
    fn only_a_request_that_can_change_data_is_announced_with_a_key_or_without() {
        let door = Door::open(vec![
            Answer::json("200 OK", r#"{"data":[]}"#),
            Answer::json("200 OK", r#"{"data":[]}"#),
            Answer::json("200 OK", r#"{"access_token":"t"}"#),
            Answer::json("201 Created", r#"{"name":"marfa"}"#),
            Answer::json("201 Created", r#"{"id":"i"}"#),
        ]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        remote.json(&Request::get(&["items"])).unwrap();
        remote
            .json(&Request::post(&["items", "lookup"]).reading())
            .unwrap();
        remote
            .json(&Request::post(&["oauth", "token"]).public().reading())
            .unwrap();
        assert_eq!(crate::writing::announced(), Vec::<String>::new());
        remote
            .json(&Request::post(&["owner", "setup"]).public())
            .unwrap();
        assert_eq!(
            crate::writing::announced(),
            vec![remote.origin().to_string()]
        );
        remote.json(&Request::post(&["items"])).unwrap();
        assert_eq!(
            crate::writing::announced(),
            vec![remote.origin().to_string(); 2]
        );
    }

    #[test]
    fn a_call_with_no_credential_is_refused_before_it_is_sent() {
        let door = Door::open(vec![]);
        let remote = remote_at(&door, None);
        assert!(matches!(
            remote.json(&Request::get(&["items"])),
            Err(CliError::NoCredential { .. })
        ));
        assert!(door.received().is_empty());
    }

    #[test]
    fn a_refused_kept_token_is_refreshed_once_and_the_call_sent_again() {
        let door = Door::open(vec![
            Answer::json(
                "401 Unauthorized",
                r#"{"error":{"code":"unauthorized","message":"expired"}}"#,
            ),
            root(&marfa_core::contract::CONTRACT_VERSION.to_string()),
            Answer::json(
                "200 OK",
                r#"{"access_token":"marfa_at_new","refresh_token":"marfa_rt_new","expires_in":3600,"token_type":"Bearer"}"#,
            ),
            Answer::json("200 OK", r#"{"data":[]}"#),
            Answer::json(
                "401 Unauthorized",
                r#"{"error":{"code":"unauthorized","message":"still"}}"#,
            ),
            root(&marfa_core::contract::CONTRACT_VERSION.to_string()),
            Answer::json(
                "429 Too Many Requests",
                r#"{"error":{"code":"rate_limited","message":"slow down"}}"#,
            ),
        ]);
        let kept = Kept::Token {
            access_token: "marfa_at_old".into(),
            refresh_token: Some("marfa_rt_old".into()),
            expires_at: Some(crate::auth::now_seconds() + 3600),
            client_id: "client".into(),
            scope: None,
            token_endpoint: format!("{}/oauth/token", door.url),
            revocation_endpoint: None,
        };
        let origin = marfa_core::http::origin_of(&door.url).unwrap();
        let _keychain = credentials::hold(&origin);
        credentials::keep(&origin, &kept).unwrap();
        let remote = Remote::holding(&door.url, kept).unwrap();
        let listed = remote.json(&Request::get(&["items"])).unwrap();
        assert_eq!(listed["data"], serde_json::json!([]));
        match remote.json(&Request::get(&["items"])) {
            Err(CliError::Refused { status: 429, .. }) => {}
            other => panic!("{:?}", other.map(|_| ())),
        }
        assert!(
            matches!(credentials::read(&origin).unwrap(), Some(Kept::Token { access_token, .. }) if access_token == "marfa_at_new"),
            "the rotated set is the kept one, and the refused refresh left it"
        );
        let token = format!("{}/oauth/token", door.url);
        assert_eq!(
            cleartext::guarded()
                .iter()
                .filter(|guarded| **guarded == token)
                .count(),
            2,
            "each refresh token sent is guarded first"
        );
        let received = door.received();
        let paths: Vec<&str> = received.iter().map(|r| r.path()).collect();
        // The root is read before each refresh: the token answer is the only
        // copy of the rotated pair.
        assert_eq!(
            paths,
            vec![
                "/items",
                "/",
                "/oauth/token",
                "/items",
                "/items",
                "/",
                "/oauth/token"
            ]
        );
        assert_eq!(
            received[0].header("authorization"),
            Some("Bearer marfa_at_old")
        );
        assert!(
            received[2].body.contains("refresh_token=marfa_rt_old"),
            "{}",
            received[2].body
        );
        assert_eq!(
            received[3].header("authorization"),
            Some("Bearer marfa_at_new")
        );
        assert!(
            received[6].body.contains("refresh_token=marfa_rt_new"),
            "{}",
            received[6].body
        );
    }

    #[test]
    fn a_copy_opened_with_a_session_renews_its_refused_token_and_goes_on() {
        const HASH: &str =
            "sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let door = Door::open_at(|url| {
            vec![
                Answer::json(
                    "401 Unauthorized",
                    r#"{"error":{"code":"unauthorized","message":"expired"}}"#,
                ),
                root(&marfa_core::contract::CONTRACT_VERSION.to_string()),
                Answer::json(
                    "200 OK",
                    r#"{"access_token":"marfa_at_new","refresh_token":"marfa_rt_new","expires_in":3600,"token_type":"Bearer"}"#,
                ),
                Answer::json("200 OK", &format!(r#"{{"url":"{url}/bytes"}}"#)),
                Answer::json("200 OK", "hello"),
            ]
        });
        let kept = Kept::Token {
            access_token: "marfa_at_old".into(),
            refresh_token: Some("marfa_rt_old".into()),
            expires_at: Some(crate::auth::now_seconds() + 3600),
            client_id: "client".into(),
            scope: None,
            token_endpoint: format!("{}/oauth/token", door.url),
            revocation_endpoint: None,
        };
        let origin = marfa_core::http::origin_of(&door.url).unwrap();
        let _keychain = credentials::hold(&origin);
        credentials::keep(&origin, &kept).unwrap();
        let remote = Remote::holding(&door.url, kept).unwrap();
        let scratch = tempfile::Builder::new()
            .prefix("marfa-session-")
            .tempdir()
            .unwrap();
        let dir = scratch.path();
        let core = Core::open(
            dir.join("copy.sqlite"),
            Some(Server {
                url: door.url.clone(),
                key: "marfa_at_old".into(),
            }),
        )
        .unwrap();
        renewing(&core, renewal(&remote));
        assert!(renewal(&remote_at(&door, Some("marfa_k1_x"))).is_none());

        let held = core.blob(HASH).unwrap();

        assert_eq!(std::fs::read(held.path()).unwrap(), b"hello");
        let received = door.received();
        let paths: Vec<&str> = received.iter().map(|r| r.path()).collect();
        let link = format!("/blobs/{HASH}/url");
        assert_eq!(paths, vec![&link, "/", "/oauth/token", &link, "/bytes"]);
        assert_eq!(
            received[0].header("authorization"),
            Some("Bearer marfa_at_old")
        );
        assert!(
            received[2].body.contains("refresh_token=marfa_rt_old"),
            "{}",
            received[2].body
        );
        assert_eq!(
            received[3].header("authorization"),
            Some("Bearer marfa_at_new")
        );
    }

    #[test]
    fn the_call_sent_again_after_a_refresh_is_held_to_the_contract() {
        let door = Door::open(vec![
            Answer::json(
                "401 Unauthorized",
                r#"{"error":{"code":"unauthorized","message":"expired"}}"#,
            ),
            root(&marfa_core::contract::CONTRACT_VERSION.to_string()),
            Answer::json(
                "200 OK",
                r#"{"access_token":"marfa_at_new","refresh_token":"marfa_rt_new","expires_in":3600,"token_type":"Bearer"}"#,
            ),
            Answer::json("200 OK", PAGE).on_another_contract(),
        ]);
        let kept = Kept::Token {
            access_token: "marfa_at_old".into(),
            refresh_token: Some("marfa_rt_old".into()),
            expires_at: Some(crate::auth::now_seconds() + 3600),
            client_id: "client".into(),
            scope: None,
            token_endpoint: format!("{}/oauth/token", door.url),
            revocation_endpoint: None,
        };
        let origin = marfa_core::http::origin_of(&door.url).unwrap();
        let _keychain = credentials::hold(&origin);
        credentials::keep(&origin, &kept).unwrap();
        let remote = Remote::holding(&door.url, kept).unwrap();
        match remote.json(&Request::get(&["items"])) {
            Err(CliError::ContractMismatch { served, .. }) => {
                assert_eq!(served, Some(another_contract()));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(door.received().len(), 4);
    }

    #[test]
    fn a_refusal_and_an_empty_success_are_read_as_what_they_are() {
        let door = Door::open(vec![
            Answer::json(
                "409 Conflict",
                r#"{"error":{"code":"version_conflict","message":"moved","details":{"version":3}}}"#,
            ),
            Answer::json("204 No Content", ""),
        ]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        match remote.json(&Request::patch(&["items", "i"]).json(serde_json::json!({}))) {
            Err(CliError::Refused {
                status,
                code,
                details,
                ..
            }) => {
                assert_eq!((status, code.as_str()), (409, "version_conflict"));
                assert_eq!(details.unwrap()["version"], 3);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            remote.json(&Request::delete(&["items", "i"])).unwrap(),
            Value::Null
        );
        let received = door.received();
        assert_eq!(received[0].header("content-type"), Some("application/json"));
        assert_eq!(received[0].body, "{}");
    }

    #[test]
    fn a_stream_is_a_reader_on_success_and_a_refusal_otherwise() {
        let door = Door::open(vec![
            Answer {
                status: "200 OK",
                content_type: "text/plain",
                body: "hello".into(),
                headers: Vec::new(),
            }
            .on_contract(Some(&marfa_core::contract::CONTRACT_VERSION.to_string())),
            Answer::json(
                "404 Not Found",
                r#"{"error":{"code":"blob_not_found","message":"no such blob"}}"#,
            ),
        ]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        let (content_type, mut reader) = remote
            .stream(&Request::get(&["blobs", "sha256:a"]).streamed())
            .unwrap();
        let mut text = String::new();
        reader.read_to_string(&mut text).unwrap();
        assert_eq!(
            (content_type.as_str(), text.as_str()),
            ("text/plain", "hello")
        );
        match remote.stream(&Request::get(&["blobs", "sha256:b"]).streamed()) {
            Err(CliError::Refused { status, code, .. }) => {
                assert_eq!((status, code.as_str()), (404, "blob_not_found"));
            }
            other => panic!("{:?}", other.map(|_| ())),
        }
        let received = door.received();
        assert_eq!(received[0].header("accept"), Some("*/*"));
    }

    #[test]
    fn a_file_body_carries_its_type_once_and_its_bytes_whole() {
        let scratch = tempfile::Builder::new()
            .prefix("marfa-remote-")
            .tempdir()
            .unwrap();
        let dir = scratch.path();
        let path = dir.join("bytes.bin");
        std::fs::write(&path, b"PNG raw bytes").unwrap();
        let door = Door::open(vec![Answer::json("201 Created", r#"{"hash":"sha256:h"}"#)]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        remote
            .json(&Request::post(&["blobs"]).file(path, "image/png"))
            .unwrap();
        let received = door.received();
        let types: Vec<&str> = received[0]
            .headers
            .iter()
            .filter(|(name, _)| name == "content-type")
            .map(|(_, value)| value.as_str())
            .collect();
        assert_eq!(types, vec!["image/png"]);
        assert_eq!(received[0].body, "PNG raw bytes");
    }

    #[test]
    fn a_restore_refused_after_the_wait_for_100_has_ended_still_reports_the_refusal() {
        use std::io::{Read, Write};
        let scratch = tempfile::Builder::new()
            .prefix("marfa-slow-refusal-")
            .tempdir()
            .unwrap();
        let dir = scratch.path();
        let path = dir.join("archive.tar");
        std::fs::write(&path, vec![7u8; 16 * 1024 * 1024]).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let serving = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut chunk = [0u8; 4096];
            while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                let read = socket.read(&mut chunk).unwrap();
                head.extend_from_slice(&chunk[..read]);
            }
            // Longer than the wait for `100 Continue`, so the body is on its way when the refusal comes.
            std::thread::sleep(std::time::Duration::from_millis(4_000));
            let body = r#"{"error":{"code":"forbidden","message":"not the owner"}}"#;
            write!(
                socket,
                "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\n{}: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                marfa_core::http::CONTRACT_HEADER,
                marfa_core::contract::CONTRACT_VERSION,
                body.len()
            )
            .unwrap();
            socket.flush().unwrap();
            let mut sent = 0;
            socket
                .set_read_timeout(Some(std::time::Duration::from_millis(300)))
                .ok();
            while let Ok(read @ 1..) = socket.read(&mut chunk) {
                sent += read;
            }
            sent
        });
        let remote = Remote::keyed(&url, "marfa_k1_x").unwrap();
        let request = crate::commands::restore::request(&crate::commands::restore::RestoreArgs {
            file: path,
        });
        match remote.json(&request) {
            Err(CliError::Refused { status, code, .. }) => {
                assert_eq!((status, code.as_str()), (403, "forbidden"));
            }
            other => panic!("{other:?}"),
        }
        assert!(
            serving.join().unwrap() > 0,
            "the body goes after the wait, as RFC 9110 expects"
        );
    }

    #[test]
    fn a_file_refused_for_an_expired_token_is_sent_again_once_renewed() {
        let scratch = tempfile::Builder::new()
            .prefix("marfa-resend-")
            .tempdir()
            .unwrap();
        let dir = scratch.path();
        let path = dir.join("bytes.bin");
        std::fs::write(&path, b"PNG raw bytes").unwrap();
        let door = Door::open(vec![
            Answer::json(
                "401 Unauthorized",
                r#"{"error":{"code":"unauthorized","message":"expired"}}"#,
            ),
            Answer::json("201 Created", r#"{"hash":"sha256:h"}"#),
        ]);
        let remote = Remote::with_http(
            Http::new(&door.url, "marfa_at_old").unwrap(),
            Some("marfa_at_old"),
        );
        let held = Arc::clone(&remote.held);
        remote.http.renew_with(Box::new(move |_| {
            *lock(&held.bearer) = Some("marfa_at_new".into());
            Ok("marfa_at_new".into())
        }));
        remote
            .json(&Request::post(&["blobs"]).file(path, "image/png"))
            .unwrap();
        let received = door.received();
        let sent: Vec<(&str, &str)> = received
            .iter()
            .map(|request| {
                let bearer = request
                    .headers
                    .iter()
                    .find(|(name, _)| name == "authorization")
                    .map_or("", |(_, value)| value.as_str());
                (bearer, request.body.as_str())
            })
            .collect();
        assert_eq!(
            sent,
            vec![
                ("Bearer marfa_at_old", "PNG raw bytes"),
                ("Bearer marfa_at_new", "PNG raw bytes"),
            ]
        );
    }

    /// A server that sends one event-stream chunk, then stays silent with the connection open.
    fn silent_after_one_chunk() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((mut socket, _)) = listener.accept() {
                let mut chunk = [0u8; 4096];
                let _ = Read::read(&mut socket, &mut chunk);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n{}: {}\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n:\n\n\r\n",
                    marfa_core::http::CONTRACT_HEADER,
                    marfa_core::contract::CONTRACT_VERSION,
                );
                let _ = std::io::Write::write_all(&mut socket, head.as_bytes());
                std::thread::sleep(Duration::from_secs(10));
            }
        });
        url
    }

    #[test]
    fn a_read_that_watches_a_stop_ends_on_it_while_the_server_is_silent() {
        let mut reader = Remote::with_http(
            Http::new(&silent_after_one_chunk(), "marfa_k1_x").unwrap(),
            Some("marfa_k1_x"),
        )
        .watched(&Request::get(&["events"]).streamed())
        .unwrap()
        .1;
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut first = [0u8; 3];
        assert_eq!(reader.read_watching(&mut first, &stop).unwrap(), Some(3));
        let raised = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            raised.store(true, std::sync::atomic::Ordering::Release);
        });
        let began = std::time::Instant::now();
        assert_eq!(reader.read_watching(&mut first, &stop).unwrap(), None);
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "{:?}",
            began.elapsed()
        );
    }

    #[test]
    fn a_stream_gone_silent_fails_a_read_and_one_with_gaps_does_not() {
        let silent = silent_after_one_chunk();
        let (_, mut reader) = Remote::with_http(
            Http::new(&silent, "marfa_k1_x").unwrap(),
            Some("marfa_k1_x"),
        )
        .stream_within(
            &Request::get(&["events"]).streamed(),
            Duration::from_millis(400),
        )
        .unwrap();
        let mut first = [0u8; 3];
        reader.read_exact(&mut first).unwrap();
        assert_eq!(&first, b":\n\n");
        let error = reader.read(&mut first).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        // The witness: a source that pauses for less than the limit between
        // bytes is read to its end.
        let (_, mut reader) = Remote::with_http(
            Http::new(&trickling(true), "marfa_k1_x").unwrap(),
            Some("marfa_k1_x"),
        )
        .stream_within(
            &Request::get(&["export"]).streamed(),
            Duration::from_millis(700),
        )
        .unwrap();
        let mut text = String::new();
        reader.read_to_string(&mut text).unwrap();
        assert_eq!(text, "0123456789");
    }

    fn root(contract: &str) -> Answer {
        Answer::json(
            "200 OK",
            &format!(r#"{{"name":"marfa","version":"dev","contract":{contract},"features":[]}}"#),
        )
    }

    const PAGE: &str = r#"{"data":[],"next_cursor":null}"#;

    #[test]
    fn a_root_that_refuses_is_that_refusal() {
        let door = Door::open(vec![
            Answer::json(
                "404 Not Found",
                r#"{"error":{"code":"not_found","message":"no"}}"#,
            ),
            Answer::json(
                "401 Unauthorized",
                r#"{"error":{"code":"unauthorized","message":"sign in"}}"#,
            )
            .on_contract(None),
        ]);
        assert!(matches!(
            remote_at(&door, Some("marfa_k1_x")).root(),
            Err(CliError::Refused { status: 404, .. })
        ));
        assert!(matches!(
            remote_at(&door, Some("marfa_k1_x")).root(),
            Err(CliError::Core(CoreError::Unnamed { status: 401, .. }))
        ));
        door.received();
    }

    #[test]
    fn a_read_refused_on_another_contract_says_no_write_was_sent() {
        let door = Door::open(vec![Answer::json("200 OK", PAGE).on_another_contract()]);
        match remote_at(&door, Some("marfa_k1_x")).json(&Request::get(&["items"])) {
            Err(
                error @ CliError::ContractMismatch {
                    write_sent: false, ..
                },
            ) => {
                assert!(
                    !error.to_string().contains("may have taken effect"),
                    "{error}"
                );
                assert_eq!(error.envelope()["error"]["server"]["status"], 200);
                assert!(error.envelope()["error"]["server"]["code"].is_null());
            }
            other => panic!("{other:?}"),
        }
        door.received();
    }

    #[test]
    fn a_write_answered_on_another_contract_says_it_was_sent() {
        let door = Door::open(vec![
            Answer::json("201 Created", r#"{"item":{"id":"i"}}"#).on_another_contract(),
        ]);
        match remote_at(&door, Some("marfa_k1_x"))
            .json(&Request::post(&["items"]).json(serde_json::json!({})))
        {
            Err(
                error @ CliError::ContractMismatch {
                    write_sent: true, ..
                },
            ) => assert!(
                error.to_string().contains("may have taken effect"),
                "{error}"
            ),
            other => panic!("{other:?}"),
        }
        door.received();
    }

    #[test]
    fn the_body_of_an_answer_on_another_contract_is_not_read() {
        let door = Door::open(vec![
            Answer::json("200 OK", PAGE).on_another_contract(),
            Answer::json("200 OK", PAGE).on_another_contract(),
        ]);
        let http = Http::new(&door.url, "marfa_k1_x").unwrap();
        let call = || Call {
            method: request::Method::Get,
            segments: &["items"],
            params: &[],
            headers: &[],
            body: CallBody::None,
            credential: true,
            stream: false,
        };
        assert!(matches!(
            http.fetch(call(), true),
            Err(CoreError::ContractMismatch {
                write_sent: false,
                ..
            })
        ));
        // The witness: the same answer, not held, is read.
        match http.fetch(call(), false).unwrap().body {
            ReplyBody::Text(text) => assert_eq!(text, PAGE),
            ReplyBody::Stream(_) => panic!("a stream"),
        }
        door.received();
    }

    #[test]
    fn a_redirect_is_not_followed() {
        let door = Door::open(vec![
            Answer::json("302 Found", "").with_header("Location", "/elsewhere"),
        ]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        match remote.json(&Request::get(&["items"])) {
            Err(error @ CliError::Redirected { status: 302, .. }) => {
                assert_eq!(error.code(), "redirect");
                assert!(error.to_string().contains("/elsewhere"), "{error}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(door.received().len(), 1);
    }

    #[test]
    fn retry_after_is_read_in_both_forms() {
        let door = Door::open(vec![
            Answer::json(
                "429 Too Many Requests",
                r#"{"error":{"code":"rate_limited","message":"slow"}}"#,
            )
            .with_header("Retry-After", "7"),
            Answer::json(
                "503 Service Unavailable",
                r#"{"error":{"code":"write_contention","message":"busy"}}"#,
            )
            .with_header("Retry-After", "Sun, 06 Nov 1994 08:49:42 GMT")
            .with_header("Date", "Sun, 06 Nov 1994 08:49:37 GMT"),
        ]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        for expected in [7, 5] {
            match remote.json(&Request::get(&["items"])) {
                Err(CliError::Refused {
                    retry_after_seconds,
                    ..
                }) => assert_eq!(retry_after_seconds, Some(expected)),
                other => panic!("{other:?}"),
            }
        }
        door.received();
    }

    #[test]
    fn a_named_header_reaches_the_wire() {
        let door = Door::open(vec![Answer::json("200 OK", r#"{"data":[]}"#)]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        remote
            .json(&Request::get(&["items"]).header("Last-Event-ID", "42"))
            .unwrap();
        assert_eq!(door.received()[0].header("last-event-id"), Some("42"));
    }

    #[test]
    fn a_root_refusing_for_another_reason_is_that_refusal() {
        let door = Door::open(vec![
            Answer::json(
                "503 Service Unavailable",
                r#"{"error":{"code":"write_contention","message":"busy"}}"#,
            )
            .with_header("Retry-After", "7"),
        ]);
        match remote_at(&door, Some("marfa_k1_x")).root() {
            Err(CliError::Refused {
                status,
                code,
                retry_after_seconds,
                ..
            }) => {
                assert_eq!((status, code.as_str()), (503, "write_contention"));
                assert_eq!(retry_after_seconds, Some(7));
            }
            other => panic!("{other:?}"),
        }
        door.received();
    }

    #[test]
    fn a_refusal_carries_the_request_id_the_server_sent_and_none_without_one() {
        let body = r#"{"error":{"code":"forbidden","message":"no"}}"#;
        let door = Door::open(vec![
            Answer::json("403 Forbidden", body).with_header("X-Request-ID", "req-7"),
            Answer::json("403 Forbidden", body),
        ]);
        let remote = remote_at(&door, Some("marfa_k1_x"));
        let sent = remote.json(&Request::get(&["items"])).unwrap_err();
        assert_eq!(sent.request_id().as_deref(), Some("req-7"));
        let envelope = sent.envelope();
        assert_eq!(envelope["error"]["server"]["request_id"], "req-7");
        assert!(
            !envelope["error"]["message"]
                .as_str()
                .unwrap()
                .contains("req-7")
        );
        let unsent = remote.json(&Request::get(&["items"])).unwrap_err();
        assert_eq!(unsent.request_id(), None);
        assert!(unsent.envelope()["error"]["server"]["request_id"].is_null());
        door.received();
    }

    #[test]
    fn a_root_that_redirects_is_refused_as_one() {
        let door = Door::open(vec![
            Answer::json("301 Moved Permanently", "")
                .with_header("Location", "https://marfa.example/"),
        ]);
        match remote_at(&door, Some("marfa_k1_x")).root() {
            Err(CliError::Redirected {
                status, location, ..
            }) => {
                assert_eq!(status, 301);
                assert_eq!(location.as_deref(), Some("https://marfa.example/"));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(door.received().len(), 1);
    }

    /// Sends its answer a byte at a time: each inside the read budget, the
    /// whole outside the whole-answer budget.
    fn trickling(stream: bool) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((mut stream_to, _)) = listener.accept() {
                let mut chunk = [0u8; 4096];
                let _ = std::io::Read::read(&mut stream_to, &mut chunk);
                let body = "0123456789";
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {}\r\n{}: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    if stream {
                        "text/plain"
                    } else {
                        "application/json"
                    },
                    marfa_core::http::CONTRACT_HEADER,
                    marfa_core::contract::CONTRACT_VERSION,
                    body.len()
                );
                let _ = std::io::Write::write_all(&mut stream_to, head.as_bytes());
                for byte in body.bytes() {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                    let _ = std::io::Write::write_all(&mut stream_to, &[byte]);
                }
            }
        });
        url
    }

    fn budgeted(url: &str, read_ms: u64, whole_ms: u64) -> Remote {
        Remote::with_http(
            Http::with_timeouts(
                url,
                "marfa_k1_x",
                std::time::Duration::from_millis(read_ms),
                std::time::Duration::from_millis(whole_ms),
            )
            .unwrap(),
            Some("marfa_k1_x"),
        )
    }

    #[test]
    fn a_json_answer_is_bounded_as_a_whole() {
        match budgeted(&trickling(false), 2_000, 600).json(&Request::get(&["items"])) {
            Err(CliError::Core(marfa_core::CoreError::Network(_))) => {}
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_stream_outlasts_the_whole_answer_budget() {
        let (_, mut reader) = budgeted(&trickling(true), 2_000, 600)
            .stream(&Request::get(&["export"]).streamed())
            .unwrap();
        let mut text = String::new();
        reader.read_to_string(&mut text).unwrap();
        assert_eq!(text, "0123456789");
    }

    #[test]
    fn a_server_that_never_answers_is_given_up_on() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut held = Vec::new();
            for _ in 0..2 {
                held.push(listener.accept());
            }
            std::thread::sleep(std::time::Duration::from_secs(10));
            drop(held);
        });
        let started = std::time::Instant::now();
        match budgeted(&url, 500, 60_000).stream(&Request::get(&["export"]).streamed()) {
            Err(CliError::Core(marfa_core::CoreError::Network(_))) => {}
            other => panic!("{:?}", other.map(|_| ())),
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn a_transport_failure_carries_its_cause() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let remote = Remote::keyed(&format!("http://127.0.0.1:{port}"), "marfa_k1_x").unwrap();
        match remote.json(&Request::get(&["items"])) {
            Err(CliError::Core(error @ marfa_core::CoreError::ConnectionRefused { .. })) => {
                assert!(error.to_string().contains("refused"), "{error}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_unreachable_server_is_named_by_its_origin_alone_and_the_code_is_not_repeated() {
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let remote = Remote::keyed(
            &format!("http://127.0.0.1:{port}/tenant/gateway?token=marfa_t_secret"),
            "marfa_k1_secret",
        )
        .unwrap();
        let error = remote
            .json(&Request::get(&["items"]))
            .expect_err("nothing listens on the port");
        let message = error.to_string();
        assert!(
            message.contains(&format!("http://127.0.0.1:{port}")),
            "{message}"
        );
        for kept_out in ["tenant", "gateway", "items", "token", "secret"] {
            assert!(!message.contains(kept_out), "{kept_out} is in: {message}");
        }
        assert!(!message.starts_with("network"), "{message}");
        let envelope = error.envelope();
        assert_eq!(envelope["error"]["code"], "network");
        assert_eq!(envelope["error"]["message"], message.as_str());
    }

    // The witness, on the server's own contract, is `cli/login.test.ts`.
    #[test]
    fn whoami_on_another_contract_names_no_person() {
        let door = Door::open(vec![root(&another_contract()).on_another_contract()]);
        let kept = Kept::Token {
            access_token: "marfa_at_x".into(),
            refresh_token: None,
            expires_at: None,
            client_id: "c".into(),
            scope: Some("core.note:read".into()),
            token_endpoint: format!("{}/oauth/token", door.url),
            revocation_endpoint: None,
        };
        let remote = Remote::holding(&door.url, kept).unwrap();
        crate::commands::whoami::run(&remote, &crate::output::Printer { json: true }).unwrap();
        let received = door.received();
        assert_eq!(received.len(), 1);
        assert_eq!(received[0].path(), "/");
        assert_eq!(received[0].header("authorization"), None);
    }

    #[test]
    fn the_server_comes_from_the_command_line_the_environment_or_the_keychain_in_that_order() {
        let origin = format!("https://current.invalid:{}", std::process::id());
        let _keychain = credentials::hold(&origin);
        credentials::keep(
            &origin,
            &Kept::Key {
                key: "marfa_k1_kept".into(),
            },
        )
        .unwrap();
        credentials::make_current(&origin).unwrap();
        let named = |url: Option<&str>, key: Option<&str>| Named {
            url: url.map(str::to_string),
            key: key.map(str::to_string),
            profile: None,
        };
        let from = |named: &Named, environment: Option<&str>, key: bool| {
            Remote::url_named_with(named, environment.map(str::to_string), key)
        };

        assert_eq!(
            from(
                &named(Some("https://flag.invalid"), None),
                Some("https://environment.invalid"),
                false
            )
            .unwrap(),
            "https://flag.invalid"
        );
        assert_eq!(
            from(
                &named(None, None),
                Some("https://environment.invalid"),
                true
            )
            .unwrap(),
            "https://environment.invalid"
        );
        // The witness: with nothing named and no key in hand, the keychain's
        // current server is the one.
        assert_eq!(from(&named(None, None), None, false).unwrap(), origin);

        // A key in hand is not sent to a server the keychain found.
        for (named, key) in [
            (named(None, Some("marfa_k1_flag")), false),
            (named(None, None), true),
        ] {
            assert!(
                matches!(from(&named, None, key), Err(CliError::NoServerForKey)),
                "{named:?}"
            );
        }

        // The refusal says what to do about the key, and keeps the code a
        // missing server has.
        let refusal = CliError::NoServerForKey;
        assert!(refusal.to_string().contains("--key or MARFA_API_KEY"));
        assert!(refusal.to_string().contains("--url"));

        // A keychain that is off has no server to find, and is not asked.
        credentials::turn_off();
        assert!(matches!(
            from(&named(None, None), None, false),
            Err(CliError::NoServerNamed)
        ));
        assert!(matches!(
            Remote::resolve(&named(None, None)),
            Err(CliError::NoServerNamed)
        ));
    }

    #[test]
    fn a_key_in_hand_is_refused_where_a_command_would_run_without_a_server() {
        let origin = "https://sessions.invalid:8443".to_string();
        let _keychain = credentials::hold(&origin);
        credentials::keep(
            &origin,
            &Kept::Key {
                key: "marfa_k1_kept".into(),
            },
        )
        .unwrap();
        credentials::make_current(&origin).unwrap();
        let named = |key: Option<&str>| Named {
            url: None,
            key: key.map(str::to_string),
            profile: None,
        };

        // The witnesses: with no key in hand, the same calls find the kept
        // server and its key, and a keychain that is off leaves the command
        // to run on what it holds.
        assert!(named(None).session().is_ok());
        assert!(named(None).session_for(Some(&origin)).is_ok());
        assert!(named(None).session_if_named().unwrap().is_some());

        let keyed = named(Some("marfa_k1_flag"));
        assert!(matches!(
            keyed.session_if_named(),
            Err(CliError::NoServerForKey)
        ));
        assert!(matches!(
            keyed.session_for(Some(&origin)),
            Err(CliError::NoServerForKey)
        ));

        credentials::turn_off();
        assert!(named(None).session_if_named().unwrap().is_none());
        assert!(matches!(
            keyed.session_if_named(),
            Err(CliError::NoServerForKey)
        ));
    }
}
