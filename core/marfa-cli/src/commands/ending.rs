//! Ending an app or a sign-in: `apps revoke` and `sign-ins end` preview, ask and send the same way.

use std::io::{BufRead, Write};

use clap::Args;
use serde_json::Value;

use crate::error::CliError;
use crate::output::{Printer, printable};
use crate::remote::{Remote, request::Request};

#[derive(Debug, Args)]
pub struct Flags {
    /// Show what would end and be deleted, and end nothing. It refuses as the command without it would.
    #[arg(long)]
    pub dry_run: bool,
    /// The value a dry run printed. Nothing ends if what it showed has changed since, or if --revoke-keys or --remove-data differs from the dry run.
    #[arg(long, value_name = "VALUE", conflicts_with = "dry_run")]
    pub confirm: Option<String>,
}

pub struct Ask<'a> {
    pub id: &'a str,
    pub revoke_keys: bool,
    pub remove_data: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Preview,
    Send(Option<String>),
    Ask,
    Refuse,
}

/// Deleting data for good is sent only on a confirm a person has seen, or on a yes at a terminal.
fn plan(remove_data: bool, flags: &Flags, at_terminal: bool) -> Plan {
    match (flags.dry_run, &flags.confirm, remove_data) {
        (true, _, _) => Plan::Preview,
        (false, Some(confirm), _) => Plan::Send(Some(confirm.clone())),
        (false, None, false) => Plan::Send(None),
        (false, None, true) if at_terminal => Plan::Ask,
        (false, None, true) => Plan::Refuse,
    }
}

pub(super) fn asked(question: &str) -> Result<bool, CliError> {
    let mut shown = crate::output::stderr();
    write!(shown, "{question} [y/N] ")?;
    shown.flush()?;
    agreed(std::io::stdin().lock())
}

fn agreed(mut answer: impl BufRead) -> Result<bool, CliError> {
    let mut line = String::new();
    answer.read_line(&mut line)?;
    Ok(matches!(line.trim().to_lowercase().as_str(), "y" | "yes"))
}

pub(super) fn at_terminal(out: &Printer) -> bool {
    use std::io::IsTerminal;
    !out.json && std::io::stdin().is_terminal() && crate::output::stdout_is_terminal()
}

pub struct Ending<'a> {
    pub remove_data: bool,
    pub flags: &'a Flags,
    pub command: &'a str,
}

/// The request for one call: a dry run reads and writes nothing, so it is marked as a reading.
pub fn built(request: Request, dry_run: bool, confirm: Option<&str>) -> Request {
    let request = request.query_flag("dry_run", dry_run);
    let request = match confirm {
        Some(confirm) => request.query("confirm", confirm),
        None => request,
    };
    if dry_run { request.reading() } else { request }
}

pub fn end(
    ending: &Ending<'_>,
    build: impl Fn(bool, Option<&str>) -> Request,
    remote: &Remote,
    out: &Printer,
    done: impl Fn(&Value) -> String,
) -> Result<(), CliError> {
    match plan(ending.remove_data, ending.flags, at_terminal(out)) {
        Plan::Preview => {
            let answer = remote.json(&build(true, None))?;
            out.report(&answer, preview_words)
        }
        Plan::Send(confirm) => {
            let answer = remote.json(&build(false, confirm.as_deref()))?;
            out.report(&answer, &done)
        }
        Plan::Ask => {
            let answer_shown = remote.json(&build(true, None))?;
            out.line(&shown(&answer_shown).join("\n"))?;
            if !asked("Delete this data for good?")? {
                return Err(CliError::Invalid("nothing ended".into()));
            }
            let confirm = text(&answer_shown, "confirm");
            let answer = remote.json(&build(false, Some(confirm)))?;
            out.report(&answer, &done)
        }
        Plan::Refuse => Err(CliError::Usage(format!(
            "`{}` with --remove-data deletes data for good, so it asks only at a terminal without --json, and otherwise ends nothing: run it with --dry-run to see what would end, then again with --confirm VALUE",
            ending.command
        ))),
    }
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn count(value: &Value, name: &str) -> usize {
    value
        .get(name)
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

fn ids<'a>(value: &'a Value, name: &str) -> Vec<&'a str> {
    value
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|hook| hook.get("id").and_then(Value::as_str))
        .collect()
}

pub(super) fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn shown(answer: &Value) -> Vec<String> {
    let mut lines = vec![headline(answer)];
    lines.extend(details(answer));
    lines
}

fn headline(answer: &Value) -> String {
    let sign_in = answer.get("sign_in").unwrap_or(&Value::Null);
    let named = format!(
        "{} ({})",
        printable(text(sign_in, "name")),
        printable(text(sign_in, "id"))
    );
    match text(answer, "kind") {
        "browser" => format!("would sign out the browser {named}"),
        "key" => format!("would revoke the key {named}"),
        _ => format!("would end the app {named}"),
    }
}

fn details(answer: &Value) -> Vec<String> {
    let mut lines = Vec::new();
    let hooks = count(answer, "webhooks");
    if hooks > 0 {
        lines.push(format!(
            "would delete {}, with the events not delivered yet",
            plural(hooks as u64, "webhook", "webhooks")
        ));
    }
    let own = ids(answer, "webhooks");
    let others = ids(answer, "webhooks_dropped")
        .into_iter()
        .filter(|id| !own.contains(id))
        .count();
    if others > 0 {
        lines.push(format!(
            "would also delete {} on the types it deletes",
            plural(others as u64, "webhook", "webhooks")
        ));
    }
    if let Some(keys) = answer.get("keys").and_then(Value::as_array) {
        lines.push(format!(
            "would revoke {}",
            plural(keys.len() as u64, "key it made", "keys it made")
        ));
    } else if let Some(kept) = answer.get("keys_kept").and_then(Value::as_u64)
        && kept > 0
    {
        lines.push(if kept == 1 {
            "1 key it made keeps working".to_string()
        } else {
            format!("{kept} keys it made keep working")
        });
    }
    for vendor in answer
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let items = vendor.get("items").and_then(Value::as_u64).unwrap_or(0);
        lines.push(format!(
            "would delete the data of {}: {} and {}, for good",
            printable(text(vendor, "vendor")),
            plural(items, "item", "items"),
            plural(count(vendor, "types") as u64, "type", "types")
        ));
    }
    let links: u64 = answer
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|vendor| vendor.get("links").and_then(Value::as_u64))
        .sum();
    match links {
        0 => {}
        1 => lines.push("1 link to another item is deleted".into()),
        many => lines.push(format!("{many} links to other items are deleted")),
    }
    if answer.get("ends_this_connection").and_then(Value::as_bool) == Some(true) {
        lines.push("this ends the connection making this request".into());
    }
    lines.extend(still_used(answer));
    lines
}

fn still_used(answer: &Value) -> Vec<String> {
    let list = |value: &Value, key: &str| value[key].as_array().cloned().unwrap_or_default();
    let mut lines = Vec::new();
    for vendor in list(answer, "data") {
        for user in list(&vendor, "still_used_by") {
            let signed_in = user["signed_in"].as_bool() == Some(true);
            let how = match (signed_in, user["keys"].as_u64().unwrap_or(0)) {
                (true, 0) => "signed in".to_string(),
                (true, 1) => "signed in, and 1 key it made".to_string(),
                (true, keys) => format!("signed in, and {keys} keys it made"),
                (false, 1) => "1 key it made".to_string(),
                (false, keys) => format!("{keys} keys it made"),
            };
            lines.push(format!(
                "{} was also used by {} ({how})",
                printable(text(&vendor, "vendor")),
                printable(text(&user, "name")),
            ));
        }
    }
    lines
}

/// The answer to a call that ended something, with each other sign-in that used the data it deleted.
pub fn with_still_used(done: String, answer: &Value) -> String {
    let mut lines = vec![done];
    lines.extend(still_used(answer));
    lines.join("\n")
}

fn preview_words(answer: &Value) -> String {
    let mut lines = shown(answer);
    let confirm = text(answer, "confirm");
    if !confirm.is_empty() {
        lines.push(format!(
            "to end only this, run it again with --confirm {}",
            printable(confirm)
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn flags(dry_run: bool, confirm: Option<&str>) -> Flags {
        Flags {
            dry_run,
            confirm: confirm.map(str::to_string),
        }
    }

    #[test]
    fn data_is_deleted_only_on_a_confirm_a_person_saw_or_a_yes_at_a_terminal() {
        assert_eq!(plan(true, &flags(true, None), false), Plan::Preview);
        assert_eq!(plan(false, &flags(true, None), true), Plan::Preview);
        assert_eq!(
            plan(true, &flags(false, Some("abc")), false),
            Plan::Send(Some("abc".into()))
        );
        assert_eq!(plan(false, &flags(false, None), false), Plan::Send(None));
        assert_eq!(plan(true, &flags(false, None), true), Plan::Ask);
        assert_eq!(plan(true, &flags(false, None), false), Plan::Refuse);
    }

    #[test]
    fn only_a_yes_agrees_and_an_empty_answer_or_end_of_input_does_not() {
        for yes in ["y\n", "YES\n", " yes \n"] {
            assert!(agreed(yes.as_bytes()).unwrap(), "{yes:?}");
        }
        for no in ["", "\n", "n\n", "no\n", "yep\n", "sure\n"] {
            assert!(!agreed(no.as_bytes()).unwrap(), "{no:?}");
        }
    }

    #[test]
    fn a_removal_names_each_other_user_of_the_data_it_removed() {
        let used = |name: &str, signed_in: bool, keys: u64| json!({ "client_id": name, "name": name, "signed_in": signed_in, "keys": keys });
        let answer = json!({ "ok": true, "data": [
            { "vendor": "app.acme", "still_used_by": [used("Desk", true, 0), used("Old", false, 2)] },
            { "vendor": "app.alone", "still_used_by": [] },
        ] });
        assert_eq!(
            with_still_used("done".to_string(), &answer),
            "done\napp.acme was also used by Desk (signed in)\n\
             app.acme was also used by Old (2 keys it made)"
        );
        assert_eq!(
            with_still_used("done".to_string(), &json!({ "ok": true })),
            "done"
        );
    }

    #[test]
    fn a_dry_run_is_a_reading_and_names_what_it_would_end_and_the_value_to_confirm_with() {
        let answer = json!({
            "kind": "app",
            "sign_in": { "id": "g1", "name": "Reader" },
            "webhooks": [{ "id": "w1" }],
            "webhooks_dropped": [{ "id": "w1" }, { "id": "w2" }],
            "keys_kept": 2,
            "data": [{
                "vendor": "app.acme",
                "types": [{ "type": "app.acme.a", "active": 1, "archived": 0, "trashed": 0 }],
                "items": 1,
                "links": 2,
                "still_used_by": [
                    { "client_id": "c2", "name": "Laptop", "signed_in": true, "keys": 1 }
                ],
            }],
            "ends_this_connection": false,
            "confirm": "abc123",
        });
        let said = preview_words(&answer);
        assert!(said.contains("would end the app Reader (g1)"), "{said}");
        assert!(said.contains("would delete 1 webhook"), "{said}");
        assert!(
            said.contains("would also delete 1 webhook on the types it deletes"),
            "{said}"
        );
        assert!(said.contains("2 keys it made keep working"), "{said}");
        assert!(
            said.contains("2 links to other items are deleted"),
            "{said}"
        );
        let one =
            preview_words(&json!({ "kind": "app", "data": [{ "vendor": "app.a", "links": 1 }] }));
        assert!(one.contains("1 link to another item is deleted"), "{one}");
        let none =
            preview_words(&json!({ "kind": "app", "data": [{ "vendor": "app.a", "links": 0 }] }));
        assert!(!none.contains("link"), "{none}");
        assert!(
            said.contains("would delete the data of app.acme: 1 item and 1 type, for good"),
            "{said}"
        );
        assert!(
            said.contains("app.acme was also used by Laptop (signed in, and 1 key it made)"),
            "{said}"
        );
        assert!(
            said.ends_with("to end only this, run it again with --confirm abc123"),
            "{said}"
        );
        let request = built(Request::delete(&["grants", "g1"]), true, None);
        assert!(!request.writes);
        assert_eq!(request.query, [("dry_run".to_string(), "true".to_string())]);
        let ending = built(Request::delete(&["grants", "g1"]), false, Some("abc123"));
        assert!(ending.writes);
        assert_eq!(
            ending.query,
            [("confirm".to_string(), "abc123".to_string())]
        );
    }
}
