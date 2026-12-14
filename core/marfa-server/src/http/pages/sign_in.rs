use askama::Template;

use super::messages::{self, too_many_attempts_for};
use super::wait::Wait;
use super::{Needs, Page, document, render_body};
use crate::app::refusal::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Missing {
    pub username: bool,
    pub password: bool,
}

impl Missing {
    fn named(names: &[&str]) -> Missing {
        Missing {
            username: names.contains(&"username"),
            password: names.contains(&"password"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInProblem {
    InvalidCredentials,
    MissingField(Missing),
    TooManyAttempts(Option<Wait>),
    Other,
}

impl SignInProblem {
    /// No error names no problem; a code the page was not built to know is never repeated.
    pub fn from_query(
        error: Option<&str>,
        retry_after: Option<&str>,
        missing: &[&str],
    ) -> Option<SignInProblem> {
        Some(match error? {
            "" => return None,
            "invalid_credentials" => SignInProblem::InvalidCredentials,
            "missing_field" => SignInProblem::MissingField(Missing::named(missing)),
            "too_many_attempts" => SignInProblem::TooManyAttempts(Wait::from_query(retry_after)),
            _ => SignInProblem::Other,
        })
    }

    fn message(self) -> String {
        match self {
            SignInProblem::InvalidCredentials => "That username or password isn’t right".into(),
            SignInProblem::MissingField(_) => "Enter your username and your password".into(),
            SignInProblem::TooManyAttempts(wait) => too_many_attempts_for(wait),
            SignInProblem::Other => messages::SOMETHING_WENT_WRONG.trim_end_matches('.').into(),
        }
    }

    fn names_a_passkey(self) -> bool {
        matches!(self, SignInProblem::TooManyAttempts(_))
    }

    fn marks(self) -> (bool, bool) {
        match self {
            SignInProblem::InvalidCredentials => (false, true),
            SignInProblem::MissingField(missing) => (missing.username, missing.password),
            SignInProblem::TooManyAttempts(_) | SignInProblem::Other => (false, false),
        }
    }
}

pub(super) fn unverified(address: Option<&str>) -> String {
    match address {
        Some(address) => format!("unverified, {address}"),
        None => "unverified".to_owned(),
    }
}

#[derive(Debug, Clone)]
pub struct SignIn {
    pub username: String,
    /// A path on the instance. The caller has already replaced anything else.
    pub return_to: String,
    pub authorization: Option<String>,
    pub app: Option<String>,
    pub app_address: Option<String>,
    pub problem: Option<SignInProblem>,
    pub recovered: bool,
    pub passkeys: u64,
    pub passkey: bool,
}

#[derive(Template)]
#[template(path = "sign_in.html")]
struct SignInBody<'a> {
    view: &'a SignIn,
    unverified: String,
    problem_message: Option<String>,
    has_problem: bool,
    username_invalid: bool,
    password_invalid: bool,
    passkey_advice: &'static str,
    recovered_line: String,
}

pub(super) fn recovered_words(passkeys: u64) -> String {
    let left = match passkeys {
        0 => "No passkeys still sign in.".to_string(),
        1 => "1 passkey still signs in.".to_string(),
        count => format!("{count} passkeys still sign in."),
    };
    format!("Your password has been changed. {left}")
}

pub fn sign_in(view: &SignIn) -> Result<Page> {
    let (username_invalid, password_invalid) =
        view.problem.map_or((false, false), SignInProblem::marks);
    let body = render_body(&SignInBody {
        view,
        unverified: unverified(view.app_address.as_deref()),
        problem_message: view.problem.map(SignInProblem::message),
        has_problem: view.problem.is_some(),
        username_invalid,
        password_invalid,
        passkey_advice: if view.passkey && view.problem.is_some_and(SignInProblem::names_a_passkey)
        {
            messages::PASSKEY_ADVICE
        } else {
            ""
        },
        recovered_line: recovered_words(view.passkeys),
    })?;
    document(
        "Sign in",
        &body,
        Needs {
            connect: true,
            confirm_dialog: None,
        },
    )
}

#[derive(Debug, Clone)]
pub struct SignedIn {
    pub username: String,
    /// Where Continue goes. Anything but a path on the instance becomes `/`.
    pub continue_to: String,
}

#[derive(Template)]
#[template(path = "signed_in.html")]
struct SignedInBody<'a> {
    view: &'a SignedIn,
}

fn local_path(candidate: &str) -> &str {
    let is_path = candidate.starts_with('/')
        && !candidate.starts_with("//")
        && !candidate.starts_with("/\\")
        && !candidate.chars().any(char::is_control);
    if is_path { candidate } else { "/" }
}

pub fn signed_in(view: &SignedIn) -> Result<Page> {
    let view = SignedIn {
        continue_to: local_path(&view.continue_to).to_owned(),
        ..view.clone()
    };
    let body = render_body(&SignedInBody { view: &view })?;
    document(
        "You’re signed in",
        &body,
        Needs {
            connect: true,
            confirm_dialog: None,
        },
    )
}

#[derive(Debug, Clone)]
pub struct Running {
    pub username: String,
}

#[derive(Template)]
#[template(path = "running.html")]
struct RunningBody<'a> {
    view: &'a Running,
}

pub fn running(view: &Running) -> Result<Page> {
    let body = render_body(&RunningBody { view })?;
    document(
        "This Marfa is running",
        &body,
        Needs {
            connect: true,
            confirm_dialog: None,
        },
    )
}

#[derive(Template)]
#[template(path = "forgot_password.html")]
struct ForgotPasswordBody;

pub fn forgot_password() -> Result<Page> {
    let body = render_body(&ForgotPasswordBody)?;
    document("Forgot your password?", &body, Needs::default())
}
