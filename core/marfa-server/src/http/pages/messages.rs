use std::fmt::Display;

use serde_json::json;

use super::wait::{self, Wait};

pub const SOMETHING_WENT_WRONG: &str = "Something went wrong. Try again.";
pub const PASSWORD_MISSING: &str = "Enter your password.";
pub const CURRENT_PASSWORD_MISSING: &str = "Enter your current password.";
pub const PASSWORD_NOT_RIGHT: &str = "That password isn’t right.";
pub const PASSWORD_TOO_SHORT: &str = "Use at least 8 characters.";
pub const PASSWORDS_DIFFER: &str = "The passwords don’t match.";
pub const PASSKEY_NAME_MISSING: &str = "Enter a name for the passkey.";
pub const DEVICE_HAS_PASSKEY: &str = "This device already has a passkey here.";
pub const PASSKEY_ADVICE: &str = ", or use a passkey";
pub const ACCESS_CHANGED: &str =
    "This app’s access changed after this page opened. Check what to allow, then try again.";

/// The refusal's words up to its full stop; a page that adds more words after them ends them itself.
pub fn too_many_attempts(wait: Option<&dyn Display>) -> String {
    format!("Too many attempts. {}", wait::try_again(wait))
}

pub fn too_many_attempts_for(wait: Option<Wait>) -> String {
    match wait {
        Some(wait) => too_many_attempts(Some(&wait)),
        None => too_many_attempts(None),
    }
}

/// What the page script says, which every page carries once so the script holds no words of its own.
/// A `{wait}` or `{minutes}` stands for what the script learns from the server's answer.
pub fn words_json() -> String {
    let wait: &dyn Display = &"{wait}";
    let many = |advice: &str| format!("{}{advice}.", too_many_attempts(Some(wait)));
    let later = |advice: &str| format!("{}{advice}.", too_many_attempts(None));
    json!({
        "somethingWentWrong": SOMETHING_WENT_WRONG,
        "enterPassword": PASSWORD_MISSING,
        "enterCurrentPassword": CURRENT_PASSWORD_MISSING,
        "enterPasskeyName": PASSKEY_NAME_MISSING,
        "passwordNotRight": PASSWORD_NOT_RIGHT,
        "passwordTooShort": PASSWORD_TOO_SHORT,
        "passwordsDiffer": PASSWORDS_DIFFER,
        "deviceHasPasskey": DEVICE_HAS_PASSKEY,
        "tooManyIn": many(""),
        "tooManyInOrPasskey": many(PASSKEY_ADVICE),
        "tooManyLater": later(""),
        "tooManyLaterOrPasskey": later(PASSKEY_ADVICE),
        "oneMinute": wait::ONE_MINUTE,
        "manyMinutes": wait::many_minutes("{minutes}"),
    })
    .to_string()
}
