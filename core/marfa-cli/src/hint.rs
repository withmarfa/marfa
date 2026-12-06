//! Hints follow a refusal's own words on stderr; `--json` carries the code, status and details instead, so a hint is never part of it.

use std::ffi::OsString;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use marfa_core::CoreError;

use crate::error::CliError;
use crate::remote::{Named, Remote};
use crate::server::PrivateCommand;

static PROPS_AS_TEXT: AtomicBool = AtomicBool::new(false);

pub fn props_sent_as_text() {
    PROPS_AS_TEXT.store(true, Ordering::Relaxed);
}

pub struct Aim {
    command: String,
    args: Vec<OsString>,
    named: Named,
}

impl Aim {
    pub fn new(command: &str, args: Vec<OsString>, named: Named) -> Self {
        Self {
            command: command.to_string(),
            args,
            named,
        }
    }
}

pub fn for_error(error: &CliError, aim: &Aim) -> Option<String> {
    match error {
        CliError::Core(CoreError::ConnectionRefused { origin }) => Some(not_listening(origin)),
        CliError::Refused {
            status: 403, code, ..
        } if code == "app_sign_in_required" => Some(needs_person(aim)),
        CliError::Refused {
            status: 401, code, ..
        } if code == "insufficient_user_authentication" => Some(
            "This needs a sign-in from the last fifteen minutes. Run `marfa login --fresh-sign-in`, sign in again in the browser, then repeat the command within fifteen minutes; or run it on the server's private local command (`--socket`)."
                .into(),
        ),
        CliError::Refused {
            status: 409, code, ..
        } if code == "sign_in_address_check_failed" => Some(check_failed(aim)),
        CliError::Refused {
            status: 409,
            code,
            details,
            ..
        } if code == "sign_in_address_change_unconfirmed" => {
            Some(confirm_address(aim, details.as_deref()))
        }
        CliError::Refused {
            status: 409, code, ..
        } if code == "confirmation_stale"
            && matches!(aim.command.as_str(), "marfa apps revoke" | "marfa sign-ins end") =>
        {
            Some(
                "Nothing ended: what the dry run showed has changed. Run it again with --dry-run to see what would end now, then confirm with the new value."
                    .into(),
            )
        }
        CliError::Refused {
            status: 400, code, ..
        } if code == "invalid_properties" && PROPS_AS_TEXT.load(Ordering::Relaxed) => Some(
            "--prop sends text where the type's fields cannot be read. For a number, a boolean, an object or a list, use --properties '{\"field\": value}'."
                .into(),
        ),
        _ => None,
    }
}

fn not_listening(origin: &str) -> String {
    let on_this_machine =
        url::Url::parse(origin).is_ok_and(|url| marfa_telemetry::host::is_loopback(&url));
    if on_this_machine {
        match crate::server::serving(origin) {
            Some(install) => format!(
                "Nothing is listening at that address. Is the server running? The install in {} serves it: `{}` shows it, and `{}` starts it.",
                install.dir().display(),
                install.command("status"),
                install.command("start")
            ),
            None => "Is the server running? Nothing is listening at that address, and no install in the default folder, or run by a service on this machine, serves it. For an install in another folder, `marfa server status --dir <folder>` shows it; otherwise, check the address.".into(),
        }
    } else {
        "Nothing answered at that address. Check the address and this machine's network.".into()
    }
}

fn needs_person(aim: &Aim) -> String {
    let install = Remote::url_named(&aim.named)
        .ok()
        .and_then(|origin| crate::server::serving(&origin));
    let private = install.as_ref().and_then(crate::server::Serving::private);
    let cannot = "A key cannot do this: a person does it from an app they signed in to within the last fifteen minutes, or on the server's private local command";
    if let Some(prefix) = private.as_ref().and_then(PrivateCommand::prefix) {
        let mut text = format!(
            "{cannot}, which this machine can run:\n  {prefix} {}",
            same_command(&aim.args)
        );
        if [
            "MARFA_API_URL",
            "MARFA_API_KEY",
            crate::profiles::ENVIRONMENT,
        ]
        .iter()
        .any(|name| std::env::var(name).is_ok_and(|value| !value.is_empty()))
        {
            text.push_str(
                "\n(--socket cannot be combined with MARFA_API_URL, MARFA_API_KEY or MARFA_PROFILE: unset them for that command.)",
            );
        }
        text
    } else if let Some(words) = private.as_ref().and_then(PrivateCommand::container_words) {
        format!("{cannot}. On this machine, {words}.")
    } else if let Some(install) = &install {
        format!(
            "{cannot}. The install in {} serves this address, but its socket is not there: `{}` starts it.",
            install.dir().display(),
            install.command("start")
        )
    } else {
        format!(
            "{cannot}, which runs on the server's own machine, as `marfa --socket <path>` followed by this command. No install in the default folder, or run by a service on this machine, serves this address; one on the server's machine keeps its socket under its install folder, in data/control/marfa.sock."
        )
    }
}

fn check_failed(aim: &Aim) -> String {
    let mut text = String::from(
        "Nothing was changed. Check the address, and that it reaches this server. For a host that answers only once the address has moved, run `config update` or `config replace` on the server's private local command (`--socket`) with `--skip-sign-in-address-check`.",
    );
    if aim.command == "marfa cloud unlink" {
        text.push_str(
            " That leaves the link in place, so run `marfa cloud unlink` again once the address has moved.",
        );
    }
    text
}

fn confirm_address(aim: &Aim, details: Option<&Value>) -> String {
    let sentences: Vec<&str> = details
        .and_then(|details| details.get("consequences"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|consequence| consequence.get("sentence").and_then(Value::as_str))
        .collect();
    let mut text = String::from(if sentences.is_empty() {
        "Nothing was changed. The server holds the change until it is confirmed."
    } else {
        "Nothing was changed. Making the change:"
    });
    for sentence in sentences {
        text.push_str(&format!("\n  - {}", crate::output::printable(sentence)));
    }
    if matches!(
        aim.command.as_str(),
        "marfa config set" | "marfa config unset" | "marfa config update" | "marfa config replace"
    ) {
        text.push_str("\nRun it again with --confirm-address-change to make the change.");
    } else if aim.command == "marfa cloud link" {
        text.push_str(
            "\nRun it again with --confirm-address-change to move the sign-in address, or with --keep-sign-in-address to link without moving it.",
        );
    } else if aim.command == "marfa cloud unlink" {
        text.push_str(
            "\nRun it again with --confirm-address-change to put the sign-in address back and unlink.",
        );
    } else {
        text.push_str(
            "\nSend `confirm_sign_in_address_change` set to true with the change to make it.",
        );
    }
    text
}

/// Leaves out the arguments that name a server, which `--socket` replaces.
fn same_command(args: &[OsString]) -> String {
    let mut kept = Vec::new();
    let mut words = args.iter().skip(1);
    while let Some(word) = words.next() {
        let word = word.to_string_lossy();
        if matches!(word.as_ref(), "--url" | "--key" | "--profile") {
            words.next();
        } else if ["--url=", "--key=", "--profile="]
            .iter()
            .any(|flag| word.starts_with(flag))
        {
        } else {
            kept.push(shell_word(&word));
        }
    }
    kept.join(" ")
}

pub(crate) fn shell_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &[&str]) -> Vec<OsString> {
        line.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_command_is_repeated_without_the_server_it_named_and_quoted() {
        let line = words(&[
            "marfa",
            "--url",
            "http://localhost:8600",
            "items",
            "--profile=work",
            "bin",
            "list",
            "--query",
            "it's here",
        ]);
        assert_eq!(
            same_command(&line),
            "items bin list --query 'it'\\''s here'"
        );
    }

    #[test]
    fn a_refused_connection_to_another_machine_names_no_install() {
        let there = not_listening("https://marfa.example.com");
        assert!(!there.contains("marfa server"), "{there}");
        assert!(there.contains("address"), "{there}");
    }
}
