use std::fs::File;
#[cfg(unix)]
use std::fs::OpenOptions;
#[cfg(unix)]
use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::Value;
#[cfg(unix)]
use sha2::{Digest, Sha256};
use url::Url;

use marfa_core::{CoreError, UNREAD_CODE};
use marfa_rules::sign_in::OWNER_SCOPES;

use crate::cleartext;
use crate::credentials::{self, Kept};
use crate::error::CliError;
use crate::held_signals::HeldSignals;
use crate::remote::request::Request;
use crate::remote::{Remote, renewal, renewal_error};

pub const DEVICE_CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// The `software_id` (RFC 7591 section 2) that tells the server the command line from another device-grant program; `keys-and-oauth/grants-kind` names the same value.
const SOFTWARE_ID: &str = "so.marfa.cli";

const REFRESH_AHEAD_SECONDS: u64 = 60;

#[derive(Debug, Clone, Deserialize)]
pub struct Discovery {
    pub issuer: String,
    pub token_endpoint: String,
    pub device_authorization_endpoint: String,
    pub registration_endpoint: String,
    pub revocation_endpoint: Option<String>,
    #[serde(default)]
    pub scopes_supported: Vec<String>,
}

#[derive(Clone, Deserialize)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    #[serde(default = "default_interval")]
    pub interval: u64,
}

fn default_interval() -> u64 {
    5
}

impl std::fmt::Debug for DeviceCode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DeviceCode")
            .field("user_code", &self.user_code)
            .field("verification_uri", &self.verification_uri)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_in: Option<u64>,
    pub scope: Option<String>,
}

impl std::fmt::Debug for TokenSet {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TokenSet")
            .field("expires_in", &self.expires_in)
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// Holds the document to the origin it was read from (RFC 8414 section 3.3), since a credential is posted to what it names.
pub fn discover(remote: &Remote) -> Result<Discovery, CliError> {
    let value =
        remote.json(&Request::get(&[".well-known", "oauth-authorization-server"]).public())?;
    let discovery: Discovery = serde_json::from_value(value).map_err(|error| {
        CliError::Invalid(format!(
            "the discovery document at {} is not one this build reads: {error}",
            remote.origin()
        ))
    })?;
    let read_from = Url::parse(remote.url())
        .map_err(|error| CliError::Invalid(format!("the server url is not a URL: {error}")))?;
    if discovery.issuer != read_from.origin().ascii_serialization() {
        return Err(CliError::Invalid(format!(
            "the discovery document at {} names {} as its issuer; refusing to sign in through a server that speaks for another",
            remote.origin(),
            discovery.issuer
        )));
    }
    let doors = [
        Some(&discovery.token_endpoint),
        Some(&discovery.device_authorization_endpoint),
        Some(&discovery.registration_endpoint),
        discovery.revocation_endpoint.as_ref(),
    ];
    for door in doors.into_iter().flatten() {
        on_issuer(&discovery, door)?;
    }
    Ok(discovery)
}

pub fn on_issuer(discovery: &Discovery, named: &str) -> Result<(), CliError> {
    let issuer = Url::parse(&discovery.issuer)
        .map_err(|error| CliError::Invalid(format!("the issuer is not a URL: {error}")))?;
    let parsed = Url::parse(named)
        .map_err(|error| CliError::Invalid(format!("{named} is not a URL: {error}")))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.origin() != issuer.origin() {
        return Err(CliError::Invalid(format!(
            "the server sends {named} off the issuer {}; refusing to sign in",
            discovery.issuer
        )));
    }
    Ok(())
}

pub fn pages_on_issuer(discovery: &Discovery, code: &DeviceCode) -> Result<(), CliError> {
    on_issuer(discovery, &code.verification_uri)?;
    if let Some(complete) = &code.verification_uri_complete {
        on_issuer(discovery, complete)?;
    }
    Ok(())
}

/// Asks for every owner scope: the consent screen narrows it, and asking for less would hide a toggle.
pub fn default_scope(discovery: &Discovery) -> Result<String, CliError> {
    let scopes: Vec<&str> = OWNER_SCOPES
        .iter()
        .copied()
        .filter(|scope| {
            discovery.scopes_supported.is_empty()
                || discovery
                    .scopes_supported
                    .iter()
                    .any(|supported| supported == scope)
        })
        .collect();
    if scopes.is_empty() {
        return Err(CliError::Invalid(format!(
            "the server at {} supports none of the scopes an owner signs in with; pass --scope",
            discovery.issuer
        )));
    }
    Ok(scopes.join(" "))
}

pub fn client_name(machine: Option<&str>) -> String {
    match machine {
        // A server holds a registered name to 100 characters.
        Some(machine) => format!("marfa on {}", machine.chars().take(91).collect::<String>()),
        None => "marfa".to_string(),
    }
}

pub fn machine_name() -> Option<String> {
    let mut buffer = [0u8; 256];
    // SAFETY: the buffer is writable for the length passed.
    if unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } != 0 {
        return None;
    }
    let end = buffer.iter().position(|byte| *byte == 0)?;
    let name = std::str::from_utf8(&buffer[..end]).ok()?.trim();
    let name = name.split('.').next().unwrap_or(name);
    (!name.is_empty() && !name.chars().any(char::is_control)).then(|| name.to_string())
}

pub fn register(discovery: &Discovery, name: Option<&str>) -> Result<String, CliError> {
    let name = match name {
        Some(name) => name.to_string(),
        None => client_name(machine_name().as_deref()),
    };
    let door = Remote::public_at(&discovery.registration_endpoint)?;
    let answer = door.json(
        &Request::post(&[])
            .public()
            .reading()
            .json(serde_json::json!({
                "client_name": name,
                "software_id": SOFTWARE_ID,
                "application_type": "native",
                "grant_types": [DEVICE_CODE_GRANT, "refresh_token"],
                "response_types": [],
                "token_endpoint_auth_method": "none",
            })),
    )?;
    answer
        .get("client_id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| CliError::Invalid("the registration answered no client_id".to_string()))
}

pub fn device_code(
    discovery: &Discovery,
    client_id: &str,
    scope: &str,
    fresh_sign_in: bool,
) -> Result<DeviceCode, CliError> {
    let door = Remote::public_at(&discovery.device_authorization_endpoint)?;
    let mut form = vec![("client_id", client_id), ("scope", scope)];
    if fresh_sign_in {
        form.push(("max_age", "0"));
    }
    let answer = door.json(&Request::post(&[]).public().reading().form(&form))?;
    serde_json::from_value(answer).map_err(|error| {
        CliError::Invalid(format!(
            "the device code answer is not one this build reads: {error}"
        ))
    })
}

#[derive(Debug)]
pub enum Poll {
    Pending,
    SlowDown,
    RateLimited(Option<u64>),
    /// Unreachable or 5xx: RFC 8628 section 3.5 asks the client to poll on, more slowly, until the code expires.
    Unavailable(CliError),
    Token(TokenSet),
}

fn is_blip(error: &CliError) -> bool {
    match error {
        CliError::Core(CoreError::Network(_) | CoreError::ConnectionRefused { .. }) => true,
        CliError::Refused { status, .. } | CliError::Core(CoreError::Unnamed { status, .. }) => {
            *status >= 500
        }
        _ => false,
    }
}

pub fn poll(discovery: &Discovery, client_id: &str, device_code: &str) -> Result<Poll, CliError> {
    cleartext::guard(&discovery.token_endpoint);
    let door = Remote::public_at(&discovery.token_endpoint)?;
    let answer = door.json(&Request::post(&[]).public().reading().form(&[
        ("grant_type", DEVICE_CODE_GRANT),
        ("device_code", device_code),
        ("client_id", client_id),
    ]));
    match answer {
        Ok(value) => Ok(Poll::Token(token_set(value)?)),
        Err(CliError::Refused { code, .. }) if code == "authorization_pending" => Ok(Poll::Pending),
        Err(CliError::Refused { code, .. }) if code == "slow_down" => Ok(Poll::SlowDown),
        Err(CliError::Refused {
            status: 429,
            retry_after_seconds,
            ..
        }) => Ok(Poll::RateLimited(retry_after_seconds)),
        Err(CliError::Refused { code, .. })
            if code == "invalid_grant" || code == "expired_token" =>
        {
            Err(CliError::DeviceCodeEnded)
        }
        Err(error) if is_blip(&error) => Ok(Poll::Unavailable(error)),
        Err(error) => Err(error),
    }
}

pub fn wait_for_decision(
    discovery: &Discovery,
    client_id: &str,
    code: &DeviceCode,
) -> Result<TokenSet, CliError> {
    wait_with(discovery, client_id, code, sleep)
}

/// Reports the last poll's failure where there was one, since the code may have been approved unseen.
fn code_ended(last_blip: Option<CliError>) -> CliError {
    last_blip.unwrap_or(CliError::DeviceCodeEnded)
}

fn wait_with(
    discovery: &Discovery,
    client_id: &str,
    code: &DeviceCode,
    mut pause_for: impl FnMut(Duration),
) -> Result<TokenSet, CliError> {
    let deadline = now_seconds().saturating_add(code.expires_in);
    let mut interval = code.interval.max(1);
    let mut pause = interval;
    let mut last_blip = None;
    loop {
        let remaining = deadline.saturating_sub(now_seconds());
        if remaining == 0 {
            return Err(code_ended(last_blip));
        }
        pause_for(Duration::from_secs(pause.min(remaining)));
        pause = interval;
        last_blip = None;
        match poll(discovery, client_id, &code.device_code)? {
            Poll::Token(token) => return Ok(token),
            Poll::Pending => {}
            Poll::SlowDown => {
                interval = interval.saturating_add(5);
                pause = interval;
            }
            Poll::RateLimited(wait) => pause = interval.max(wait.unwrap_or(0)),
            Poll::Unavailable(error) => {
                interval = interval.saturating_add(5);
                pause = interval;
                last_blip = Some(error);
            }
        }
    }
}

fn token_set(value: Value) -> Result<TokenSet, CliError> {
    serde_json::from_value(value).map_err(|error| {
        CliError::Invalid(format!(
            "the token answer is not one this build reads: {error}"
        ))
    })
}

pub fn kept(token: &TokenSet, client_id: &str, discovery: &Discovery) -> Kept {
    Kept::Token {
        access_token: token.access_token.clone(),
        refresh_token: token.refresh_token.clone(),
        expires_at: token
            .expires_in
            .map(|seconds| now_seconds().saturating_add(seconds)),
        client_id: client_id.to_string(),
        scope: token.scope.clone(),
        token_endpoint: discovery.token_endpoint.clone(),
        revocation_endpoint: discovery.revocation_endpoint.clone(),
    }
}

pub fn is_stale(kept: &Kept) -> bool {
    match kept {
        Kept::Token {
            expires_at: Some(expires_at),
            refresh_token: Some(_),
            ..
        } => now_seconds().saturating_add(REFRESH_AHEAD_SECONDS) >= *expires_at,
        _ => false,
    }
}

/// The server revokes a chain whose rotated refresh token is replayed, so a refresh is taken under a lock and the keychain re-read inside it: another process may already have rotated the set.
/// `refused` is the bearer a call was just answered `401` with; the refresh happens only while it is still the kept one.
pub fn refresh(origin: &str, refused: Option<&str>) -> Result<Kept, CliError> {
    with_credential_lock(origin, || refresh_locked(origin, refused))
}

pub fn resolve_credential(origin: &str, renew_stale: bool) -> Result<Option<Kept>, CliError> {
    with_credential_lock(origin, || {
        let found = match credentials::read(origin) {
            Ok(found) => found,
            Err(CliError::NoKeychain(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        match found {
            Some(kept) if renew_stale && is_stale(&kept) => refresh_locked(origin, None).map(Some),
            found => Ok(found),
        }
    })
}

fn refresh_locked(origin: &str, refused: Option<&str>) -> Result<Kept, CliError> {
    let current = credentials::read(origin)?.ok_or_else(|| signed_out(origin))?;
    let (refresh_token, client_id, token_endpoint) = match &current {
        Kept::Token {
            refresh_token: Some(refresh_token),
            client_id,
            token_endpoint,
            ..
        } => (
            refresh_token.clone(),
            client_id.clone(),
            token_endpoint.clone(),
        ),
        Kept::Token { .. } => return Err(signed_out(origin)),
        Kept::Key { .. } => return Ok(current),
    };
    let due = match refused {
        Some(bearer) => current.bearer() == bearer,
        None => is_stale(&current),
    };
    if !due {
        return Ok(current);
    }
    // An answer on another contract is not read, which would leave the kept
    // refresh token spent with no new pair, so the root is checked first.
    Remote::public_at(origin)?.hold_root()?;
    cleartext::guard(&token_endpoint);
    let (door, sent) = renewal::door(&token_endpoint)?;
    // The server spends the kept refresh token when it answers, so a signal
    // waits until what it answered is kept.
    let _signals = HeldSignals::hold_for_renewal();
    let answer = door.json(&Request::post(&[]).public().reading().form(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &refresh_token),
        ("client_id", &client_id),
    ]));
    let token = match answer.and_then(token_set) {
        Ok(token) => token,
        // Only a dead grant, or a token endpoint that is no longer served,
        // drops the token; a 429 or any other refusal leaves it. The current
        // server is not touched, so a bare command still names this one and
        // `marfa login` where it was current.
        Err(CliError::Refused { code, status, .. })
            if code == "invalid_grant" || code == "invalid_client" || status == 404 =>
        {
            credentials::drop(origin)?;
            return Err(signed_out(origin));
        }
        Err(error) if sent.get() && is_unread(&error) => {
            return Err(CliError::Core(CoreError::RenewalUnsure {
                message: format!(
                    "{error}. The server may already have renewed the sign-in, so your sign-in may have ended: if the next command says you are signed out, run marfa login"
                ),
                cause: Box::new(renewal_error(error)),
            }));
        }
        Err(error) => return Err(error),
    };
    let next = match &current {
        Kept::Token {
            scope,
            revocation_endpoint,
            ..
        } => Kept::Token {
            access_token: token.access_token,
            // A server that does not rotate sends no refresh token.
            refresh_token: token.refresh_token.or(Some(refresh_token)),
            expires_at: token
                .expires_in
                .map(|seconds| now_seconds().saturating_add(seconds)),
            client_id,
            scope: token.scope.or_else(|| scope.clone()),
            token_endpoint,
            revocation_endpoint: revocation_endpoint.clone(),
        },
        Kept::Key { .. } => unreachable!("a key was answered above"),
    };
    if let Err(error) = credentials::keep(origin, &next) {
        // The kept refresh token is spent and replaying it would revoke the
        // chain, so the entry goes.
        let _ = credentials::drop(origin);
        return Err(match error {
            CliError::NoKeychain(reason) => CliError::NoKeychain(format!(
                "{reason}; the refreshed token could not be kept, so the sign-in ended: run marfa login"
            )),
            other => other,
        });
    }
    Ok(next)
}

fn is_unread(error: &CliError) -> bool {
    match error {
        CliError::Core(CoreError::Network(_) | CoreError::Decoding(_)) | CliError::Invalid(_) => {
            true
        }
        CliError::Core(CoreError::Unnamed { status, .. })
        | CliError::ContractMismatch {
            status: Some(status),
            ..
        } => matches!(status, 200..=299 | 500..=599),
        CliError::Refused { status, code, .. } => *status >= 500 && code == UNREAD_CODE,
        _ => false,
    }
}

/// The operation must not acquire this lock again, including by resolving a credential that might need a refresh.
pub fn with_credential_lock<T>(
    origin: &str,
    operation: impl FnOnce() -> Result<T, CliError>,
) -> Result<T, CliError> {
    if credentials::is_off() {
        return operation();
    }
    let mut lock = fd_lock::RwLock::new(credential_lock_file(origin)?);
    let _held = lock.write()?;
    operation()
}

#[cfg(unix)]
fn credential_lock_file(origin: &str) -> Result<File, CliError> {
    lock_file_in(&credential_lock_directory()?, origin)
}

/// A lock lives with the store it guards: every process that uses a store finds the same lock, whatever its `HOME`.
#[cfg(unix)]
fn credential_lock_directory() -> Result<PathBuf, CliError> {
    let home = user_home()?;
    Ok(match credentials::location() {
        Some(store) => lock_directory_for(&resolved(store)?, &home),
        None => home.join(".marfa-credential-locks"),
    })
}

#[cfg(unix)]
fn lock_directory_for(store: &std::path::Path, home: &std::path::Path) -> PathBuf {
    // The person's own keychain can also be named by its file, and both
    // names must find one lock.
    if let Ok(keychains) = std::fs::canonicalize(home.join("Library/Keychains"))
        && store.parent() == Some(keychains.as_path())
    {
        return home.join(".marfa-credential-locks");
    }
    let mut beside = store.as_os_str().to_owned();
    beside.push(".locks");
    PathBuf::from(beside)
}

#[cfg(unix)]
fn resolved(store: &std::path::Path) -> Result<PathBuf, CliError> {
    let store = std::path::absolute(store)?;
    if let Ok(found) = std::fs::canonicalize(&store) {
        return Ok(found);
    }
    // A keychain file that is not there yet resolves through its folder, so
    // it finds this lock once something makes it.
    let folder = store
        .parent()
        .and_then(|folder| std::fs::canonicalize(folder).ok());
    match (folder, store.file_name()) {
        (Some(folder), Some(name)) => Ok(folder.join(name)),
        _ => Err(CliError::NoKeychain(format!(
            "{}: no folder is there for its credential locks",
            store.display()
        ))),
    }
}

#[cfg(unix)]
fn user_home() -> Result<PathBuf, CliError> {
    marfa_core::folder::user_home().map_err(|error| match error.raw_os_error() {
        Some(_) => error.into(),
        None => CliError::Invalid(error.to_string()),
    })
}

#[cfg(unix)]
fn lock_file_in(dir: &std::path::Path, origin: &str) -> Result<File, CliError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    // Keep the checked directory open so a pathname replacement cannot
    // redirect the subsequent lock-file open.
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir)?;
    let metadata = directory.metadata()?;
    // SAFETY: geteuid takes no arguments and cannot fail.
    let uid = unsafe { libc::geteuid() };
    if metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(CliError::Invalid(
            "the credential lock directory is not private to this user".into(),
        ));
    }
    let name = CString::new(format!("{}.lock", fingerprint(origin))).expect("hex name has no NUL");
    // SAFETY: `directory` is open for the call and `name` is a NUL-terminated string that openat does not keep.
    // openat pins the parent to the checked descriptor. NONBLOCK lets us
    // reject a planted FIFO instead of waiting on it before validation.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            0o600 as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: The successful openat returned a new, owned descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != uid
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(CliError::Invalid(
            "the credential lock is not a private regular file of this user".into(),
        ));
    }
    // Never unlink a lock file: a waiter can still hold its inode after
    // another process opens a replacement and takes a different lock.
    Ok(file)
}

#[cfg(not(unix))]
fn credential_lock_file(_: &str) -> Result<File, CliError> {
    Err(CliError::Invalid(
        "credential locking is not supported on this operating system".into(),
    ))
}

/// Revokes the refresh token where there is one, since that ends the whole chain.
pub fn revoke(kept: &Kept) -> Result<bool, CliError> {
    if let Kept::Token {
        refresh_token,
        access_token,
        client_id,
        revocation_endpoint: Some(revocation_endpoint),
        ..
    } = kept
    {
        let (token, hint) = match refresh_token {
            Some(refresh_token) => (refresh_token.as_str(), REFRESH_TOKEN),
            None => (access_token.as_str(), ACCESS_TOKEN),
        };
        revoke_token(revocation_endpoint, token, hint, client_id)?;
        return Ok(true);
    }
    Ok(false)
}

pub const ACCESS_TOKEN: &str = "access_token";
pub const REFRESH_TOKEN: &str = "refresh_token";

pub fn token_kind(token: &str) -> Option<&'static str> {
    if token.starts_with("marfa_at_") {
        Some(ACCESS_TOKEN)
    } else if token.starts_with("marfa_rt_") {
        Some(REFRESH_TOKEN)
    } else {
        None
    }
}

/// The door answers the same for a token it does not know or that belongs to another client.
pub fn revoke_token(
    endpoint: &str,
    token: &str,
    hint: &str,
    client_id: &str,
) -> Result<(), CliError> {
    cleartext::guard(endpoint);
    let door = Remote::public_at(endpoint)?;
    door.json(&Request::post(&[]).public().reading().form(&[
        ("token", token),
        ("token_type_hint", hint),
        ("client_id", client_id),
    ]))?;
    Ok(())
}

pub fn signed_out(origin: &str) -> CliError {
    CliError::SignedOut {
        origin: origin.to_string(),
    }
}

#[cfg(unix)]
fn fingerprint(origin: &str) -> String {
    hex::encode(Sha256::digest(origin.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::door::{Answer, Door};

    #[test]
    fn a_registration_names_the_machine_where_it_has_a_name() {
        assert_eq!(client_name(Some("studio")), "marfa on studio");
        assert_eq!(client_name(None), "marfa");
        let long = "m".repeat(255);
        assert_eq!(client_name(Some(&long)).chars().count(), 100);
        let machine = machine_name();
        assert!(
            machine
                .as_deref()
                .is_none_or(|name| !name.is_empty() && !name.contains('.'))
        );
    }

    #[test]
    fn a_registration_names_the_command_line_by_its_software_id() {
        let door =
            Door::open_at(|_| vec![Answer::json("201 Created", r#"{"client_id":"issued"}"#)]);
        let discovery = waiting_discovery(&door.url);
        assert_eq!(register(&discovery, Some("studio")).unwrap(), "issued");
        let sent = door.received();
        let body: Value = serde_json::from_str(&sent[0].body).unwrap();
        assert_eq!(body["software_id"], "so.marfa.cli");
        assert_eq!(body["client_name"], "studio");
        assert_eq!(body["grant_types"][0], DEVICE_CODE_GRANT);
    }

    #[cfg(unix)]
    #[test]
    fn credential_fingerprint_preserves_the_sha256_digest() {
        assert_eq!(
            fingerprint("hello world"),
            "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
        );
        assert_eq!(
            fingerprint(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    fn token_door(status: &'static str, body: &str) -> (String, Door) {
        let root = format!(
            r#"{{"name":"marfa","contract":{}}}"#,
            marfa_core::contract::CONTRACT_VERSION
        );
        let door = Door::open(vec![
            Answer::json("200 OK", &root),
            Answer::json(status, body),
        ]);
        let endpoint = format!("{}/token", door.url);
        (endpoint, door)
    }

    fn token(token_endpoint: &str, expires_at: Option<u64>, refresh_token: Option<&str>) -> Kept {
        Kept::Token {
            access_token: "marfa_at_old".into(),
            refresh_token: refresh_token.map(str::to_string),
            expires_at,
            client_id: "client".into(),
            scope: Some("*:read".into()),
            token_endpoint: token_endpoint.to_string(),
            revocation_endpoint: None,
        }
    }

    fn stale_token(token_endpoint: &str) -> Kept {
        token(token_endpoint, Some(1), Some("marfa_rt_old"))
    }

    fn document(origin: &str, issuer_origin: &str) -> String {
        serde_json::json!({
            "issuer": issuer_origin,
            "token_endpoint": format!("{origin}/oauth/token"),
            "device_authorization_endpoint": format!("{origin}/oauth/device-authorization"),
            "registration_endpoint": format!("{origin}/oauth/register"),
            "revocation_endpoint": format!("{origin}/oauth/revoke"),
            "scopes_supported": ["offline_access", "*:read", "core.note:read", "keys.mint"]
        })
        .to_string()
    }

    fn closed_origin() -> String {
        let door = Door::open(vec![]);
        let origin = door.url.clone();
        door.received();
        origin
    }

    #[test]
    fn a_stale_token_is_one_within_a_minute_of_its_end_that_can_be_refreshed() {
        let door = "http://door.invalid/token";
        assert!(is_stale(&stale_token(door)));
        assert!(!is_stale(&token(
            door,
            Some(now_seconds() + 3600),
            Some("marfa_rt_old")
        )));
        assert!(is_stale(&token(
            door,
            Some(now_seconds() + 30),
            Some("marfa_rt_old")
        )));
        assert!(
            !is_stale(&token(door, Some(1), None)),
            "without a refresh token there is nothing to refresh with"
        );
        assert!(!is_stale(&Kept::Key {
            key: "marfa_k1_x".into()
        }));
    }

    fn waiting_discovery(origin: &str) -> Discovery {
        serde_json::from_str(&document(origin, origin)).unwrap()
    }

    fn a_code(expires_in: u64) -> DeviceCode {
        DeviceCode {
            device_code: "dc".into(),
            user_code: "ABCD1234".into(),
            verification_uri: "http://door.invalid/auth/device".into(),
            verification_uri_complete: None,
            expires_in,
            interval: 1,
        }
    }

    #[test]
    fn a_login_keeps_polling_through_the_token_doors_rate_limit() {
        let limited = r#"{"error":{"code":"rate_limited","message":"Too many requests"}}"#;
        let door = Door::open_at(|_| {
            vec![
                Answer::json("429 Too Many Requests", limited).with_header("Retry-After", "2"),
                Answer::json("429 Too Many Requests", limited),
                Answer::json(
                    "200 OK",
                    r#"{"access_token":"marfa_at_new","refresh_token":"marfa_rt_new","expires_in":3600,"token_type":"Bearer"}"#,
                ),
            ]
        });
        let discovery = waiting_discovery(&door.url);
        let started = std::time::Instant::now();
        let token = wait_for_decision(&discovery, "client", &a_code(600)).unwrap();
        assert_eq!(token.access_token, "marfa_at_new");
        assert!(
            started.elapsed() >= Duration::from_secs(4),
            "the wait the door named is kept before the next poll: 1 + 2 + 1 seconds"
        );
        assert_eq!(door.received().len(), 3);
    }

    fn approval() -> Answer {
        Answer::json(
            "200 OK",
            r#"{"access_token":"marfa_at_new","refresh_token":"marfa_rt_new","expires_in":3600,"token_type":"Bearer"}"#,
        )
    }

    #[test]
    fn a_login_rides_out_a_dropped_connection_and_a_5xx_and_slows_down_each_time() {
        let down = r#"{"error":{"code":"unavailable","message":"try again"}}"#;
        let door = Door::open_at(|_| {
            vec![
                Answer::hung_up(),
                Answer::json("503 Service Unavailable", down),
                approval(),
            ]
        });
        let discovery = waiting_discovery(&door.url);
        let mut pauses = Vec::new();
        let token = wait_with(&discovery, "client", &a_code(600), |pause| {
            pauses.push(pause.as_secs());
        })
        .unwrap();
        assert_eq!(token.access_token, "marfa_at_new");
        assert_eq!(door.received().len(), 3);
        assert_eq!(
            pauses,
            [1, 6, 11],
            "the interval, then 5 s more after each failure (RFC 8628 section 3.5)"
        );
    }

    #[test]
    fn a_login_treats_a_gateways_5xx_with_no_contract_as_a_blip_too() {
        let door = Door::open_at(|_| {
            vec![
                Answer::json("502 Bad Gateway", "<html>bad gateway</html>").on_contract(None),
                approval(),
            ]
        });
        let discovery = waiting_discovery(&door.url);
        let token = wait_with(&discovery, "client", &a_code(600), |_| {}).unwrap();
        assert_eq!(token.access_token, "marfa_at_new");
        assert_eq!(door.received().len(), 2);
    }

    #[test]
    fn a_code_that_ends_during_an_outage_names_the_outage_and_otherwise_the_expiry() {
        let outage = CliError::Refused {
            status: 503,
            code: "unavailable".into(),
            message: "try again".into(),
            retry_after_seconds: None,
            request_id: None,
            details: None,
        };
        match code_ended(Some(outage)) {
            CliError::Refused { status, .. } => assert_eq!(status, 503),
            other => panic!("{other:?}"),
        }
        assert!(matches!(code_ended(None), CliError::DeviceCodeEnded));
    }

    #[test]
    fn a_login_whose_code_runs_out_during_an_outage_ends_on_the_outage() {
        let down = r#"{"error":{"code":"unavailable","message":"try again"}}"#;
        let door = Door::open_at(|_| vec![Answer::json("503 Service Unavailable", down)]);
        let discovery = waiting_discovery(&door.url);
        let outcome = wait_with(&discovery, "client", &a_code(1), std::thread::sleep);
        match outcome {
            Err(CliError::Refused { status, code, .. }) => {
                assert_eq!((status, code.as_str()), (503, "unavailable"));
            }
            other => panic!("{:?}", other.map(|_| ())),
        }
        assert_eq!(
            door.received().len(),
            1,
            "the code is not polled past its end"
        );
    }

    #[test]
    fn a_login_ends_on_a_refusal_that_is_not_a_wait() {
        let body = r#"{"error":{"code":"access_denied","message":"no"}}"#;
        let door = Door::open_at(|_| vec![Answer::json("400 Bad Request", body)]);
        let discovery = waiting_discovery(&door.url);
        match wait_with(&discovery, "client", &a_code(600), |_| {}) {
            Err(CliError::Refused { code, .. }) => assert_eq!(code, "access_denied"),
            other => panic!("{:?}", other.map(|_| ())),
        }
        assert_eq!(door.received().len(), 1, "a refusal is not polled again");
    }

    #[test]
    fn a_login_whose_code_is_gone_says_to_run_login_again_and_exits_where_a_retry_can_work() {
        for refusal in ["expired_token", "invalid_grant"] {
            let body = format!(r#"{{"error":{{"code":"{refusal}","message":"no"}}}}"#);
            let door = Door::open_at(|_| vec![Answer::json("400 Bad Request", &body)]);
            let discovery = waiting_discovery(&door.url);
            let ended = wait_with(&discovery, "client", &a_code(600), |_| {})
                .map(|_| ())
                .unwrap_err();
            assert!(matches!(ended, CliError::DeviceCodeEnded), "{ended:?}");
            assert_eq!(ended.exit(), crate::error::Exit::Environment);
            let message = ended.to_string();
            assert!(message.contains("no longer valid"), "{message}");
            assert!(message.contains("marfa login"), "{message}");
            assert_eq!(door.received().len(), 1, "{refusal} is not polled again");
        }
    }

    #[test]
    fn discovery_is_held_to_the_origin_it_was_read_from() {
        let elsewhere = "https://elsewhere.invalid";

        let door = Door::open_at(|own| vec![Answer::json("200 OK", &document(own, own))]);
        let discovery = discover(&Remote::public_at(&door.url).unwrap()).unwrap();
        assert_eq!(
            door.received()[0].path(),
            "/.well-known/oauth-authorization-server"
        );
        assert_eq!(
            default_scope(&discovery).unwrap(),
            "offline_access *:read keys.mint",
            "the owner's scopes the server supports, in the owner's order, and none it does not"
        );
        let mut unlisted = discovery.clone();
        unlisted.scopes_supported.clear();
        assert_eq!(
            default_scope(&unlisted).unwrap(),
            OWNER_SCOPES.join(" "),
            "a document that does not list its scopes is asked for the whole default"
        );
        let mut foreign = discovery.clone();
        foreign.scopes_supported = vec!["core.note:read".into()];
        assert!(matches!(default_scope(&foreign), Err(CliError::Invalid(_))));
        let issuer_origin = Url::parse(&discovery.issuer)
            .unwrap()
            .origin()
            .ascii_serialization();
        assert!(on_issuer(&discovery, &format!("{issuer_origin}/auth/device")).is_ok());
        assert!(
            on_issuer(&discovery, &format!("{elsewhere}/auth/device")).is_err(),
            "a page off the issuer is not opened"
        );
        assert!(
            on_issuer(&discovery, "file:///etc/passwd").is_err(),
            "a page that is not a web page is not opened"
        );
        assert!(
            on_issuer(&discovery, &format!("blob:{issuer_origin}/x")).is_err(),
            "a blob URL carries its inner origin, so only the scheme check refuses it"
        );
        let code = DeviceCode {
            device_code: "dc".into(),
            user_code: "ABCD1234".into(),
            verification_uri: format!("{issuer_origin}/auth/device"),
            verification_uri_complete: Some(format!("{elsewhere}/auth/device?user_code=ABCD1234")),
            expires_in: 600,
            interval: 5,
        };
        assert!(
            pages_on_issuer(&discovery, &code).is_err(),
            "the complete page is checked as well as the plain one"
        );
        let code = DeviceCode {
            verification_uri_complete: None,
            ..code
        };
        assert!(pages_on_issuer(&discovery, &code).is_ok());

        let door = Door::open_at(|own| vec![Answer::json("200 OK", &document(own, elsewhere))]);
        let refused = discover(&Remote::public_at(&door.url).unwrap());
        door.received();
        assert!(
            matches!(&refused, Err(CliError::Invalid(message)) if message.contains("speaks for another")),
            "{refused:?}"
        );

        for issuer in ["/auth", "/"] {
            let door = Door::open_at(|own| {
                let mut pathed: Value = serde_json::from_str(&document(own, own)).unwrap();
                pathed["issuer"] = Value::String(format!("{own}{issuer}"));
                vec![Answer::json("200 OK", &pathed.to_string())]
            });
            let refused = discover(&Remote::public_at(&door.url).unwrap());
            door.received();
            assert!(
                matches!(&refused, Err(CliError::Invalid(message)) if message.contains("speaks for another")),
                "an issuer of {issuer} on the same origin is another issuer: {refused:?}"
            );
        }

        let other_port = closed_origin();
        let door = Door::open_at(|own| {
            let mut moved: Value = serde_json::from_str(&document(own, own)).unwrap();
            moved["token_endpoint"] = Value::String(format!("{other_port}/oauth/token"));
            vec![Answer::json("200 OK", &moved.to_string())]
        });
        let refused = discover(&Remote::public_at(&door.url).unwrap());
        door.received();
        assert!(
            matches!(&refused, Err(CliError::Invalid(message)) if message.contains("off the issuer")),
            "{refused:?}"
        );
    }

    #[test]
    fn a_device_code_and_a_revoked_token_are_guarded_before_they_are_sent() {
        let door = Door::open(vec![
            Answer::json("400 Bad Request", r#"{"error":"authorization_pending"}"#),
            Answer::json("200 OK", "{}"),
        ]);
        let discovery: Discovery = serde_json::from_str(&document(&door.url, &door.url)).unwrap();
        poll(&discovery, "client", "dc").unwrap();
        let revocation = format!("{}/oauth/revoke", door.url);
        let kept = Kept::Token {
            access_token: "marfa_at_x".into(),
            refresh_token: Some("marfa_rt_x".into()),
            expires_at: None,
            client_id: "client".into(),
            scope: None,
            token_endpoint: discovery.token_endpoint.clone(),
            revocation_endpoint: Some(revocation.clone()),
        };
        assert!(revoke(&kept).unwrap());
        assert_eq!(
            cleartext::guarded(),
            vec![discovery.token_endpoint.clone(), revocation]
        );
        door.received();
    }

    #[test]
    fn a_poll_reads_pending_slow_down_a_refusal_and_a_token() {
        let door = Door::open(vec![
            Answer::json("400 Bad Request", r#"{"error":"authorization_pending"}"#),
            Answer::json("400 Bad Request", r#"{"error":"slow_down"}"#),
            Answer::json(
                "400 Bad Request",
                r#"{"error":"access_denied","error_description":"the person declined"}"#,
            ),
            Answer::json(
                "200 OK",
                r#"{"access_token":"marfa_at_1","token_type":"Bearer","expires_in":3600}"#,
            ),
        ]);
        let discovery: Discovery = serde_json::from_str(&document(&door.url, &door.url)).unwrap();
        assert!(matches!(
            poll(&discovery, "client", "dc").unwrap(),
            Poll::Pending
        ));
        assert!(matches!(
            poll(&discovery, "client", "dc").unwrap(),
            Poll::SlowDown
        ));
        match poll(&discovery, "client", "dc") {
            Err(CliError::Refused { code, .. }) => assert_eq!(code, "access_denied"),
            other => panic!("{other:?}"),
        }
        match poll(&discovery, "client", "dc").unwrap() {
            Poll::Token(token) => assert_eq!(token.access_token, "marfa_at_1"),
            other => panic!("{other:?}"),
        }
        let sent = door.received();
        assert_eq!(sent.len(), 4);
        assert_eq!(sent[0].path(), "/oauth/token");
        assert!(
            sent[0]
                .body
                .contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"),
            "{}",
            sent[0].body
        );
        assert!(sent[0].body.contains("device_code=dc"), "{}", sent[0].body);
    }

    #[test]
    fn a_refresh_keeps_the_rotated_pair_and_sends_the_spent_token_once() {
        let (endpoint, door) = token_door(
            "200 OK",
            r#"{"access_token":"marfa_at_new","refresh_token":"marfa_rt_new","expires_in":3600,"token_type":"Bearer","scope":"*:read"}"#,
        );
        let origin = door.url.clone();
        let _keychain = credentials::hold(&origin);
        credentials::keep(&origin, &stale_token(&endpoint)).unwrap();
        let outcome = refresh(&origin, None);
        let received = door.received();
        assert_eq!(received.len(), 2);
        assert_eq!(received[0].path(), "/");
        assert_eq!(received[0].header("authorization"), None);
        let sent = &received[1];
        assert_eq!(sent.method(), "POST");
        assert_eq!(sent.path(), "/token");
        assert_eq!(
            sent.header("content-type"),
            Some("application/x-www-form-urlencoded")
        );
        assert!(
            sent.body.contains("grant_type=refresh_token"),
            "{}",
            sent.body
        );
        assert!(
            sent.body.contains("refresh_token=marfa_rt_old"),
            "{}",
            sent.body
        );
        assert!(sent.body.contains("client_id=client"), "{}", sent.body);
        match outcome.unwrap() {
            Kept::Token {
                access_token,
                refresh_token,
                expires_at,
                ..
            } => {
                assert_eq!(access_token, "marfa_at_new");
                assert_eq!(refresh_token.as_deref(), Some("marfa_rt_new"));
                assert!(expires_at.unwrap() > now_seconds() + 3000);
            }
            Kept::Key { .. } => panic!("a refresh answered a key"),
        }
    }

    #[test]
    fn a_set_already_rotated_by_another_process_is_not_refreshed_again() {
        let origin = format!("https://rotated.invalid:{}", std::process::id());
        let _keychain = credentials::hold(&origin);
        // Nothing listens here, so a refresh that should not happen fails.
        let endpoint = format!("{}/token", closed_origin());
        let fresh = token(
            &endpoint,
            Some(now_seconds() + 3600),
            Some("marfa_rt_fresh"),
        );
        credentials::keep(&origin, &fresh).unwrap();
        assert_eq!(
            refresh(&origin, None).unwrap(),
            fresh,
            "not stale: nothing to do"
        );
        assert_eq!(
            refresh(&origin, Some("marfa_at_refused_elsewhere")).unwrap(),
            fresh,
            "the refused bearer is not the kept one: another process already refreshed"
        );
    }

    #[test]
    fn a_renewal_on_one_server_leaves_another_current() {
        let (endpoint, door) = token_door(
            "200 OK",
            r#"{"access_token":"marfa_at_new","refresh_token":"marfa_rt_new","expires_in":3600}"#,
        );
        let watched = door.url.clone();
        let chosen = format!("https://chosen.invalid:{}", std::process::id());
        let _keychain = credentials::hold(&watched);
        credentials::keep(&watched, &stale_token(&endpoint)).unwrap();
        credentials::make_current(&chosen).unwrap();
        assert_eq!(refresh(&watched, None).unwrap().bearer(), "marfa_at_new");
        door.received();
        assert_eq!(credentials::current().unwrap(), Some(chosen));
    }

    #[test]
    fn a_renewal_with_no_current_server_sets_none() {
        let (endpoint, door) = token_door(
            "200 OK",
            r#"{"access_token":"marfa_at_new","refresh_token":"marfa_rt_new","expires_in":3600}"#,
        );
        let watched = door.url.clone();
        let _keychain = credentials::hold(&watched);
        credentials::keep(&watched, &stale_token(&endpoint)).unwrap();
        assert_eq!(credentials::current().unwrap(), None);
        assert_eq!(refresh(&watched, None).unwrap().bearer(), "marfa_at_new");
        door.received();
        assert_eq!(credentials::current().unwrap(), None);
    }

    #[test]
    fn a_dead_grant_ends_the_sign_in_and_any_other_refusal_leaves_it() {
        let root = format!(
            r#"{{"name":"marfa","contract":{}}}"#,
            marfa_core::contract::CONTRACT_VERSION
        );
        let door = Door::open(vec![
            Answer::json("200 OK", &root),
            Answer::json(
                "429 Too Many Requests",
                r#"{"error":{"code":"rate_limited","message":"slow down"}}"#,
            ),
            Answer::json("200 OK", &root),
            Answer::json(
                "400 Bad Request",
                r#"{"error":"invalid_grant","error_description":"revoked"}"#,
            ),
        ]);
        let endpoint = format!("{}/token", door.url);
        let origin = door.url.clone();
        let _keychain = credentials::hold(&origin);
        credentials::keep(&origin, &stale_token(&endpoint)).unwrap();
        credentials::make_current(&origin).unwrap();
        let outcome = refresh(&origin, None);
        assert!(
            matches!(outcome, Err(CliError::Refused { status: 429, .. })),
            "{outcome:?}"
        );
        assert_eq!(
            credentials::read(&origin).unwrap(),
            Some(stale_token(&endpoint)),
            "a 429 is the server's answer to this call, not the end of the grant"
        );

        let outcome = refresh(&origin, None);
        door.received();
        assert!(
            matches!(outcome, Err(CliError::SignedOut { .. })),
            "{outcome:?}"
        );
        assert_eq!(credentials::read(&origin).unwrap(), None);
        assert_eq!(
            credentials::current().unwrap().as_deref(),
            Some(origin.as_str()),
            "the origin stays current so the next command names the server it lost"
        );
    }

    #[test]
    fn a_token_endpoint_that_is_no_longer_served_ends_the_sign_in() {
        let root = format!(
            r#"{{"name":"marfa","contract":{}}}"#,
            marfa_core::contract::CONTRACT_VERSION
        );
        let door = Door::open(vec![
            Answer::json("200 OK", &root),
            Answer::json(
                "404 Not Found",
                r#"{"error":{"code":"not_found","message":"Not found"}}"#,
            ),
        ]);
        let endpoint = format!("{}/oauth/token", door.url);
        let origin = door.url.clone();
        let _keychain = credentials::hold(&origin);
        credentials::keep(&origin, &stale_token(&endpoint)).unwrap();
        credentials::make_current(&origin).unwrap();
        let outcome = refresh(&origin, None);
        door.received();
        assert!(
            matches!(outcome, Err(CliError::SignedOut { .. })),
            "{outcome:?}"
        );
        assert_eq!(credentials::read(&origin).unwrap(), None);
        assert_eq!(
            credentials::current().unwrap().as_deref(),
            Some(origin.as_str())
        );
    }

    #[test]
    fn no_step_of_signing_in_is_announced_as_a_write() {
        let root = format!(
            r#"{{"name":"marfa","contract":{}}}"#,
            marfa_core::contract::CONTRACT_VERSION
        );
        let door = Door::open(vec![
            Answer::json("201 Created", r#"{"client_id":"issued"}"#),
            Answer::json(
                "200 OK",
                r#"{"device_code":"dc","user_code":"ABCD1234","verification_uri":"http://door.invalid/auth/device","expires_in":600,"interval":1}"#,
            ),
            Answer::json(
                "200 OK",
                r#"{"access_token":"marfa_at_1","refresh_token":"marfa_rt_1","token_type":"Bearer","expires_in":3600}"#,
            ),
            Answer::json("200 OK", &root),
            Answer::json(
                "200 OK",
                r#"{"access_token":"marfa_at_2","refresh_token":"marfa_rt_2","token_type":"Bearer","expires_in":3600}"#,
            ),
            Answer::json("200 OK", "{}"),
            Answer::json("201 Created", r#"{"id":"i"}"#),
        ]);
        let origin = door.url.clone();
        let discovery = waiting_discovery(&origin);
        let client = register(&discovery, Some("studio")).unwrap();
        let code = device_code(&discovery, &client, "*:read", false).unwrap();
        assert!(matches!(
            poll(&discovery, &client, &code.device_code).unwrap(),
            Poll::Token(_)
        ));
        let _keychain = credentials::hold(&origin);
        credentials::keep(&origin, &stale_token(&discovery.token_endpoint)).unwrap();
        let mut kept = refresh(&origin, None).unwrap();
        if let Kept::Token {
            revocation_endpoint,
            ..
        } = &mut kept
        {
            revocation_endpoint.clone_from(&discovery.revocation_endpoint);
        }
        assert!(revoke(&kept).unwrap());
        assert_eq!(crate::writing::announced(), Vec::<String>::new());
        // Witness: a write to the same server is announced.
        Remote::public_at(&origin)
            .unwrap()
            .json(&Request::post(&["items"]).public())
            .unwrap();
        assert_eq!(crate::writing::announced(), vec![origin]);
        let received = door.received();
        let paths: Vec<&str> = received.iter().map(|sent| sent.path()).collect();
        assert_eq!(
            paths,
            [
                "/oauth/register",
                "/oauth/device-authorization",
                "/oauth/token",
                "/",
                "/oauth/token",
                "/oauth/revoke",
                "/items",
            ]
        );
    }

    #[test]
    fn no_debug_shows_a_token_or_a_device_code() {
        let tokens = TokenSet {
            access_token: "access-witness".into(),
            refresh_token: Some("refresh-witness".into()),
            expires_in: Some(3600),
            scope: Some("core.note:read".into()),
        };
        let device = DeviceCode {
            device_code: "device-witness".into(),
            user_code: "ABCD-EFGH".into(),
            verification_uri: "https://marfa.example/device".into(),
            verification_uri_complete: None,
            expires_in: 600,
            interval: 5,
        };
        let shown = [
            format!("{tokens:?}"),
            format!("{:?}", Poll::Token(tokens.clone())),
            format!("{device:?}"),
        ];
        for text in &shown {
            for secret in ["access-witness", "refresh-witness", "device-witness"] {
                assert!(!text.contains(secret), "{text}");
            }
        }
        // Witness: what is not secret is still shown.
        assert!(
            shown[1].contains("Token(TokenSet { expires_in: Some(3600)"),
            "{}",
            shown[1]
        );
        assert!(shown[2].contains("ABCD-EFGH"), "{}", shown[2]);
    }

    #[test]
    fn a_kept_credential_is_not_found_while_the_keychain_is_off() {
        let origin = format!("https://off-credential.invalid:{}", std::process::id());
        let _keychain = credentials::hold(&origin);
        let kept = Kept::Key {
            key: "marfa_k1_kept".into(),
        };
        credentials::keep(&origin, &kept).unwrap();
        assert_eq!(resolve_credential(&origin, true).unwrap(), Some(kept));

        credentials::turn_off();
        assert_eq!(resolve_credential(&origin, true).unwrap(), None);
        // No lock is taken for a store that is not used.
        let mut ran = false;
        with_credential_lock(&origin, || {
            ran = true;
            Ok(())
        })
        .unwrap();
        assert!(ran);
    }
}

#[cfg(all(test, unix))]
mod process_tests;
