use askama::Template;

use super::messages;
use super::wait::{self, Wait};
use super::{Needs, Page, document, render_body};
use crate::app::refusal::Result;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceProblem {
    /// Unknown, or expired and already removed: the page cannot tell which.
    InvalidCode,
    ExpiredCode,
    /// The form was sent with nothing in the field.
    MissingCode,
    TooManyAttempts(Option<Wait>),
    Other,
}

impl DeviceProblem {
    pub fn from_query(error: Option<&str>, retry_after: Option<&str>) -> Option<DeviceProblem> {
        Some(match error? {
            "" => return None,
            "invalid_code" => DeviceProblem::InvalidCode,
            "expired_code" => DeviceProblem::ExpiredCode,
            "missing_code" => DeviceProblem::MissingCode,
            "too_many_attempts" => DeviceProblem::TooManyAttempts(Wait::from_query(retry_after)),
            _ => DeviceProblem::Other,
        })
    }

    fn message(self) -> String {
        match self {
            DeviceProblem::InvalidCode => {
                "That code isn’t right or has expired. Check your device.".into()
            }
            DeviceProblem::ExpiredCode => {
                "That code has expired. Start again on your device.".into()
            }
            DeviceProblem::MissingCode => "Enter the code.".into(),
            DeviceProblem::TooManyAttempts(wait) => format!(
                "Too many codes. {}.",
                wait::try_again(wait.as_ref().map(|wait| wait as &dyn std::fmt::Display))
            ),
            DeviceProblem::Other => messages::SOMETHING_WENT_WRONG.into(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeviceEntry {
    pub user_code: String,
    pub problem: Option<DeviceProblem>,
}

#[derive(Template)]
#[template(path = "device.html")]
struct DeviceBody<'a> {
    view: &'a DeviceEntry,
    problem_message: Option<String>,
    invalid_code: bool,
}

pub fn device_entry(view: &DeviceEntry) -> Result<Page> {
    let body = render_body(&DeviceBody {
        view,
        problem_message: view.problem.map(DeviceProblem::message),
        invalid_code: matches!(
            view.problem,
            Some(
                DeviceProblem::InvalidCode
                    | DeviceProblem::ExpiredCode
                    | DeviceProblem::MissingCode
            )
        ),
    })?;
    document("Enter the code", &body, Needs::default())
}

#[derive(Debug, Clone)]
pub struct DeviceCheck {
    pub user_code: String,
    pub typed: String,
}

#[derive(Template)]
#[template(path = "device_check.html")]
struct DeviceCheckBody<'a> {
    view: &'a DeviceCheck,
    said: String,
}

pub fn device_check(view: &DeviceCheck) -> Result<Page> {
    let code = &view.user_code;
    let said = match (code.get(..4), code.get(4..)) {
        (Some(first), Some(rest)) if !rest.is_empty() => format!("{first}-{rest}"),
        _ => code.clone(),
    };
    let body = render_body(&DeviceCheckBody { view, said })?;
    document("Check the code", &body, Needs::default())
}
