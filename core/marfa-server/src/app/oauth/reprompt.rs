//! `prompt=login` and `max_age`: an authorization request only a new session satisfies.

use rusqlite::Connection;

use super::{CODE_SECONDS, MS_PER_SECOND};
use super::{signed_link, store};
use crate::app::App;
use crate::app::auth::session::Session;
use crate::app::clock::Stamp;
use crate::app::refusal::Result;

const LOGIN: &str = "login";
const NONE: &str = "none";
const CONSENT: &str = "consent";
const PROMPT: &str = "prompt";
const LOGIN_AFTER: &str = "login_after";
const LOGIN_FROM: &str = "login_from";

/// The words of a `prompt` parameter: split on ASCII whitespace, empty words dropped.
#[derive(Clone, Debug, Default)]
pub(super) struct Prompt(Vec<String>);

impl Prompt {
    pub(super) fn parse(text: Option<&str>) -> Self {
        let words = text.unwrap_or_default().split_ascii_whitespace();
        Self(words.map(str::to_string).collect())
    }

    fn has(&self, wanted: &str) -> bool {
        self.0.iter().any(|word| word == wanted)
    }

    pub(super) fn asks_login(&self) -> bool {
        self.has(LOGIN)
    }

    pub(super) fn asks_none(&self) -> bool {
        self.has(NONE)
    }

    pub(super) fn asks_consent(&self) -> bool {
        self.has(CONSENT)
    }

    /// OpenID Connect Core section 3.1.2.1 forbids combining `none` with other values.
    pub(super) fn none_with_another(&self) -> bool {
        self.asks_none() && self.0.len() > 1
    }

    pub(super) fn with_login(&self) -> String {
        if self.asks_login() {
            return self.0.join(" ");
        }
        self.0
            .iter()
            .map(String::as_str)
            .chain([LOGIN])
            .collect::<Vec<_>>()
            .join(" ")
    }

    pub(super) fn without_login(&self) -> Self {
        Self(
            self.0
                .iter()
                .filter(|word| *word != LOGIN)
                .cloned()
                .collect(),
        )
    }
}

/// OpenID Connect Core section 3.1.2.1: seconds, as digits alone.
pub(super) fn max_age(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok()?.checked_mul(MS_PER_SECOND)
}

/// A sign-in dated after now is not recent.
pub(super) fn signed_in_too_long_ago(
    app: &App,
    max_age_text: Option<&str>,
    session: Option<&Session>,
) -> bool {
    let Some(limit) = max_age_text.and_then(max_age) else {
        return false;
    };
    let now = app.clock.now_ms();
    session
        .is_none_or(|session| !(0..=limit).contains(&now.saturating_sub(session.created_at.ms())))
}

pub(super) async fn began_before_asked(
    app: &App,
    client_id: &str,
    session: Option<&Session>,
) -> Result<bool> {
    let Some(session) = session else {
        return Ok(false);
    };
    let (client_id, owner) = (client_id.to_string(), session.clone());
    app.db
        .read(move |tx| before_asked(tx, &client_id, &owner))
        .await
}

pub(super) fn before_asked(tx: &Connection, client_id: &str, session: &Session) -> Result<bool> {
    Ok(store::login_after(tx, client_id, &session.owner_id)?
        .is_some_and(|after| session.created_at.ms() < after.ms()))
}

/// The later of a code's own `max_age` bound and the time the app's consent asks for.
pub(super) fn later(one: Option<Stamp>, other: Option<Stamp>) -> Option<Stamp> {
    match (one, other) {
        (Some(one), Some(other)) => Some(if one.ms() >= other.ms() { one } else { other }),
        (one, other) => one.or(other),
    }
}

/// A session dated after now is not recent.
pub(super) fn began_since(session: &Session, after: Option<Stamp>, now: Stamp) -> bool {
    after.is_none_or(|after| (after.ms()..=now.ms()).contains(&session.created_at.ms()))
}

/// The ID covers a sign-in within the same millisecond as the request; the time covers
/// a link opened in a browser that signed in earlier.
pub(super) fn signed_in_since(app: &App, query: &str, session: Option<&Session>) -> bool {
    let now = app.clock.now_ms() / MS_PER_SECOND;
    let Ok(link) = signed_link::verify(query, now, &app.settings.start.auth_secret) else {
        return false;
    };
    let after = link.get(LOGIN_AFTER).and_then(|at| at.parse::<i64>().ok());
    match (session, after, link.get(LOGIN_FROM)) {
        (Some(session), Some(after), Some(from)) => {
            from != session.id && session.created_at.ms() >= after
        }
        _ => false,
    }
}

pub(super) fn signed_request(
    app: &App,
    mut params: Vec<(String, String)>,
    prompt: &str,
    session: Option<&Session>,
) -> Result<String> {
    let now_ms = app.clock.now_ms();
    let now = now_ms / MS_PER_SECOND;
    params.push((PROMPT.to_string(), prompt.to_string()));
    params.push((LOGIN_AFTER.to_string(), now_ms.to_string()));
    params.push((
        LOGIN_FROM.to_string(),
        session.map_or_else(String::new, |session| session.id.clone()),
    ));
    signed_link::sign(&params, now + CODE_SECONDS, &app.settings.start.auth_secret)
}
