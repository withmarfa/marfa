use serde_json::Value;

use crate::error::CliError;
use crate::hint::{positional, server_words, shell_word};
use crate::macos_access::{self, Kept};
use crate::output::{Printer, printable};
use crate::remote::Remote;
use crate::remote::request::Request;

pub fn request() -> Request {
    Request::get(&["attention"])
}

pub fn run(remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let mut answer = remote.json(&request())?;
    let here = macos_access::kept_from_the_watch();
    let server = server_words(std::env::args_os());
    let text = describe_all(&answer, &here, &server);
    if let Some(answer) = answer.as_object_mut() {
        answer.insert("this_machine".into(), serde_json::to_value(&here)?);
    }
    out.report(&answer, |_| text)
}

fn text<'a>(concern: &'a Value, field: &str) -> &'a str {
    concern
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn describe_all(answer: &Value, here: &[Kept], server: &str) -> String {
    if here.is_empty() {
        return describe(answer, server);
    }
    let asked = match answer["data"].as_array() {
        Some(data) if !data.is_empty() => describe(answer, server),
        _ => "nothing on the server needs attention".to_string(),
    };
    let here = here
        .iter()
        .map(|kept| {
            format!(
                "folder  {}\n  {}\n  {}",
                kept.title,
                printable(&kept.description),
                printable(&kept.dir)
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("{asked}\n\non this machine, from its folder watch:\n\n{here}")
}

const FOLDER: &str = "backup_path";
const STORE: &str = "object_store_";
const STORE_SECRET: &str = "object_store_secret_access_key";
const STORE_PLACE: [&str; 2] = ["object_store_bucket", "object_store_endpoint"];

// Only the secret has an order: changing the bucket or the address removes it.
fn order(keys: &[&str]) -> &'static str {
    let moves = |key: &&str| STORE_PLACE.contains(key);
    if keys.contains(&STORE_SECRET) && keys.iter().any(moves) {
        ", in this order"
    } else {
        ""
    }
}

// The commands that act on a concern, each reaching the server that `server` names.
fn steps(concern: &Value, server: &str) -> Vec<String> {
    let (kind, reference) = (text(concern, "kind"), text(concern, "reference"));
    let run = |command: String| format!("`marfa{server} {command}`");
    let set = |key: &str| {
        let value = if kind == "setting" || key == STORE_SECRET {
            ""
        } else {
            " <value>"
        };
        run(format!("config set {}{value}", positional(key)))
    };
    let settings: Vec<&str> = concern
        .get("settings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let (store, others): (Vec<&str>, Vec<&str>) =
        settings.iter().partition(|key| key.starts_with(STORE));
    let in_order = |label: &str, keys: &[&str]| match keys {
        [one] => vec![format!("{label}: {}", set(one))],
        several => std::iter::once(format!("{label}{}:", order(several)))
            .chain(several.iter().map(|key| format!("  {}", set(key))))
            .collect(),
    };
    let mut steps = Vec::new();
    if !store.is_empty() && others == [FOLDER] {
        steps.extend(in_order("For a folder", &others));
        steps.extend(in_order("For an object store", &store));
    } else if !settings.is_empty() {
        steps.extend(in_order("To change it", &settings));
    }
    match (kind, reference) {
        ("backup", "turned_off" | "run" | "parts_damaged") => {
            steps.push(format!(
                "To take a backup now: {}",
                run("backups run".into())
            ));
        }
        ("backup", "store") if text(concern, "title") == "The backup folder is not there" => {
            steps.push(format!(
                "If its disk was replaced: {}",
                run("backups folder adopt".into())
            ));
        }
        ("clock", _) => steps.push(format!(
            "If the clock is right: {}",
            run("housekeeping confirm-clock".into())
        )),
        ("connector", plugin) if !is_registration(plugin) => {
            steps.push("On that machine: `marfa-connector-host status`".into());
            steps.push(format!(
                "To choose another host: {}",
                run(format!(
                    "plugins assign --host <host> {}",
                    positional(plugin)
                ))
            ));
        }
        ("setting", _) if settings.is_empty() => {
            steps.extend(secret_step(reference).map(|step| format!("To do it: {}", run(step))));
        }
        _ => {}
    }
    steps
}

// A connector that never started has no registration, so its concern names its plugin.
fn is_registration(reference: &str) -> bool {
    reference.len() == 36 && reference.split('-').count() == 5
}

fn secret_step(reference: &str) -> Option<String> {
    let parts: Vec<&str> = reference.split('/').collect();
    match parts[..] {
        [plugin, "connector", "sign-in"] => Some(format!("plugins sign-in {}", positional(plugin))),
        ["webhooks", id, "secret"] => Some(format!("webhooks replace-secret {}", positional(id))),
        [plugin, name] => Some(format!(
            "plugins secret {} {}",
            positional(plugin),
            shell_word(name)
        )),
        _ => None,
    }
}

fn describe(answer: &Value, server: &str) -> String {
    let concerns = answer
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if concerns.is_empty() {
        return "nothing needs attention".to_string();
    }
    concerns
        .iter()
        .map(|concern| {
            let steps: String = steps(concern, server)
                .iter()
                .map(|step| format!("\n  {}", printable(step)))
                .collect();
            format!(
                "{}  {}\n  {}{steps}\n  {}",
                printable(text(concern, "kind")),
                printable(text(concern, "title")),
                printable(text(concern, "description")),
                printable(text(concern, "reference")),
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_empty_list_says_so_and_a_concern_takes_three_lines() {
        assert_eq!(
            describe(&json!({ "data": [] }), ""),
            "nothing needs attention"
        );
        let answer = json!({ "data": [
            { "kind": "key", "reference": "k1", "title": "Backup expires soon", "description": "It expires soon." },
            { "kind": "job", "reference": "audit-cleanup", "title": "audit-cleanup failed", "description": "The last run failed." },
        ] });
        assert_eq!(
            describe(&answer, ""),
            "key  Backup expires soon\n  It expires soon.\n  k1\n\n\
             job  audit-cleanup failed\n  The last run failed.\n  audit-cleanup"
        );
    }

    #[test]
    fn a_folder_macos_keeps_from_this_machines_watch_stands_apart_from_the_servers_answer() {
        let kept = Kept {
            dir: "/Volumes/Disk/Notes".into(),
            reason: "macos_refused".into(),
            title: "macOS does not let Marfa use a folder",
            description: "Turn it on.".into(),
        };
        let nothing = json!({ "data": [] });
        assert_eq!(describe_all(&nothing, &[], ""), "nothing needs attention");
        assert_eq!(
            describe_all(&nothing, std::slice::from_ref(&kept), ""),
            "nothing on the server needs attention\n\n\
             on this machine, from its folder watch:\n\n\
             folder  macOS does not let Marfa use a folder\n  Turn it on.\n  /Volumes/Disk/Notes"
        );
    }

    #[test]
    fn a_concern_names_the_command_that_acts_on_it_and_the_server_it_reaches() {
        for (concern, wanted) in [
            (
                json!({ "kind": "backup", "reference": "no_backup_destination", "settings": [
                    "backup_path", "object_store_bucket", "object_store_secret_access_key",
                ] }),
                &[
                    "For a folder: `marfa --url http://h config set backup_path <value>`",
                    "For an object store, in this order:",
                    "  `marfa --url http://h config set object_store_bucket <value>`",
                    "  `marfa --url http://h config set object_store_secret_access_key`",
                ][..],
            ),
            (
                json!({ "kind": "backup", "reference": "turned_off", "settings": ["backup_interval_seconds"] }),
                &[
                    "To change it: `marfa --url http://h config set backup_interval_seconds <value>`",
                    "To take a backup now: `marfa --url http://h backups run`",
                ],
            ),
            (
                json!({ "kind": "setting", "reference": "heartbeat_url", "settings": ["heartbeat_url"] }),
                &["To change it: `marfa --url http://h config set heartbeat_url`"],
            ),
            (
                json!({ "kind": "health", "reference": "backups", "settings": [
                    "allow_private_addresses", "object_store_access_key_id",
                ] }),
                &[
                    "To change it:",
                    "  `marfa --url http://h config set allow_private_addresses <value>`",
                    "  `marfa --url http://h config set object_store_access_key_id <value>`",
                ],
            ),
            (
                json!({ "kind": "setting", "reference": "webhooks/w1/secret" }),
                &["To do it: `marfa --url http://h webhooks replace-secret w1`"],
            ),
            (
                json!({ "kind": "setting", "reference": "crm/connector/sign-in" }),
                &["To do it: `marfa --url http://h plugins sign-in crm`"],
            ),
            (
                json!({ "kind": "setting", "reference": "crm/token" }),
                &["To do it: `marfa --url http://h plugins secret crm token`"],
            ),
            (
                json!({ "kind": "clock", "reference": "clock_ahead" }),
                &["If the clock is right: `marfa --url http://h housekeeping confirm-clock`"],
            ),
            (
                json!({ "kind": "connector", "reference": "crm" }),
                &[
                    "On that machine: `marfa-connector-host status`",
                    "To choose another host: `marfa --url http://h plugins assign --host <host> crm`",
                ],
            ),
            (
                json!({ "kind": "connector", "reference": "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b" }),
                &[],
            ),
            // A server that knows no `settings`, and a concern with no command.
            (
                json!({ "kind": "setting", "reference": "heartbeat_url" }),
                &[],
            ),
            (json!({ "kind": "backup", "reference": "incomplete" }), &[]),
            (
                json!({ "kind": "health", "reference": "disk", "settings": 7 }),
                &[],
            ),
        ] {
            assert_eq!(steps(&concern, " --url http://h"), wanted, "{concern}");
        }
    }

    #[test]
    fn a_title_that_would_move_the_cursor_is_escaped() {
        let answer = json!({ "data": [
            { "kind": "connector", "reference": "c", "title": "x\u{1b}[2K", "description": "d" },
        ] });
        assert!(!describe(&answer, "").contains('\u{1b}'));
    }
}
