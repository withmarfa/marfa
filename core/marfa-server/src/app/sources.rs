use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, OnceLock};

use marfa_rules::number;
use marfa_rules::plugin_connector::RESERVED_SOURCE_PREFIXES;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value, json};

use super::App;
use super::access::Caller;
use super::answers::{Firsts, Sliced, sliced};
use super::items::{Reader, reading};
use super::keys;
use super::oauth::grants;
use super::query;
use super::refusal::{Code, Refusal, Result};

const MAX_LENGTH: usize = 200;
const RESTORED: &str = "restored:";
const ICON_SETS: [(&str, &str); 2] = [
    (
        "lucide",
        include_str!("../../../marfa-rules/icons/icon-set-lucide.json"),
    ),
    (
        "simple-icons",
        include_str!("../../../marfa-rules/icons/icon-set-simple-icons.json"),
    ),
];

pub const FIELDS: [&str; 2] = ["name", "mark"];

/// `import:<type>/<name>`: no credential holds it; a key or app writing `<type>` may name it.
const IMPORT: &str = "import:";
const IMPORT_NAME_MAX: usize = 64;
pub const CONNECTOR_HOST: &str = "connector-host:";

pub fn reserved(source: &str) -> bool {
    let lowered = source.to_ascii_lowercase();
    RESERVED_SOURCE_PREFIXES
        .iter()
        .any(|prefix| lowered.starts_with(prefix))
}

/// Names the `import:` prefix in any case, so the grammar judges it.
pub fn names_import(source: &str) -> bool {
    source
        .get(..IMPORT.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(IMPORT))
}

pub fn import_type(source: &str) -> Option<&str> {
    let (type_id, name) = source.strip_prefix(IMPORT)?.split_once('/')?;
    let named = (1..=IMPORT_NAME_MAX).contains(&name.len())
        && name.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        });
    (named && marfa_rules::grammar::type_id(type_id).unwrap_or(false)).then_some(type_id)
}

pub fn check_import(source: &str, type_id: &str) -> Result<()> {
    if !names_import(source) {
        return Ok(());
    }
    match import_type(source) {
        Some(bound) if bound == type_id => Ok(()),
        Some(bound) => Err(source_invalid(format!(
            "This import source is for {bound} items, not {type_id}."
        ))),
        None => Err(source_invalid(
            "An import source is import: followed by a type identifier, a slash, and a name of 1 to 64 lowercase letters, digits, dots, underscores or hyphens.".to_string(),
        )),
    }
}

fn source_invalid(message: String) -> Refusal {
    let errors = json!([{ "path": "/source", "message": message }]);
    Refusal::validation(message)
        .with_detail("field", "source")
        .with_detail("errors", errors)
}

pub fn import_held(tx: &Transaction<'_>, source: &str, at: &str) -> Result<bool> {
    Ok(keys::oldest_holding(tx, source, at)?.is_some()
        || super::connector_hosts::plugin_holding(tx, source)?.is_some()
        || super::connectors::registered_for(tx, source)?
        || super::connectors::source_held(tx, source)?)
}

pub fn length(text: &str) -> usize {
    text.chars().count()
}

/// A dot segment, which a client folds out of the path `/sources/{source}`.
pub fn is_dot_segment(code: &str) -> bool {
    code == "." || code == ".."
}

pub fn check_code(code: &str) -> Result<()> {
    let short = |text: &str| length(text) <= MAX_LENGTH;
    if !code.is_empty()
        && !is_dot_segment(code)
        && code.trim() == code
        && (short(code) || code.strip_prefix(RESTORED).is_some_and(short))
    {
        Ok(())
    } else {
        Err(Refusal::validation("source is not a source code."))
    }
}

pub(crate) fn hidden(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

fn icons() -> &'static HashSet<String> {
    static ICONS: OnceLock<HashSet<String>> = OnceLock::new();
    ICONS.get_or_init(|| {
        let mut icons = HashSet::new();
        for (set, text) in ICON_SETS {
            let listed: Value = serde_json::from_str(text).unwrap_or_default();
            let names = listed["icons"].as_array().map_or(&[][..], Vec::as_slice);
            icons.extend(
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|name| format!("{set}:{name}")),
            );
        }
        icons
    })
}

#[derive(Debug)]
pub struct Change {
    name: Option<Option<String>>,
    mark: Option<Option<String>>,
    fields: Vec<String>,
}

fn name(value: &Value) -> Result<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    let refused = || Refusal::validation("name must be text of 1 to 200 characters to show.");
    let trimmed = value.as_str().ok_or_else(refused)?.trim();
    if trimmed.is_empty() || length(trimmed) > MAX_LENGTH || trimmed.chars().any(hidden) {
        return Err(refused());
    }
    Ok(Some(trimmed.to_string()))
}

fn mark(value: &Value) -> Result<Option<String>> {
    match value {
        Value::Null => Ok(None),
        Value::String(icon) if icons().contains(icon) => Ok(Some(icon.clone())),
        _ => Err(Refusal::new(
            Code::InvalidSchema,
            "mark must be an icon ID from the pinned sets.",
        )
        .with_detail(
            "errors",
            json!([{ "path": "/mark", "message": "Not an icon ID from the pinned sets." }]),
        )),
    }
}

impl Change {
    pub fn from_body(body: &Map<String, Value>) -> Result<Change> {
        Ok(Change {
            name: body.get("name").map(name).transpose()?,
            mark: body.get("mark").map(mark).transpose()?,
            fields: body.keys().cloned().collect(),
        })
    }
}

type Set = (Option<String>, Option<String>);

fn set_on(tx: &Transaction<'_>, code: &str) -> Result<Set> {
    Ok(tx
        .query_row(
            "SELECT name, mark FROM source_names WHERE source = ?1",
            [code],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .unwrap_or_default())
}

fn describe(tx: &Transaction<'_>, code: &str, at: &str) -> Result<Value> {
    let (name, mark) = set_on(tx, code)?;
    let label = keys::live_label_of_source(tx, code, at)?;
    let (name, name_from) = match (name, grants::name_of_source(tx, code)?, label) {
        (Some(name), _, _) => (name, "set"),
        (None, Some(app), _) => (app, "app"),
        (None, None, Some(label)) => (label, "key"),
        (None, None, None) => (code.to_string(), "code"),
    };
    let mut out = Map::new();
    out.insert("source".into(), code.into());
    out.insert("name".into(), name.into());
    out.insert("name_from".into(), name_from.into());
    if let Some(mark) = mark {
        out.insert("mark".into(), mark.into());
    }
    Ok(Value::Object(out))
}

fn held(tx: &Transaction<'_>, at: &str) -> Result<Vec<String>> {
    let mut codes: BTreeSet<String> = tx
        .prepare("SELECT source FROM source_names")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    codes.extend(keys::live_sources(tx, at)?);
    let mut codes: Vec<String> = codes.into_iter().collect();
    let apps = grants::all_of_owner(tx)?;
    codes.extend(
        apps.iter()
            .map(|consent| grants::source_of(&consent.client_id)),
    );
    Ok(codes)
}

/// The sources after `after` that the caller sees, as many as a page holds, each with its record.
/// Those left out are counted only where `counted`.
fn seen(read: &Reader<'_, '_>, after: &str, counted: bool) -> Result<Firsts<String>> {
    let named: BTreeSet<String> = held(read.tx, &read.at)?
        .into_iter()
        .filter(|code| code.as_str() > after && read.caller.sees_source(code))
        .collect();
    let print = |code: &String| Ok(number::json(&describe(read.tx, code, &read.at)?));
    let mut first = Firsts::new(usize::MAX);
    query::carried(read, after, |code| {
        Ok(named.contains(&code) || first.offer(code, print)? || counted)
    })?;
    for code in named {
        first.offer(code, print)?;
    }
    Ok(first)
}

/// The first sources the caller sees, and how many more there are.
pub async fn first(app: &App, caller: &Caller) -> Result<(Vec<Value>, usize)> {
    reading(app, caller, |read| {
        let first = seen(read, "", true)?;
        let left_out = first.left_out;
        let described = |(code, _): (String, _)| describe(read.tx, &code, &read.at);
        let sources = first.in_order().into_iter().map(described);
        Ok((sources.collect::<Result<_>>()?, left_out))
    })
    .await
}

pub async fn list(app: &Arc<App>, caller: &Caller) -> Result<Sliced> {
    let mut after: Option<String> = None;
    sliced(app, caller, move |read, slice| {
        let first = seen(read, after.as_deref().unwrap_or_default(), false)?;
        let more = first.left_out > 0;
        if slice.is_first {
            slice.text.push_str("{\"data\":[");
        }
        for (code, text) in first.in_order() {
            slice.record(usize::from(after.is_some()), &text);
            after = Some(code);
        }
        if !more {
            slice.text.push_str("],\"next_cursor\":null}");
        }
        Ok(!more)
    })
    .await
}

pub async fn read(app: &App, caller: &Caller, code: String) -> Result<Value> {
    let at = app.clock.stamp();
    reading(app, caller, move |read| {
        if read.caller.sees_source(&code) || query::carries(read, &code)? {
            describe(read.tx, &code, &at)
        } else {
            Err(Refusal::new(
                Code::SourceNotFound,
                format!("No source {code} is visible to this credential."),
            ))
        }
    })
    .await
}

pub async fn update(app: &App, caller: &Caller, code: String, change: Change) -> Result<Value> {
    app.write(caller, "source.update", move |unit| {
        unit.caller.require_may_name(&code)?;
        let tx = unit.tx();
        let (name, mark) = set_on(tx, &code)?;
        let name = change.name.unwrap_or(name);
        let mark = change.mark.unwrap_or(mark);
        if name.is_none() && mark.is_none() {
            tx.execute("DELETE FROM source_names WHERE source = ?1", [&code])?;
        } else {
            tx.execute(
                "INSERT INTO source_names (source, name, mark, updated_at) \
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT (source) DO UPDATE SET \
                 name = excluded.name, mark = excluded.mark, updated_at = excluded.updated_at",
                params![code, name, mark, unit.at],
            )?;
        }
        unit.audit("source", &code, Some(json!({ "fields": change.fields })))?;
        describe(tx, &code, &unit.at)
    })
    .await
}

pub(crate) struct Named {
    pub source: String,
    pub name: Option<String>,
    pub mark: Option<String>,
}

pub(crate) fn named(tx: &Transaction<'_>) -> Result<Vec<Named>> {
    let mut statement =
        tx.prepare_cached("SELECT source, name, mark FROM source_names ORDER BY source")?;
    let rows = statement.query_map([], |row| {
        Ok(Named {
            source: row.get(0)?,
            name: row.get(1)?,
            mark: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[derive(Clone, Debug)]
pub struct Archived {
    line: String,
    source: String,
    name: Option<String>,
    mark: Option<String>,
    unknown_mark: bool,
}

fn damaged(what: String) -> Refusal {
    Refusal::new(Code::InvalidSchema, format!("The archive carries {what}."))
}

pub fn archived(value: &Value, restored: impl Fn(&str) -> String) -> Result<Archived> {
    let line = value
        .as_object()
        .ok_or_else(|| damaged("a source line that is not an object".into()))?;
    let code = line
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| damaged("a source line with no source code".into()))?;
    let source = restored(code);
    if check_code(code).is_err() || check_code(&source).is_err() {
        return Err(damaged(format!(
            "a source line with an invalid code: {code}"
        )));
    }
    let name = match line.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(held))
            if name(&Value::from(held.as_str())).ok().flatten().as_deref() == Some(held) =>
        {
            Some(held.clone())
        }
        Some(_) => return Err(damaged(format!("an invalid name for source {code}"))),
    };
    let (mark, unknown_mark) = match line.get("mark") {
        None | Some(Value::Null) => (None, false),
        Some(Value::String(held)) => (Some(held.clone()), !icons().contains(held)),
        Some(_) => return Err(damaged(format!("an invalid mark for source {code}"))),
    };
    if name.is_none() && mark.is_none() {
        return Err(damaged(format!(
            "a source line for {code} with neither a name nor a mark"
        )));
    }
    Ok(Archived {
        line: code.to_string(),
        source,
        name,
        mark,
        unknown_mark,
    })
}

#[derive(Debug, Default)]
pub struct Restored {
    pub added: usize,
    pub skipped: usize,
    pub reasons: std::collections::BTreeMap<String, usize>,
}

impl Restored {
    fn skip(&mut self, reason: &str) {
        self.skipped += 1;
        *self.reasons.entry(reason.to_string()).or_default() += 1;
    }
}

pub fn restore(tx: &Transaction<'_>, at: &str, lines: &[Archived]) -> Result<Restored> {
    let mut restored = Restored::default();
    let mut read = HashSet::new();
    let mut chosen: Vec<&Archived> = Vec::new();
    for line in lines {
        if !read.insert(line.line.as_str()) {
            return Err(Refusal::validation(format!(
                "The archive carries more than one name for source {}.",
                line.line
            )));
        }
        match chosen.iter().position(|held| held.source == line.source) {
            None => chosen.push(line),
            Some(at) => {
                restored.skip("duplicate_code");
                if line.line == line.source {
                    chosen[at] = line;
                }
            }
        }
    }
    for line in chosen {
        if line.unknown_mark {
            restored.skip("unknown_mark");
            continue;
        }
        if set_on(tx, &line.source)? != (None, None) {
            restored.skip("already_set");
            continue;
        }
        tx.execute(
            "INSERT INTO source_names (source, name, mark, updated_at) VALUES (?1, ?2, ?3, ?4)",
            params![line.source, line.name, line.mark, at],
        )?;
        restored.added += 1;
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_holds_what_the_instance_can() {
        for (code, ok) in [
            ("github", true),
            ("..", false),
            (".", false),
            ("...", true),
            ("a/b?c#d", true),
            ("", false),
            (" padded", false),
            ("padded ", false),
        ] {
            assert_eq!(check_code(code).is_ok(), ok, "{code:?}");
        }
        assert!(check_code(&"x".repeat(200)).is_ok());
        assert!(check_code(&"x".repeat(201)).is_err());
        assert!(check_code(&format!("restored:{}", "x".repeat(200))).is_ok());
        assert!(check_code(&format!("restored:{}", "x".repeat(201))).is_err());
    }

    #[test]
    fn an_import_source_is_one_type_and_one_lowercase_name_and_reserved() {
        let longest = format!("import:core.note/{}", "a".repeat(64));
        for (source, bound) in [
            ("import:core.note/notes", Some("core.note")),
            ("import:core.note/a-b_c.9", Some("core.note")),
            ("import:app.acme.thing/x", Some("app.acme.thing")),
            (longest.as_str(), Some("core.note")),
            ("import:notes", None),
            ("import:core.note", None),
            ("import:core.note/", None),
            ("import:/notes", None),
            ("import:core/notes", None),
            ("import:Core.note/notes", None),
            ("import:core.note/Notes", None),
            ("Import:core.note/notes", None),
            ("import:core.note/a b", None),
            ("import:core.note/a/b", None),
            ("import:core.note/a:b", None),
            ("import:core.note/é", None),
        ] {
            assert_eq!(import_type(source), bound, "{source}");
            assert_eq!(
                check_import(source, "core.note").is_ok(),
                bound == Some("core.note"),
                "{source}"
            );
            assert!(reserved(source), "{source}");
        }
        assert_eq!(import_type(&format!("{longest}a")), None);
        assert!(check_import("import:core.note/x", "core.note.child").is_err());
        assert!(check_import("imports:notes", "core.note").is_ok());
        assert!(check_import("im", "core.note").is_ok());
        assert!(!reserved("imports:notes"));
    }

    #[test]
    fn a_name_is_trimmed_and_holds_nothing_hidden() {
        assert_eq!(
            name(&json!("  GitHub ")).unwrap().as_deref(),
            Some("GitHub")
        );
        assert_eq!(name(&Value::Null).unwrap(), None);
        assert!(name(&json!(&"😀".repeat(200))).is_ok());
        for bad in [
            json!("   "),
            json!(5),
            json!("a\u{0007}b"),
            json!("a\u{007f}b"),
            json!("a\u{0085}b"),
            json!("a\u{202e}b"),
            json!("a\u{200f}b"),
            json!("a\u{061c}b"),
            json!("a\u{2068}b"),
            json!("😀".repeat(201)),
        ] {
            assert!(name(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_mark_comes_from_the_pinned_sets() {
        assert!(mark(&json!("simple-icons:github")).is_ok());
        assert!(mark(&json!("lucide:calendar")).is_ok());
        assert_eq!(mark(&Value::Null).unwrap(), None);
        for bad in [
            "calendar",
            "lucide:no-such-icon",
            "emoji:calendar",
            " lucide:calendar",
        ] {
            let refusal = mark(&json!(bad)).unwrap_err();
            assert_eq!(refusal.code, Code::InvalidSchema, "{bad}");
        }
    }
}
