use axum::http::{HeaderMap, HeaderValue, header};

use crate::app::addresses::Address;
use crate::app::auth::device;
use crate::app::auth::passkeys::CHALLENGE_LIFE_MS;
use crate::app::refusal::{Refusal, Result};

const SESSION_ON_HTTPS: &str = "__Host-marfa_session";
const SESSION: &str = "marfa_session";
const SETUP: &str = "marfa_setup";
const RECOVERED: &str = "marfa_recovered";
const RECOVERED_PATH: &str = "/auth/sign-in";
const RECOVERED_MAX_AGE: i64 = 120;
const PASSKEY_ON_HTTPS: &str = "__Host-marfa_passkey_challenge";
const PASSKEY: &str = "marfa_passkey_challenge";
const DEVICE_ON_HTTPS: &str = "__Host-marfa_device";
const DEVICE: &str = "marfa_device";
const DEVICE_MAX_AGE: i64 = device::LIFE_MS / 1000;
const SESSION_MAX_AGE: i64 = 400 * 24 * 3600;
const SETUP_MAX_AGE: i64 = 15 * 60;
const PASSKEY_MAX_AGE: i64 = CHALLENGE_LIFE_MS / 1000;

fn session_name(address: &Address) -> &'static str {
    if address.is_https() {
        SESSION_ON_HTTPS
    } else {
        SESSION
    }
}

fn value(text: String) -> Result<HeaderValue> {
    HeaderValue::from_str(&text).map_err(|_| Refusal::internal("a cookie did not form"))
}

fn secure(address: &Address) -> &'static str {
    if address.is_https() { "; Secure" } else { "" }
}

pub fn session(address: &Address, token: &str) -> Result<HeaderValue> {
    let name = session_name(address);
    let secure = secure(address);
    value(format!(
        "{name}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={SESSION_MAX_AGE}{secure}"
    ))
}

pub fn session_ended(address: &Address) -> Result<HeaderValue> {
    let name = session_name(address);
    let secure = secure(address);
    value(format!(
        "{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{secure}"
    ))
}

pub fn setup(address: &Address, token: &str) -> Result<HeaderValue> {
    let secure = secure(address);
    value(format!(
        "{SETUP}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={SETUP_MAX_AGE}{secure}"
    ))
}

pub fn setup_ended(address: &Address) -> Result<HeaderValue> {
    let secure = secure(address);
    value(format!(
        "{SETUP}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}"
    ))
}

/// The notice's cookie carries how many passkeys the recovery reported, so the page tells nothing it was not given.
pub fn recovered(address: &Address, passkeys: u64) -> Result<HeaderValue> {
    let secure = secure(address);
    value(format!(
        "{RECOVERED}={passkeys}; Path={RECOVERED_PATH}; HttpOnly; SameSite=Strict; Max-Age={RECOVERED_MAX_AGE}{secure}"
    ))
}

pub fn recovered_ended(address: &Address) -> Result<HeaderValue> {
    let secure = secure(address);
    value(format!(
        "{RECOVERED}=; Path={RECOVERED_PATH}; HttpOnly; SameSite=Strict; Max-Age=0{secure}"
    ))
}

/// The passkey count a recovery told, or `None` when the cookie is absent or is not a plain count.
pub fn recovered_passkeys(headers: &HeaderMap) -> Option<u64> {
    let told = read(headers, RECOVERED)?;
    if told.is_empty() || !told.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    told.parse().ok()
}

fn passkey_name(address: &Address) -> &'static str {
    if address.is_https() {
        PASSKEY_ON_HTTPS
    } else {
        PASSKEY
    }
}

pub fn passkey_challenge(address: &Address, token: &str) -> Result<HeaderValue> {
    let name = passkey_name(address);
    let secure = secure(address);
    value(format!(
        "{name}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={PASSKEY_MAX_AGE}{secure}"
    ))
}

fn device_name(address: &Address) -> &'static str {
    if address.is_https() {
        DEVICE_ON_HTTPS
    } else {
        DEVICE
    }
}

pub fn device(address: &Address, mark: &str) -> Result<HeaderValue> {
    let name = device_name(address);
    let secure = secure(address);
    value(format!(
        "{name}={mark}; Path=/; HttpOnly; SameSite=Lax; Max-Age={DEVICE_MAX_AGE}{secure}"
    ))
}

pub fn device_mark<'h>(headers: &'h HeaderMap, address: &Address) -> Option<&'h str> {
    read(headers, device_name(address))
}

fn read<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            (key == name).then_some(value)
        })
}

pub fn session_token<'h>(headers: &'h HeaderMap, address: &Address) -> Option<&'h str> {
    read(headers, session_name(address))
}

pub fn passkey_challenge_token<'h>(headers: &'h HeaderMap, address: &Address) -> Option<&'h str> {
    read(headers, passkey_name(address))
}

pub fn setup_token(headers: &HeaderMap) -> Option<&str> {
    read(headers, SETUP)
}

pub fn holds_setup(headers: &HeaderMap) -> bool {
    setup_token(headers).is_some()
}
