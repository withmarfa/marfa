use std::io::{IsTerminal, Read};

use clap::{Args, Subcommand};
use serde_json::{Map, Value};

use super::BodySource;
use crate::error::CliError;
use crate::held_signals::HeldSignals;
use crate::macos_access;
use crate::output::Printer;
use crate::remote::Remote;
use crate::remote::request::Request;

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// The instance configuration: the name, enforcement levers and live
    /// settings. Needs `config.manage`.
    Get,
    /// Replace the instance configuration whole. A body that carries the
    /// `enforcement_revision` from `config get` is refused if it would change
    /// `enforcement` and `enforcement` has changed since. Needs
    /// `config.manage`.
    Replace(WriteArgs),
    /// Change only the settings the body names; `null` removes one. With
    /// `enforcement`, send the `enforcement_revision` from `config get`, so a
    /// change made since is refused rather than undone. Needs `config.manage`.
    Update(WriteArgs),
    /// Change one setting by name. The value is sent as the setting's own
    /// kind: a number, `true` or `false`, a comma-separated list or text. A
    /// secret setting never takes its value as an argument: it is read from
    /// standard input, or asked for with no echo at a terminal. After
    /// `backup_path`, it says whether macOS refuses the server the folder or
    /// may be asking about it, and at a terminal it waits up to two minutes for
    /// the folder to open. Needs `config.manage`.
    Set(SetArgs),
    /// Remove one setting's stored value, so it takes its default. Needs
    /// `config.manage`.
    Unset {
        /// The setting's key, as `config settings` lists it.
        name: String,
        /// Confirm a change to the sign-in address, which signs everyone out and
        /// can strand passkeys and apps. Without this the server answers what the
        /// change would do and writes nothing.
        #[arg(long)]
        confirm_address_change: bool,
    },
    /// Every stored setting with the value in force and where it comes
    /// from, and whether each setting only the environment sets is set.
    /// `--json` adds each stored setting's default and rule, and the rules
    /// across settings. Needs `config.manage` or `instance.read`.
    Settings,
    /// What changing the addresses would do, whether a write needs
    /// confirming, and whether a new sign-in address answers as this
    /// instance; nothing is written. Needs `config.manage`.
    CheckAddress(BodySource),
}

#[derive(Debug, Args)]
pub struct SetArgs {
    /// The setting's key, as `config settings` lists it.
    name: String,
    /// The new value. Leave it out for a secret setting.
    value: Option<String>,
    /// Confirm a change to the sign-in address, which signs everyone out and
    /// can strand passkeys and apps. Without this the server answers what the
    /// change would do and writes nothing.
    #[arg(long)]
    confirm_address_change: bool,
}

#[derive(Debug, Args)]
pub struct WriteArgs {
    #[command(flatten)]
    body: BodySource,
    /// Confirm a change to the sign-in address, which signs out every browser
    /// and app, and leaves passkeys made for the old address unusable until it
    /// moves back. It needs a sign-in from the last fifteen minutes, or the private
    /// local command (`--socket`). Without this the server answers what the
    /// change would do and writes nothing.
    #[arg(long)]
    confirm_address_change: bool,
    /// Move the sign-in address without first checking that it answers as
    /// this instance, for a host that answers only after the move. Only the
    /// private local command (`--socket`) may skip the check.
    #[arg(long)]
    skip_sign_in_address_check: bool,
}

impl WriteArgs {
    fn read(&self) -> Result<serde_json::Value, CliError> {
        let mut body = self.body.read()?;
        for (set, flag, field) in [
            (
                self.confirm_address_change,
                "--confirm-address-change",
                "confirm_sign_in_address_change",
            ),
            (
                self.skip_sign_in_address_check,
                "--skip-sign-in-address-check",
                "skip_sign_in_address_check",
            ),
        ] {
            if set {
                body.as_object_mut()
                    .ok_or_else(|| {
                        CliError::Invalid(format!("{flag} needs a JSON object as the body"))
                    })?
                    .insert(field.into(), true.into());
            }
        }
        Ok(body)
    }
}

pub fn get_request() -> Request {
    Request::get(&["config"])
}

pub fn replace_request(body: serde_json::Value) -> Request {
    Request::put(&["config"]).json(body)
}

pub fn update_request(body: serde_json::Value) -> Request {
    Request::patch(&["config"]).json(body)
}

pub fn settings_request() -> Request {
    Request::get(&["config", "settings"])
}

pub fn check_address_request(body: serde_json::Value) -> Request {
    Request::post(&["config", "address-check"]).json(body)
}

/// A secret typed at the terminal and not shown, or `None` for an empty answer. One of several lines ends with an empty line.
pub(crate) fn hidden_value(label: &str, multiline: bool) -> Result<Option<String>, CliError> {
    // `rpassword` hides what is typed only once it has printed its prompt, and shows it again between two lines. The signals are held so that Ctrl-C puts the terminal back before it ends the process.
    let signals = HeldSignals::hold();
    let _hidden = NoEcho::hold()?;
    let end = if multiline {
        ", ending with an empty line"
    } else {
        ""
    };
    let mut prompt = format!("{label} (hidden as you type{end}): ");
    let mut lines = Vec::new();
    loop {
        let line = rpassword::prompt_password(&prompt)?;
        let ended = line.is_empty();
        if !ended {
            lines.push(line);
        }
        if ended || !multiline || signals.arrived() {
            return Ok((!lines.is_empty()).then(|| lines.join("\n")));
        }
        prompt.clear();
    }
}

struct NoEcho(libc::termios);

impl NoEcho {
    fn hold() -> std::io::Result<NoEcho> {
        // SAFETY: `before` is written by `tcgetattr` before it is read.
        unsafe {
            let mut before: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut before) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let mut quiet = before;
            quiet.c_lflag &= !(libc::ECHO | libc::ICANON);
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &quiet) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(NoEcho(before))
        }
    }
}

impl Drop for NoEcho {
    fn drop(&mut self) {
        // SAFETY: the settings are those `tcgetattr` gave.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.0) };
    }
}

pub(crate) fn secret_value(name: &str) -> Result<String, CliError> {
    if std::io::stdin().is_terminal() {
        return Ok(rpassword::prompt_password(format!("Value for {name}: "))?);
    }
    let mut text = String::new();
    std::io::stdin().take(65_537).read_to_string(&mut text)?;
    if text.len() > 65_536 {
        return Err(CliError::Invalid("input exceeds 64 KiB".into()));
    }
    let value = text
        .strip_suffix('\n')
        .map(|text| text.strip_suffix('\r').unwrap_or(text))
        .unwrap_or(&text);
    if value.is_empty() {
        return Err(CliError::Usage(format!(
            "{name} is a secret: send its value on standard input"
        )));
    }
    Ok(value.to_string())
}

fn typed(name: &str, setting: &Value, text: &str) -> Result<Value, CliError> {
    let wrong = |wanted: &str| {
        CliError::Usage(format!(
            "{name} takes {wanted}, and {text:?} is not that; `marfa config settings --json` states its rule"
        ))
    };
    Ok(match setting.get("value") {
        Some(Value::Number(_)) => text
            .parse::<serde_json::Number>()
            .map(Value::Number)
            .map_err(|_| wrong("a number"))?,
        Some(Value::Bool(_)) => match text {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => return Err(wrong("`true` or `false`")),
        },
        Some(Value::Array(_)) => Value::Array(
            text.split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(|entry| Value::String(entry.to_string()))
                .collect(),
        ),
        _ => Value::String(text.to_string()),
    })
}

fn named<'a>(listing: &'a Value, name: &str) -> Result<&'a Value, CliError> {
    listing
        .get("data")
        .and_then(Value::as_array)
        .and_then(|settings| {
            settings
                .iter()
                .find(|setting| setting.get("key").and_then(Value::as_str) == Some(name))
        })
        .ok_or_else(|| {
            CliError::Usage(format!(
                "no stored setting is named {name}; `marfa config settings` lists them"
            ))
        })
}

fn one_setting(name: &str, value: Option<&str>, listing: &Value) -> Result<Value, CliError> {
    let setting = named(listing, name)?;
    let sent = if setting.get("secret").and_then(Value::as_bool) == Some(true) {
        if value.is_some() {
            return Err(CliError::Usage(format!(
                "{name} is a secret, so it takes no value as an argument, which a process list and a shell history keep; \
                 send it on standard input or run the command with no value to be asked"
            )));
        }
        Value::String(secret_value(name)?)
    } else {
        let value = value.ok_or_else(|| {
            CliError::Usage(format!(
                "give {name} a value, or use `marfa config unset {name}`"
            ))
        })?;
        typed(name, setting, value)?
    };
    Ok(Value::Object(Map::from_iter([(name.to_string(), sent)])))
}

fn with_confirmation(mut body: Value, confirmed: bool) -> Value {
    if confirmed && let Some(fields) = body.as_object_mut() {
        fields.insert("confirm_sign_in_address_change".into(), true.into());
    }
    body
}

pub fn run(command: ConfigCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    match &command {
        ConfigCommand::Get => out.value(&remote.json(&get_request())?),
        ConfigCommand::Replace(args) => {
            let (answer, removed) = write(remote, replace_request, args.read()?)?;
            updated(out, &answer, &removed)
        }
        ConfigCommand::Update(args) => {
            let (answer, removed) = write(remote, update_request, args.read()?)?;
            updated(out, &answer, &removed)
        }
        ConfigCommand::Set(args) => {
            let listing = remote.json(&settings_request())?;
            let body = one_setting(&args.name, args.value.as_deref(), &listing)?;
            let body = with_confirmation(body, args.confirm_address_change);
            let answer = remote.json(&update_request(body.clone()))?;
            let removed = removed_secrets(&listed_as_set(&listing), &answer, &body);
            out.report(&answer, |_| {
                with_lines(format!("set {}", args.name), &removed)
            })?;
            if args.name == "backup_path" {
                macos_access::tell(out.json, || macos_access::backup_folder(remote));
            }
            Ok(())
        }
        ConfigCommand::Unset {
            name,
            confirm_address_change,
        } => {
            let body = Value::Object(Map::from_iter([(name.clone(), Value::Null)]));
            let body = with_confirmation(body, *confirm_address_change);
            let (answer, removed) = write(remote, update_request, body)?;
            out.report(&answer, |_| with_lines(format!("unset {name}"), &removed))
        }
        ConfigCommand::Settings => out.value(&remote.json(&settings_request())?),
        ConfigCommand::CheckAddress(body) => {
            out.value(&remote.json(&check_address_request(body.read()?))?)
        }
    }
}

fn write(
    remote: &Remote,
    request: fn(Value) -> Request,
    body: Value,
) -> Result<(Value, Vec<String>), CliError> {
    let before = remote.json(&get_request())?;
    let answer = remote.json(&request(body.clone()))?;
    let removed = removed_secrets(&secrets_set(&before), &answer, &body);
    Ok((answer, removed))
}

fn secrets_set(config: &Value) -> Vec<&str> {
    config
        .get("secrets_set")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn listed_as_set(listing: &Value) -> Vec<&str> {
    listing
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|setting| setting.get("set").and_then(Value::as_bool) == Some(true))
        .filter_map(|setting| setting.get("key").and_then(Value::as_str))
        .collect()
}

// A secret the body names is one the caller asked to set or remove.
fn removed_secrets(before: &[&str], answer: &Value, body: &Value) -> Vec<String> {
    let after = secrets_set(answer);
    before
        .iter()
        .filter(|name| !after.contains(name) && body.get(**name).is_none())
        .map(|name| {
            format!("this write removed {name}; set it again with `marfa config set {name}`")
        })
        .collect()
}

fn updated(out: &Printer, answer: &Value, removed: &[String]) -> Result<(), CliError> {
    out.report(answer, |answer| {
        let done = with_lines("updated the instance configuration".to_string(), removed);
        with_writerless(done, answer)
    })
}

fn with_lines(mut done: String, lines: &[String]) -> String {
    for line in lines {
        done.push('\n');
        done.push_str(line);
    }
    done
}

fn with_writerless(done: String, answer: &Value) -> String {
    match writerless(answer) {
        Some(note) => format!("{done}\n{note}"),
        None => done,
    }
}

pub fn writerless(answer: &Value) -> Option<String> {
    let types: Vec<&str> = answer
        .get("types_without_writer")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    (!types.is_empty()).then(|| {
        format!(
            "No key or app may create items of these types under a source the allow-list names: {}",
            types.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn listing() -> Value {
        json!({"data": [
            {"key": "max_request_bytes", "value": 1048576, "secret": false},
            {"key": "otel_sample_ratio", "value": 0.05, "secret": false},
            {"key": "reporting", "value": false, "secret": false},
            {"key": "allowed_hosts", "value": [], "secret": false},
            {"key": "notice", "value": null, "secret": false},
            {"key": "backup_secret", "value": null, "secret": true},
        ]})
    }

    fn body(name: &str, value: Option<&str>) -> Result<Value, CliError> {
        one_setting(name, value, &listing())
    }

    #[test]
    fn a_value_is_sent_as_the_kind_the_setting_holds() {
        assert_eq!(
            body("max_request_bytes", Some("2048")).unwrap(),
            json!({"max_request_bytes": 2048})
        );
        for (text, sent) in [
            ("0.5", json!(0.5)),
            ("0.50", json!(0.5)),
            ("1e-1", json!(0.1)),
            ("1", json!(1)),
            ("1.5", json!(1.5)),
        ] {
            assert_eq!(
                body("otel_sample_ratio", Some(text)).unwrap(),
                json!({ "otel_sample_ratio": sent }),
                "{text}"
            );
        }
        assert_eq!(
            body("max_request_bytes", Some("1.5")).unwrap(),
            json!({"max_request_bytes": 1.5})
        );
        assert_eq!(
            body("max_request_bytes", Some("1e3")).unwrap(),
            json!({"max_request_bytes": 1000.0})
        );
        assert_eq!(
            body("max_request_bytes", Some("18446744073709551615"))
                .unwrap()
                .to_string(),
            r#"{"max_request_bytes":18446744073709551615}"#
        );
        assert_eq!(
            body("reporting", Some("true")).unwrap(),
            json!({"reporting": true})
        );
        assert_eq!(
            body("allowed_hosts", Some("a.example, b.example,")).unwrap(),
            json!({"allowed_hosts": ["a.example", "b.example"]})
        );
        assert_eq!(
            body("allowed_hosts", Some("")).unwrap(),
            json!({"allowed_hosts": []})
        );
        assert_eq!(
            body("notice", Some("true")).unwrap(),
            json!({"notice": "true"})
        );
        assert_eq!(
            body("notice", Some("[1, 2]")).unwrap(),
            json!({"notice": "[1, 2]"})
        );
    }

    #[test]
    fn a_value_of_another_kind_is_refused_before_anything_is_sent() {
        for (name, value) in [
            ("max_request_bytes", "many"),
            ("otel_sample_ratio", "half"),
            ("otel_sample_ratio", ".5"),
            ("otel_sample_ratio", "NaN"),
            ("otel_sample_ratio", "inf"),
            ("otel_sample_ratio", "0x1"),
            ("otel_sample_ratio", "0.5 0.6"),
            ("otel_sample_ratio", ""),
            ("reporting", "yes"),
            ("reporting", "1"),
        ] {
            assert!(
                matches!(body(name, Some(value)), Err(CliError::Usage(_))),
                "{name} {value}"
            );
        }
        assert!(matches!(
            body("otel_sample_ratio", Some("half")),
            Err(CliError::Usage(message)) if message.starts_with("otel_sample_ratio takes a number,")
        ));
    }

    #[test]
    fn a_secret_given_as_an_argument_is_refused_and_a_plain_setting_needs_its_value() {
        let refused = body("backup_secret", Some("hunter2")).unwrap_err();
        let CliError::Usage(message) = refused else {
            panic!("{refused:?}");
        };
        assert!(
            message.contains("takes no value as an argument"),
            "{message}"
        );
        assert!(!message.contains("hunter2"), "{message}");
        assert!(matches!(
            body("notice", None),
            Err(CliError::Usage(message)) if message.contains("config unset notice")
        ));
    }

    #[test]
    fn a_name_the_server_does_not_list_is_refused() {
        assert!(matches!(
            body("no_such_setting", Some("1")),
            Err(CliError::Usage(message)) if message.contains("no_such_setting")
        ));
    }

    #[test]
    fn a_write_answered_with_types_nothing_may_write_names_them() {
        let done = || "updated".to_string();
        assert_eq!(with_writerless(done(), &json!({})), "updated");
        let answer = json!({"types_without_writer": ["core.note", "core.task"]});
        assert!(with_writerless(done(), &answer).ends_with(": core.note, core.task"));
    }

    #[test]
    fn the_address_confirmation_is_added_only_when_given() {
        let held = json!({"sign_in_address": "https://marfa.example"});
        assert_eq!(with_confirmation(held.clone(), false), held);
        assert_eq!(
            with_confirmation(held, true),
            json!({"sign_in_address": "https://marfa.example", "confirm_sign_in_address_change": true})
        );
    }
}
