use std::borrow::Cow;
use std::io::{self, Write};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};

use marfa_core::{Completeness, Core, DrainReport, Item, QueuedWrite, Rows, SearchHit, Shown};
use marfa_rules::catalog::Catalog;
use serde::Serialize;
use serde_json::{Value, json};

use crate::error::CliError;

/// Stored text needs [`printable`] before this sink, which preserves CLI layout.
pub struct Terminal<W: Write> {
    to: W,
    text: bool,
}

static CHANGING: AtomicBool = AtomicBool::new(false);
static UNREAD: AtomicBool = AtomicBool::new(false);

/// The command changes something, so from here a reader that goes away no longer ends it.
pub fn changing() {
    CHANGING.store(true, Ordering::Relaxed);
}

/// Whether anything written to standard output has found its reader gone.
pub fn unread() -> bool {
    UNREAD.load(Ordering::Relaxed)
}

/// The error of a write to standard output that ends the command, told from a broken pipe anywhere else.
#[derive(Debug, thiserror::Error)]
#[error("standard output is closed")]
pub struct Closed;

/// Standard output. What nobody reads is dropped once the command changes something, so its work goes on; before that, and always for a stream or a download, the write fails with [`Closed`].
pub struct Stdout {
    to: io::StdoutLock<'static>,
    endless: bool,
}

impl Stdout {
    fn new(endless: bool) -> Stdout {
        #[allow(clippy::disallowed_methods)]
        let to = io::stdout().lock();
        Stdout { to, endless }
    }

    fn failed(&self, error: io::Error) -> io::Result<()> {
        if error.kind() != io::ErrorKind::BrokenPipe {
            return Err(error);
        }
        UNREAD.store(true, Ordering::Relaxed);
        if !self.endless && CHANGING.load(Ordering::Relaxed) {
            return Ok(());
        }
        Err(io::Error::new(io::ErrorKind::BrokenPipe, Closed))
    }
}

impl Write for Stdout {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.to
            .write(bytes)
            .or_else(|error| self.failed(error).map(|()| bytes.len()))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush().or_else(|error| self.failed(error))
    }
}

pub fn stdout(json: bool) -> Terminal<Stdout> {
    Terminal {
        to: Stdout::new(false),
        text: !json,
    }
}

/// Standard output for a stream, which has no end of its own to reach, so a reader that goes away ends it.
fn stdout_stream(json: bool) -> Terminal<Stdout> {
    Terminal {
        to: Stdout::new(true),
        text: !json,
    }
}

pub fn stderr() -> Terminal<io::Stderr> {
    #[allow(clippy::disallowed_methods)]
    let to = io::stderr();
    Terminal { to, text: true }
}

pub fn stderr_json() -> Terminal<io::Stderr> {
    #[allow(clippy::disallowed_methods)]
    let to = io::stderr();
    Terminal { to, text: false }
}

/// A download: the bytes are the result, so a reader that goes away ends it.
pub fn stdout_bytes() -> Stdout {
    Stdout::new(true)
}

pub fn stdout_is_terminal() -> bool {
    use std::io::IsTerminal;
    #[allow(clippy::disallowed_methods)]
    io::stdout().is_terminal()
}

pub fn stderr_is_terminal() -> bool {
    use std::io::IsTerminal;
    #[allow(clippy::disallowed_methods)]
    io::stderr().is_terminal()
}

pub fn say(text: std::fmt::Arguments<'_>) {
    let _ = writeln!(stdout(false), "{text}");
}

#[macro_export]
macro_rules! errln {
    ($($arg:tt)*) => {
        $crate::output::error_line(format_args!($($arg)*))
    };
}

pub fn error_line(line: std::fmt::Arguments<'_>) {
    let _ = writeln!(stderr(), "{line}");
}

impl<W: Write> Write for Terminal<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.text {
            self.to
                .write_all(safe(&String::from_utf8_lossy(bytes)).as_bytes())?;
        } else {
            self.to.write_all(bytes)?;
        }
        Ok(bytes.len())
    }

    // The default writes piece by piece, letting another thread's line in before the newline.
    fn write_fmt(&mut self, args: std::fmt::Arguments<'_>) -> io::Result<()> {
        let mut whole = String::new();
        std::fmt::Write::write_fmt(&mut whole, args).map_err(io::Error::other)?;
        self.write_all(whole.as_bytes())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// Only the color sequences drawn by `style` pass unchanged.
const DRAWN: [&str; 5] = [
    "\u{1b}[1m",
    "\u{1b}[2m",
    "\u{1b}[1;32m",
    "\u{1b}[1;31m",
    "\u{1b}[0m",
];

pub(crate) fn needs_escape(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        )
}

fn safe(text: &str) -> Cow<'_, str> {
    if !text
        .chars()
        .any(|c| needs_escape(c) && c != '\n' && c != '\t')
    {
        return Cow::Borrowed(text);
    }
    let mut shown = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(drawn) = DRAWN.iter().find(|drawn| rest.starts_with(**drawn)) {
            shown.push_str(drawn);
            rest = &rest[drawn.len()..];
            continue;
        }
        if needs_escape(c) && c != '\n' && c != '\t' {
            shown.extend(c.escape_unicode());
        } else {
            shown.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    Cow::Owned(shown)
}

pub fn report<T: Serialize>(
    value: &T,
    json: bool,
    human: impl FnOnce() -> String,
) -> Result<(), CliError> {
    pretty(stdout(json), value, json, human)
}

/// A report a stream prints again and again.
pub fn stream_report<T: Serialize>(
    value: &T,
    json: bool,
    human: impl FnOnce() -> String,
) -> Result<(), CliError> {
    pretty(stdout_stream(json), value, json, human)
}

fn pretty<T: Serialize>(
    mut out: Terminal<Stdout>,
    value: &T,
    json: bool,
    human: impl FnOnce() -> String,
) -> Result<(), CliError> {
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(value)?)?;
    } else {
        writeln!(out, "{}", human())?;
    }
    Ok(())
}

/// A line of a stream.
pub fn line_of<T: Serialize>(
    value: &T,
    json: bool,
    human: impl FnOnce() -> String,
) -> Result<(), CliError> {
    let mut out = stdout_stream(json);
    if json {
        writeln!(out, "{}", serde_json::to_string(value)?)?;
    } else {
        writeln!(out, "{}", human())?;
    }
    out.flush()?;
    Ok(())
}

pub fn list_report<T: Serialize>(
    rows: &[T],
    completeness: Option<Completeness>,
    json: bool,
    human: impl FnOnce() -> String,
) -> Result<(), CliError> {
    let mut answer = serde_json::json!({ "data": rows, "next_cursor": null });
    if let Some(completeness) = completeness {
        answer["completeness"] = serde_json::json!(completeness);
    }
    report(&answer, json, human)
}

/// Each item's name by Marfa's rule, a part's from the host the copy holds.
fn names<'a>(
    core: &Core,
    items: impl IntoIterator<Item = &'a Item>,
) -> Result<Vec<Option<String>>, CliError> {
    let wanted: Vec<_> = items
        .into_iter()
        .map(|item| {
            (
                Some(item.id.as_str()),
                item.r#type.as_str(),
                &item.properties,
            )
        })
        .collect();
    Ok(core
        .item_displays(&wanted)?
        .into_iter()
        .map(|display| display.name)
        .collect())
}

pub fn listing(core: &Core, listed: Rows<(Item, Shown)>, json: bool) -> Result<(), CliError> {
    let items: Vec<_> = listed.rows.into_iter().map(|(item, _)| item).collect();
    if json {
        return list_report(&items, Some(listed.completeness), true, String::new);
    }
    item_lines(core, &items)?;
    note_partial(listed.completeness);
    Ok(())
}

pub fn item_lines(core: &Core, items: &[Item]) -> Result<(), CliError> {
    let mut out = stdout(false);
    for (item, name) in items.iter().zip(names(core, items)?) {
        writeln!(out, "{}", line(item, name.as_deref()))?;
    }
    if items.is_empty() {
        crate::errln!("(no items)");
    }
    Ok(())
}

/// On stderr, as `(no items)` is, so the lines on stdout stay one per row.
pub(crate) fn note_partial(completeness: Completeness) {
    match completeness {
        Completeness::Complete => {}
        Completeness::Partial => crate::errln!(
            "(partial: a hydration is filling this copy, and items still arriving are not shown)"
        ),
        Completeness::Stale => crate::errln!(
            "(stale: this copy is waiting to be filled again, so items may have changed or gone until a hydration fills it)"
        ),
    }
}

pub fn item(core: &Core, item: &Item, json: bool) -> Result<(), CliError> {
    let mut out = stdout(json);
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(item)?)?;
    } else {
        let name = names(core, [item])?.pop().flatten();
        writeln!(out, "{}", line(item, name.as_deref()))?;
        writeln!(
            out,
            "{}",
            printable_lines(&serde_json::to_string_pretty(&item.properties)?)
        )?;
        if !item.tags.is_empty() {
            writeln!(out, "tags: {}", printable(&item.tags.join(", ")))?;
        }
    }
    Ok(())
}

/// No verdict column: the write has not been sent, and "unanswered" here would
/// read as an answer.
pub fn queued_one(write: &QueuedWrite, json: bool) -> Result<(), CliError> {
    let mut out = stdout(json);
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(write)?)?;
        return Ok(());
    }
    writeln!(
        out,
        "queued {} {} as {}",
        write.kind,
        write
            .item_id
            .as_deref()
            .map_or_else(|| "-".to_string(), printable),
        printable(&write.id)
    )?;
    if !write.depends_on.is_empty() {
        writeln!(
            out,
            "waiting on {} write(s) it cannot go without",
            write.depends_on.len()
        )?;
    }
    if let Some(ahead) = &write.follows {
        writeln!(
            out,
            "after {}, the write ahead of it to the same item or edge",
            printable(ahead)
        )?;
    }
    Ok(())
}

/// An edit that changed nothing queued no write: `null` in JSON, so a script
/// reads it as no write and not as an error.
pub fn nothing_queued(json: bool) -> Result<(), CliError> {
    let mut out = stdout(json);
    if json {
        writeln!(out, "null")?;
    } else {
        writeln!(out, "nothing queued: the edit changes nothing")?;
    }
    Ok(())
}

/// `writes` are printed against `queue`, the whole queue, so a write they depend on is read where it stands even when it is not among them. `landing` names the refused creates whose item no read has found yet.
pub fn queue_listing(
    queue: &[QueuedWrite],
    landing: &std::collections::HashMap<String, String>,
    json: bool,
) -> Result<(), CliError> {
    if json {
        return list_report(queue, None, true, String::new);
    }
    queued(queue, queue, landing, false)
}

pub fn queued(
    writes: &[QueuedWrite],
    queue: &[QueuedWrite],
    landing: &std::collections::HashMap<String, String>,
    json: bool,
) -> Result<(), CliError> {
    let mut out = stdout(json);
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(writes)?)?;
        return Ok(());
    }
    let verdicts: std::collections::HashMap<_, _> = queue
        .iter()
        .map(|write| (write.id.as_str(), write.verdict))
        .collect();
    for write in writes {
        // Not a blank column: a person fills a blank with whichever verdict
        // they expected.
        let verdict = write
            .verdict
            .map_or("unanswered", marfa_core::Verdict::as_str);
        let reason = match &write.reason {
            Some(reason) => format!(" ({})", printable(reason)),
            None => String::new(),
        };
        let subject = write
            .item_id
            .as_deref()
            .or(write.edge_id.as_deref())
            .or(write.blob.as_deref())
            .map_or_else(|| "-".to_string(), printable);
        let refusals = match write.refusals {
            0 => String::new(),
            n => format!("  {n}/{} refused", marfa_core::CEILING),
        };
        let refusal = write.refusal.as_ref().map(refused).unwrap_or_default();
        let last_failure = match &write.last_failure {
            Some(failure) => format!("  last answer: {}", printable(&failure.describe())),
            None => String::new(),
        };
        // One missing from the whole queue was withdrawn or discarded, and
        // holds nothing.
        let pending: Vec<_> = write
            .depends_on
            .iter()
            .filter(|id| {
                landing.contains_key(id.as_str())
                    || matches!(
                        verdicts.get(id.as_str()),
                        Some(None | Some(marfa_core::Verdict::Blocked))
                    )
            })
            .collect();
        let held = match pending.len() {
            0 => String::new(),
            1 => format!("  waiting on {}", printable(pending[0])),
            n => format!("  waiting on {n} writes"),
        };
        // A row held with nothing it depends on is held by this.
        let after = match &write.follows {
            Some(ahead) => format!("  after {}", printable(ahead)),
            None => String::new(),
        };
        let unlanded = match landing.get(&write.id) {
            Some(target) => format!(
                "  its natural key names {}, which no read has found; \
                 discard it to refuse the writes waiting on it",
                printable(target)
            ),
            None => String::new(),
        };
        writeln!(
            out,
            "{}  {}  {}{}{}{}{}{}{}{}",
            write.kind,
            subject,
            verdict,
            reason,
            refusal,
            refusals,
            last_failure,
            held,
            after,
            unlanded
        )?;
    }
    if writes.is_empty() {
        crate::errln!("(nothing queued)");
    }
    Ok(())
}

pub fn found(core: &Core, found: Rows<(SearchHit, Shown)>, json: bool) -> Result<(), CliError> {
    let hits: Vec<_> = found.rows.into_iter().map(|(hit, _)| hit).collect();
    if json {
        return list_report(&hits, Some(found.completeness), true, String::new);
    }
    hit_lines(core, &hits)?;
    note_partial(found.completeness);
    Ok(())
}

fn hit_lines(core: &Core, hits: &[SearchHit]) -> Result<(), CliError> {
    let mut out = stdout(false);
    let names = names(core, hits.iter().map(|hit| &hit.item))?;
    for (hit, name) in hits.iter().zip(names) {
        writeln!(
            out,
            "{:>7.3}  {}",
            hit.score,
            line(&hit.item, name.as_deref())
        )?;
        if !hit.snippet.is_empty() {
            writeln!(
                out,
                "         {}",
                printable(&snippet_text(&hit.snippet).replace('\n', " "))
            )?;
        }
    }
    if hits.is_empty() {
        crate::errln!("(no matches)");
    }
    Ok(())
}

/// `&amp;` is read back last so that escaped text stays text.
fn snippet_text(html: &str) -> String {
    html.replace("<mark>", "")
        .replace("</mark>", "")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn line(item: &Item, name: Option<&str>) -> String {
    format!(
        "{}  {}  {}  {}{}",
        printable(&item.id),
        printable(&item.r#type),
        printable(&item.occurred_at),
        printable(name.unwrap_or("")),
        if item.state.as_str() == "active" {
            String::new()
        } else {
            format!("  [{}]", item.state)
        }
    )
}

pub fn drain_exit(drain: &DrainReport) -> crate::error::Exit {
    if drain.stopped.is_some() {
        crate::error::Exit::Credential
    } else if drain.unavailable.is_some() || drain.undelivered > 0 {
        crate::error::Exit::Environment
    } else {
        crate::error::Exit::Done
    }
}

pub fn drained(drain: &DrainReport, json: bool) -> Result<(), CliError> {
    report(drain, json, || {
        let mut lines = Vec::new();
        // Printed rather than left out, or a short list would hide that
        // anything was attempted.
        for verdict in &drain.verdicts {
            lines.push(verdict_line(verdict, None, None));
        }
        lines.push(counts(drain));
        let refused = drain
            .verdicts
            .iter()
            .filter(|write| write.verdict == Some(marfa_core::Verdict::Refused))
            .count();
        if refused > 0 {
            lines.push(format!("refused {refused} write(s)"));
        }
        lines.extend(undelivered(drain));
        if let Some(wait) = drain.retry_after_seconds {
            lines.push(format!(
                "the server asked for {wait}s before the next drain"
            ));
        }
        if let Some(stopped) = &drain.stopped {
            lines.push(printable(stopped));
        }
        lines.extend(unclaimed(drain));
        lines.join("\n")
    })
}

pub fn verdict_line(
    verdict: &marfa_core::DrainVerdict,
    subject: Option<&str>,
    copy: Option<&str>,
) -> String {
    let mut line = format!(
        "{} {} {}",
        verdict
            .verdict
            .map_or("unanswered", marfa_core::Verdict::as_str),
        verdict.kind,
        printable(
            subject
                .or(verdict.item_id.as_deref())
                .unwrap_or(verdict.id.as_str())
        )
    );
    if let Some(reason) = &verdict.reason {
        line.push_str(&format!(" ({})", printable(reason)));
    }
    if let Some(refusal) = &verdict.refusal {
        line.push_str(&refused(refusal));
    }
    if let Some(sibling) = &verdict.conflicted_copy_id {
        line.push_str(&format!(
            " conflicted copy {}",
            printable(copy.unwrap_or(sibling))
        ));
    }
    if !verdict.merged_fields.is_empty() {
        line.push_str(&format!(
            " merged {}",
            printable(&verdict.merged_fields.join(","))
        ));
    }
    if verdict.replayed {
        line.push_str(" (answered from the record)");
    }
    if verdict.refusals > 0 {
        line.push_str(&format!(" [{} refusal(s)]", verdict.refusals));
    }
    line
}

fn refused(refusal: &marfa_core::Refusal) -> String {
    let mut said = String::new();
    if refusal.trashed {
        said.push_str(" in the bin");
    }
    if let Some(grant) = &refusal.grant {
        let kind = match grant.kind {
            marfa_core::GrantKind::Type => "type",
            marfa_core::GrantKind::EdgeType => "edge type",
            marfa_core::GrantKind::Extension => "extension",
        };
        let level = match grant.level {
            marfa_core::GrantLevel::Read => "read",
            marfa_core::GrantLevel::Write => "write",
        };
        said.push_str(&format!(
            " needs {level} on the {kind} {}",
            printable(&grant.name)
        ));
    }
    for field in &refusal.fields {
        said.push_str(&format!(
            " {}: {}",
            printable(&field.field),
            printable(&field.message)
        ));
    }
    said
}

/// A first sync queues its creates when the folder is added or confirmed, so the scan that runs with the push counts none of them; this is where they show.
pub fn answered_words(drain: &DrainReport) -> String {
    let created = created_count(drain);
    let mut line = format!("the server answered {} write(s)", drain.answered);
    if created > 0 {
        line.push_str(&format!(", creating {created} item(s)"));
    }
    line
}

fn created_count(drain: &DrainReport) -> usize {
    drain
        .verdicts
        .iter()
        .filter(|write| {
            write.kind == marfa_core::WriteKind::CreateItem
                && matches!(
                    write.verdict,
                    Some(marfa_core::Verdict::Accepted | marfa_core::Verdict::Merged)
                )
        })
        .count()
}

pub fn held_words(drain: &DrainReport) -> Option<String> {
    (drain.held > 0).then(|| {
        format!(
            "{} more held back until the write each follows is answered",
            drain.held
        )
    })
}

pub fn answered_and_held(drain: &DrainReport) -> String {
    let mut line = answered_words(drain);
    if let Some(held) = held_words(drain) {
        line.push_str(&format!("; {held}"));
    }
    line
}

pub fn counts(drain: &DrainReport) -> String {
    let mut line = answered_and_held(drain);
    if drain.unsent > 0 {
        line.push_str(&format!(", {} settled without being sent", drain.unsent));
    }
    if drain.unmade > 0 {
        line.push_str(&format!(
            ", {} whose request could not be made, counted",
            drain.unmade
        ));
    }
    line
}

/// Said apart from the answered count, so writes that went nowhere never read as sent.
pub fn undelivered(drain: &DrainReport) -> Option<String> {
    match (drain.undelivered, &drain.unavailable) {
        (0, None) => None,
        (count, Some(why)) => Some(format!(
            "{count} write(s) not delivered, waiting for the next drain: {}",
            printable(why)
        )),
        (count, None) => Some(format!(
            "{count} write(s) not delivered, waiting for the next drain"
        )),
    }
}

/// The verdicts say `credential_refused`, which alone reads as a key that has
/// stopped working.
pub fn unclaimed(drain: &DrainReport) -> Vec<String> {
    drain
        .unclaimed_sources
        .iter()
        .map(|source| {
            format!(
                "this credential's key does not claim the source {}, so every create naming it is blocked; \
                 they go on the first drain after the key claims it",
                printable(source)
            )
        })
        .collect()
}

pub fn folder_counts(drain: &DrainReport) -> String {
    let created = created_count(drain);
    let mut line = format!("the server answered {} change(s)", drain.answered);
    if created > 0 {
        line.push_str(&format!(", creating {created} item(s)"));
    }
    if drain.held > 0 {
        line.push_str(&format!(
            "; {} more held back until the change each follows is answered",
            drain.held
        ));
    }
    if drain.unsent > 0 {
        line.push_str(&format!(", {} settled without being sent", drain.unsent));
    }
    if drain.unmade > 0 {
        line.push_str(&format!(
            ", {} that could not be sent because the request could not be made",
            drain.unmade
        ));
    }
    line
}

pub fn folder_undelivered(drain: &DrainReport, next: &str) -> Option<String> {
    match (drain.undelivered, &drain.unavailable) {
        (0, None) => None,
        (count, Some(why)) => Some(format!(
            "{count} change(s) not delivered, waiting for {next}: {}",
            printable(why)
        )),
        (count, None) => Some(format!(
            "{count} change(s) not delivered, waiting for {next}"
        )),
    }
}

pub fn folder_stopped(drain: &DrainReport) -> Option<String> {
    drain.stopped.as_ref().map(|_| {
        "sending stopped: the server refused the credential, so the changes waiting are held until a working credential is kept".to_string()
    })
}

pub fn folder_unclaimed(drain: &DrainReport) -> Vec<String> {
    drain
        .unclaimed_sources
        .iter()
        .map(|source| {
            format!(
                "this credential's key does not claim the source {}, so each new item naming it waits; \
                 they are sent on the first push after the key claims it",
                printable(source)
            )
        })
        .collect()
}

pub(crate) fn said(value: &Value, human: impl FnOnce(&Value) -> String) -> String {
    human(&printable_value(value))
}

pub struct Printer {
    pub json: bool,
}

impl Printer {
    pub fn value(&self, value: &Value) -> Result<(), CliError> {
        let mut out = stdout(self.json);
        if self.json {
            writeln!(out, "{}", serde_json::to_string_pretty(value)?)?;
        } else {
            writeln!(out, "{}", describe(&printable_value(&named(value)))?)?;
        }
        Ok(())
    }

    pub fn line(&self, text: &str) -> Result<(), CliError> {
        let mut out = stdout(false);
        writeln!(out, "{text}")?;
        Ok(())
    }

    /// Raw text: JSON or a page already made safe for its destination.
    pub fn raw(&self, text: &str) -> Result<(), CliError> {
        let mut out = stdout_bytes();
        out.write_all(text.as_bytes())?;
        out.flush()?;
        Ok(())
    }

    /// Use the closure's escaped answer instead of capturing the raw value.
    pub fn report(
        &self,
        value: &Value,
        human: impl FnOnce(&Value) -> String,
    ) -> Result<(), CliError> {
        if self.json {
            self.value(value)
        } else {
            self.line(&said(value, human))
        }
    }

    pub fn record(
        &self,
        value: &Value,
        human: impl FnOnce(&Value) -> String,
    ) -> Result<(), CliError> {
        let mut out = stdout(self.json);
        if self.json {
            writeln!(out, "{}", serde_json::to_string(value)?)?;
        } else {
            writeln!(out, "{}", said(value, human))?;
        }
        out.flush()?;
        Ok(())
    }
}

fn describe(value: &Value) -> Result<String, CliError> {
    match value {
        Value::Object(map) => {
            if let (Some(purged), Some(failures)) = (
                map.get("purged").and_then(Value::as_u64),
                map.get("failures").and_then(Value::as_array),
            ) {
                let mut text = vec![format!("{purged} items deleted")];
                for failure in failures {
                    text.push(format!(
                        "{}: {}",
                        printable(field(failure, "id")),
                        printable(field(failure, "message"))
                    ));
                }
                if failures.iter().any(|failure| {
                    failure
                        .pointer("/details/write_outcome")
                        .and_then(Value::as_str)
                        == Some("unknown")
                }) {
                    text.push("Stopped: a deletion could not be confirmed. Read the bin again before retrying.".into());
                } else if let Some(cursor) = map.get("next_cursor").and_then(Value::as_str) {
                    text.push(format!("more: --cursor {}", printable(cursor)));
                }
                return Ok(text.join("\n"));
            }
            for key in ["item", "edge"] {
                if let Some(record) = map.get(key) {
                    let mut text = if key == "edge" {
                        record_line(record)
                    } else if let Some(reading) = map.get("reading") {
                        let mut record = record.clone();
                        record["reading"] = reading.clone();
                        key_values(&record)
                    } else {
                        key_values(record)
                    };
                    if let Some(resolution) = map.get("conflict_resolution") {
                        text.push_str(&format!(
                            "\nconflict resolution: {}",
                            printable(&serde_json::to_string(resolution)?)
                        ));
                    }
                    if map.get("acknowledged") == Some(&Value::Bool(true)) {
                        text.push_str("\nacknowledged: the server already held this write");
                    }
                    return Ok(text);
                }
            }
            if let Some(Value::Array(rows)) = map.get("data") {
                let tombstones = map.get("tombstones").and_then(Value::as_array);
                let all: Vec<Value> = rows
                    .iter()
                    .chain(tombstones.into_iter().flatten())
                    .cloned()
                    .collect();
                return lines(&all, map);
            }
            if map.len() <= 2
                && let Some((_, Value::Array(rows))) =
                    map.iter().find(|(_, value)| value.is_array())
            {
                return lines(rows, map);
            }
            if map.len() == 1 && map.get("ok") == Some(&Value::Bool(true)) {
                return Ok("done".into());
            }
            Ok(key_values(value))
        }
        Value::Null => Ok("done".into()),
        Value::Array(rows) if rows.iter().all(Value::is_object) => {
            lines(rows, &serde_json::Map::new())
        }
        Value::Array(words) => Ok(words.iter().map(scalar_text).collect::<Vec<_>>().join("\n")),
        other => Ok(scalar_text(other)),
    }
}

struct Cols {
    head: Vec<String>,
    cells: Vec<String>,
}

impl Cols {
    fn new(head: &[&str], cells: Vec<String>) -> Cols {
        Cols {
            head: head.iter().map(|word| (*word).to_string()).collect(),
            cells,
        }
    }

    fn ahead(mut self, head: &str, cell: String) -> Cols {
        self.head.insert(0, head.to_string());
        self.cells.insert(0, cell);
        self
    }
}

enum Row {
    Cells(Cols),
    Text(String),
}

fn lines(rows: &[Value], page: &serde_json::Map<String, Value>) -> Result<String, CliError> {
    let mut out: Vec<Row> = Vec::new();
    for row in rows {
        if row.get("id").is_some()
            || row
                .get("name")
                .is_some_and(|_| row.get("interval_seconds").is_some())
            || row.get("key").is_some_and(|_| row.get("rule").is_some())
            || row.get("tag").is_some_and(|_| row.get("count").is_some())
            || is_plugin(row)
            || is_agreement(row)
            || is_kept_source(row)
            || row
                .get("source")
                .is_some_and(|_| row.get("name_from").is_some())
        {
            out.push(Row::Cells(record_columns(row)));
        } else if let (Some(key), Some(purged)) = (
            row.get("key").and_then(Value::as_str),
            row.get("purged_at").and_then(Value::as_str),
        ) {
            let settled = row.get("settled_at").and_then(Value::as_str).unwrap_or("");
            out.push(Row::Text(printable(&format!(
                "tombstone  {key}  purged {purged}  settled {settled}"
            ))));
        } else if let (Some(starts), Some(item)) = (row.get("starts_at"), row.get("item")) {
            let ends = row
                .get("ends_at")
                .and_then(Value::as_str)
                .map(|ends| format!(" to {ends}"))
                .unwrap_or_default();
            out.push(Row::Cells(record_columns(item).ahead(
                "when",
                format!("{}{ends}", starts.as_str().unwrap_or("")),
            )));
        } else if let Some(item) = row.get("item") {
            let mut columns = record_columns(item);
            if let Some(score) = row.get("relevance_score").and_then(Value::as_f64) {
                columns = columns.ahead("score", format!("{score:>7.3}"));
            }
            if let Some(named) = row.get("row") {
                let field = |name: &str| named.get(name).and_then(Value::as_str).unwrap_or("");
                columns.head.push("row".into());
                columns
                    .cells
                    .push(format!("row {} in {}", field("id"), field("table")));
            }
            out.push(Row::Cells(columns));
        } else if let Value::Object(_) = row {
            out.push(Row::Cells(flat_columns(row)));
        } else {
            out.push(Row::Text(printable(&scalar_text(row))));
        }
    }
    let head: Vec<String> = out
        .iter()
        .find_map(|row| match row {
            Row::Cells(columns) => Some(columns.head.clone()),
            Row::Text(_) => None,
        })
        .unwrap_or_default();
    let cells: Vec<Vec<String>> = out
        .iter()
        .filter_map(|row| match row {
            Row::Cells(columns) => Some(columns.cells.clone()),
            Row::Text(_) => None,
        })
        .collect();
    let mut aligned = table_with_head(&head, &cells).into_iter();
    let mut text: Vec<String> = Vec::new();
    if !cells.is_empty() {
        text.extend(aligned.next());
    }
    text.extend(out.into_iter().map(|row| match row {
        Row::Cells(_) => aligned.next().unwrap_or_default(),
        Row::Text(line) => line,
    }));
    finish(&mut text, page);
    Ok(text.join("\n"))
}

fn finish(text: &mut Vec<String>, page: &serde_json::Map<String, Value>) {
    if text.is_empty() {
        text.push("(none)".into());
    }
    if let Some(Value::Array(settings)) = page.get("start_only")
        && !settings.is_empty()
    {
        let rows: Vec<Vec<String>> = settings
            .iter()
            .map(|setting| {
                let set = setting.get("set").and_then(Value::as_bool) == Some(true);
                vec![
                    printable(field(setting, "name")),
                    if set { "(set)" } else { "(not set)" }.to_string(),
                ]
            })
            .collect();
        text.push(String::new());
        text.extend(table_with_head(
            &["start-only".to_string(), "value".to_string()],
            &rows,
        ));
    }
    if let Some(days) = page.get("retention_days").and_then(Value::as_u64) {
        text.push(if days == 0 {
            "retention: automatic deletion off".into()
        } else {
            format!("retention: {days} days")
        });
    }
    if let Some(cursor) = page.get("next_cursor").and_then(Value::as_str) {
        text.push(format!("more: --cursor {}", printable(cursor)));
    }
}

pub(crate) fn table_with_head(head: &[String], rows: &[Vec<String>]) -> Vec<String> {
    if rows.is_empty() {
        return Vec::new();
    }
    let mut all: Vec<Vec<String>> = vec![head.to_vec()];
    all.extend(rows.iter().cloned());
    let filled: Vec<usize> = (0..all.iter().map(Vec::len).max().unwrap_or(0))
        .filter(|column| {
            rows.iter()
                .any(|row| row.get(*column).is_some_and(|cell| !cell.is_empty()))
        })
        .collect();
    let narrowed: Vec<Vec<String>> = all
        .iter()
        .map(|row| {
            filled
                .iter()
                .map(|column| row.get(*column).cloned().unwrap_or_default())
                .collect()
        })
        .collect();
    table(&narrowed)
}

fn table(rows: &[Vec<String>]) -> Vec<String> {
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| row.iter().map(|cell| printable(cell)).collect())
        .collect();
    let width = |cell: &str| cell.chars().count();
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let shown: Vec<(usize, usize)> = (0..columns)
        .filter_map(|column| {
            let widest = rows
                .iter()
                .filter_map(|row| row.get(column))
                .map(|cell| width(cell))
                .max()
                .unwrap_or(0);
            (widest > 0).then_some((column, widest))
        })
        .collect();
    rows.iter()
        .map(|row| {
            let mut line = String::new();
            for (position, (column, widest)) in shown.iter().enumerate() {
                let cell = row.get(*column).map_or("", String::as_str);
                if position > 0 {
                    line.push_str("  ");
                }
                line.push_str(cell);
                if position + 1 < shown.len() {
                    line.push_str(&" ".repeat(widest - width(cell)));
                }
            }
            line.trim_end().to_string()
        })
        .collect()
}

fn is_edge(record: &Value) -> bool {
    ["edge_type", "from_id", "to_id"]
        .iter()
        .all(|name| record.get(name).is_some())
}

fn field<'a>(record: &'a Value, name: &str) -> &'a str {
    record.get(name).and_then(Value::as_str).unwrap_or("")
}

fn audit_actor(actor: &Value) -> String {
    if actor.is_null() {
        return "no sign-in".to_string();
    }
    let name = field(actor, "name");
    if !name.is_empty() {
        return name.to_string();
    }
    [field(actor, "kind"), field(actor, "id")]
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" ")
}

/// An item's name from its `display`, and for a record that is no item its label or URL.
fn record_title(record: &Value) -> &str {
    if let Some(display) = record.get("display") {
        return field(display, "name");
    }
    record
        .get("label")
        .or_else(|| record.get("url"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
}

/// Gives each item among an answer's rows that has no `display` one named by Marfa's rule, from the hints of the types Marfa ships. It reads the answer before it is escaped, which would hide a body's line breaks from the rule.
pub fn named(answer: &Value) -> Value {
    static SHIPPED: LazyLock<Catalog> = LazyLock::new(|| {
        Catalog::from_rows(marfa_rules::builtin::shipped_types().unwrap_or_default()).0
    });
    let mut answer = answer.clone();
    let lists: Vec<&mut Vec<Value>> = match &mut answer {
        Value::Array(rows) => vec![rows],
        Value::Object(map) => map.values_mut().filter_map(Value::as_array_mut).collect(),
        _ => Vec::new(),
    };
    for row in lists.into_iter().flatten() {
        let record = if row.get("item").is_some() {
            &mut row["item"]
        } else {
            row
        };
        if record.get("display").is_none()
            && let Some(type_id) = record.get("type").and_then(Value::as_str)
            && let Some(properties) = record.get("properties").and_then(Value::as_object)
        {
            let name = SHIPPED.display_name(type_id, properties);
            record["display"] = json!({ "name": name });
        }
    }
    answer
}

fn record_line(record: &Value) -> String {
    table(&[record_columns(record).cells]).remove(0)
}

fn every(seconds: u64) -> String {
    match seconds {
        s if s % 86_400 == 0 => format!("{} d", s / 86_400),
        s if s % 3_600 == 0 => format!("{} h", s / 3_600),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

pub(crate) fn host_sandbox_status(record: &Value) -> String {
    let sandbox = &record["host_sandbox"];
    let mode = sandbox["mode"].as_str().unwrap_or("unreported");
    match sandbox["warning"].as_str() {
        Some(warning) => format!("{mode}. {warning}"),
        None => mode.to_string(),
    }
}

fn is_plugin(record: &Value) -> bool {
    record.get("connector_host").is_some() && record.get("fingerprint").is_some()
}

fn is_agreement(record: &Value) -> bool {
    ["item_id", "waiting", "record"]
        .iter()
        .all(|name| record.get(name).is_some())
}

fn is_kept_source(record: &Value) -> bool {
    record.get("purged_links").is_some() && record.get("plugin").is_some()
}

fn record_columns(record: &Value) -> Cols {
    let owned = |name: &str| field(record, name).to_string();
    if is_edge(record) {
        return Cols::new(
            &["id", "type", "created", "link"],
            vec![
                owned("id"),
                owned("edge_type"),
                owned("created_at"),
                format!("{} -> {}", owned("from_id"), owned("to_id")),
            ],
        );
    }
    if record.get("cardinality").is_some() && record.get("from_type_constraints").is_some() {
        return Cols::new(
            &["id", "title", "count"],
            vec![
                owned("id"),
                owned("label"),
                record.get("count").map(scalar_text).unwrap_or_default(),
            ],
        );
    }
    if is_plugin(record) {
        let connector = record["connector"].is_object();
        let host = match record["connector_host"].as_str() {
            Some(host) => host,
            None if connector => "none",
            None => "",
        };
        return Cols::new(
            &["name", "version", "connector", "host"],
            vec![
                owned("name"),
                owned("version"),
                if connector { "yes" } else { "no" }.to_string(),
                host.to_string(),
            ],
        );
    }
    if is_kept_source(record) {
        let state = record["state"] == Value::Bool(true);
        return Cols::new(
            &["source", "plugin", "state", "agreements", "purged links"],
            vec![
                owned("source"),
                record["plugin"].as_str().unwrap_or("none").to_string(),
                if state { "yes" } else { "no" }.to_string(),
                scalar_text(&record["agreements"]),
                scalar_text(&record["purged_links"]),
            ],
        );
    }
    if is_agreement(record) {
        let waiting = record["waiting"] == Value::Bool(true);
        return Cols::new(
            &["item", "waiting", "updated"],
            vec![
                owned("item_id"),
                if waiting { "yes" } else { "no" }.to_string(),
                owned("updated_at"),
            ],
        );
    }
    if record.get("key_id").is_some() && record.get("last_run").is_some() {
        let run = record.get("last_run").filter(|run| !run.is_null());
        let outcome = run.map_or("never run", |run| field(run, "outcome"));
        let when = run.map_or("", |run| field(run, "finished_at"));
        let said = run.map_or("", run_note);
        return Cols::new(
            &[
                "id",
                "source",
                "name",
                "last run",
                "finished",
                "note",
                "host sandbox",
                "problems",
            ],
            vec![
                owned("id"),
                owned("source"),
                owned("name"),
                outcome.to_string(),
                when.to_string(),
                said.to_string(),
                host_sandbox_status(record),
                current_problems(record),
            ],
        );
    }
    if record.get("last_seen_at").is_some()
        && record.get("linked").is_some()
        && let Some(connectors) = record.get("connectors").and_then(Value::as_array)
    {
        let linked = record.get("linked") == Some(&Value::Bool(true));
        let looked = record.get("last_seen_at").and_then(Value::as_str);
        let plugins: Vec<&str> = connectors
            .iter()
            .map(|held| field(held, "plugin"))
            .collect();
        return Cols::new(
            &["id", "name", "linked", "last looked", "connectors"],
            vec![
                owned("id"),
                owned("name"),
                if linked { "yes" } else { "no" }.to_string(),
                looked.unwrap_or("never").to_string(),
                if plugins.is_empty() {
                    "none".to_string()
                } else {
                    plugins.join(", ")
                },
            ],
        );
    }
    if record.get("connector_id").is_some() && record.get("outcome").is_some() {
        return Cols::new(
            &["id", "outcome", "finished", "note"],
            vec![
                owned("id"),
                owned("outcome"),
                owned("finished_at"),
                run_note(record).to_string(),
            ],
        );
    }
    if record.get("webhook_id").is_some() && record.get("event_type").is_some() {
        let attempts = record.get("attempt").and_then(Value::as_u64).unwrap_or(0);
        return Cols::new(
            &["id", "status", "event", "attempts", "answer"],
            vec![
                owned("id"),
                owned("status"),
                owned("event_type"),
                format!("{attempts} attempt{}", if attempts == 1 { "" } else { "s" }),
                delivery_answer(record),
            ],
        );
    }
    if record.get("eligible_for_deletion_at").is_some() {
        return Cols::new(
            &[
                "id",
                "type",
                "version",
                "binned",
                "deletion",
                "name",
                "binned by",
            ],
            vec![
                owned("id"),
                owned("type"),
                format!("v{}", record["version"]),
                owned("trashed_at"),
                record
                    .get("eligible_for_deletion_at")
                    .and_then(Value::as_str)
                    .map(|at| format!("eligible from {at}"))
                    .unwrap_or_else(|| "automatic deletion date unavailable; see retention".into()),
                owned("name"),
                record
                    .get("trashed_by")
                    .map(|by| field(by, "name"))
                    .filter(|name| !name.is_empty())
                    .unwrap_or("Not recorded")
                    .to_string(),
            ],
        );
    }
    if record.get("item_id").is_some()
        && record.get("version").is_some()
        && record.get("writer").is_some()
    {
        let writer = record
            .get("writer")
            .filter(|writer| !writer.is_null())
            .map(|writer| format!("{} ({})", field(writer, "name"), field(writer, "kind")))
            .unwrap_or_else(|| "Not recorded".into());
        return Cols::new(
            &["version", "written", "writer", "title"],
            vec![
                format!("v{}", record["version"]),
                owned("created_at"),
                printable(&writer),
                record_title(record).to_string(),
            ],
        );
    }
    if record.get("name").is_some()
        && record.get("version").is_some()
        && record.get("properties").is_none()
    {
        return Cols::new(
            &["id", "type", "version", "created", "name", "source"],
            vec![
                owned("id"),
                owned("type"),
                format!("v{}", record["version"]),
                owned("created_at"),
                owned("name"),
                owned("source"),
            ],
        );
    }
    if let Some(values) = record.get("values")
        && record.get("type").is_none()
        && record.get("updated_at").is_some()
    {
        return Cols::new(
            &["id", "updated", "values"],
            vec![owned("id"), owned("updated_at"), values.to_string()],
        );
    }
    if record.get("rows").is_some() && record.get("at").is_some() && record.get("undoes").is_some()
    {
        return Cols::new(
            &["id", "at", "rows", "undoes"],
            vec![
                owned("id"),
                owned("at"),
                scalar_text(&record["rows"]),
                owned("undoes"),
            ],
        );
    }
    if record.get("interval_seconds").is_some() && record.get("next_run_at").is_some() {
        let ran = match field(record, "last_outcome") {
            "" => String::new(),
            outcome => format!("{outcome} {}", field(record, "last_finished_at")),
        };
        let said = match record.get("last_error").and_then(Value::as_str) {
            Some(error) => error.to_string(),
            None => record
                .get("last_result")
                .filter(|result| !result.is_null())
                .map(scalar_text)
                .unwrap_or_default(),
        };
        return Cols::new(
            &["name", "every", "next run", "last run", "result"],
            vec![
                owned("name"),
                record
                    .get("interval_seconds")
                    .and_then(Value::as_u64)
                    .map(every)
                    .unwrap_or_default(),
                owned("next_run_at"),
                ran.trim_end().to_string(),
                said,
            ],
        );
    }
    if record.get("rule").is_some() && record.get("default").is_some() {
        let flag = |name: &str| record.get(name).and_then(Value::as_bool) == Some(true);
        let set = flag("set");
        let value = if flag("secret") {
            if set { "(set)" } else { "(not set)" }.to_string()
        } else {
            scalar_text(&record["value"])
        };
        let from = if flag("unreadable") {
            "unreadable"
        } else if set || record.get("stored").is_some_and(|stored| !stored.is_null()) {
            "stored"
        } else {
            "default"
        };
        return Cols::new(
            &["key", "value", "from"],
            vec![owned("key"), value, from.to_string()],
        );
    }
    if record.get("tag").is_some() && record.get("count").is_some() {
        return Cols::new(
            &["tag", "items"],
            vec![owned("tag"), scalar_text(&record["count"])],
        );
    }
    if record.get("total").is_some() && record.get("id").is_some() {
        let group = |name: &str| {
            record
                .pointer(&format!("/status_groups/{name}"))
                .map_or_else(|| "-".to_string(), scalar_text)
        };
        return Cols::new(
            &[
                "id",
                "total",
                "not started",
                "in progress",
                "completed",
                "canceled",
            ],
            vec![
                owned("id"),
                scalar_text(&record["total"]),
                group("not_started"),
                group("in_progress"),
                group("completed"),
                group("canceled"),
            ],
        );
    }
    if record.get("name_from").is_some() && record.get("source").is_some() {
        return Cols::new(
            &["source", "name", "named by"],
            vec![owned("source"), owned("name"), owned("name_from")],
        );
    }
    if record.get("locator").is_some() && record.get("attached_at").is_some() {
        return Cols::new(
            &["id", "kind", "where", "attached", "detached", "error"],
            vec![
                owned("id"),
                owned("kind"),
                owned("locator"),
                owned("attached_at"),
                owned("detached_at"),
                owned("error"),
            ],
        );
    }
    if record.get("client_id").is_some()
        && record.get("granted_at").is_some()
        && record.get("scopes").is_some()
    {
        let vendors: Vec<&str> = record["vendors"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let vendors = if vendors.is_empty() {
            scalar_text(&Value::Null)
        } else {
            printable(&vendors.join(", "))
        };
        return Cols::new(
            &["id", "name", "approved", "vendors"],
            vec![
                owned("id"),
                scalar_text(&record["client_name"]),
                owned("granted_at"),
                vendors,
            ],
        );
    }
    if record.get("action").is_some() && record.get("actor").is_some() {
        let actor = audit_actor(&record["actor"]);
        return Cols::new(
            &["id", "action", "when", "actor"],
            vec![owned("id"), owned("action"), owned("created_at"), actor],
        );
    }
    if record.as_object().is_some_and(|fields| {
        fields.len() == 3
            && ["id", "title", "created_at"]
                .iter()
                .all(|name| fields.get(*name).is_some_and(Value::is_string))
    }) {
        return Cols::new(
            &["id", "title", "created"],
            vec![owned("id"), owned("title"), owned("created_at")],
        );
    }
    let kind = ["type", "action"]
        .iter()
        .map(|name| owned(name))
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let when = ["occurred_at", "created_at"]
        .iter()
        .map(|name| owned(name))
        .find(|value| !value.is_empty())
        .unwrap_or_default();
    let state = owned("state");
    Cols::new(
        &["id", "type", "when", "title", "state"],
        vec![
            owned("id"),
            kind,
            when,
            record_title(record).to_string(),
            if state.is_empty() || state == "active" {
                String::new()
            } else {
                format!("[{state}]")
            },
        ],
    )
}

fn flat_columns(record: &Value) -> Cols {
    let Some(fields) = record.as_object() else {
        return Cols::new(&[], Vec::new());
    };
    Cols {
        head: fields.keys().map(|name| printable(name)).collect(),
        cells: fields.values().map(scalar_text).collect(),
    }
}

fn scalar_text(value: &Value) -> String {
    match value {
        Value::Null => "-".into(),
        Value::String(text) => {
            if printable(text) == *text {
                text.clone()
            } else {
                printable(&Value::String(text.clone()).to_string())
            }
        }
        Value::Array(words)
            if words
                .iter()
                .all(|word| !word.is_array() && !word.is_object()) =>
        {
            if words.is_empty() {
                "(none)".into()
            } else {
                words.iter().map(scalar_text).collect::<Vec<_>>().join(", ")
            }
        }
        other => printable(&other.to_string()),
    }
}

fn key_values(document: &Value) -> String {
    let mut pairs = Vec::new();
    flatten("", document, &mut pairs);
    let widest = pairs
        .iter()
        .map(|(name, _)| name.chars().count())
        .max()
        .unwrap_or(0);
    pairs
        .iter()
        .map(|(name, value)| {
            let padding = " ".repeat(widest - name.chars().count());
            format!("{name}{padding}  {value}").trim_end().to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn flatten(prefix: &str, value: &Value, pairs: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (name, inner) in map {
                let name = if prefix.is_empty() {
                    printable(name)
                } else {
                    format!("{prefix}.{}", printable(name))
                };
                flatten(&name, inner, pairs);
            }
        }
        Value::Object(_) => pairs.push((prefix.to_string(), "(none)".into())),
        Value::Array(entries)
            if entries
                .iter()
                .any(|entry| entry.is_array() || entry.is_object()) =>
        {
            for (place, entry) in entries.iter().enumerate() {
                flatten(&format!("{prefix}[{place}]"), entry, pairs);
            }
        }
        scalar => pairs.push((prefix.to_string(), scalar_text(scalar))),
    }
}

fn delivery_answer(delivery: &Value) -> String {
    let status = delivery
        .get("status_code")
        .and_then(Value::as_u64)
        .map(|code| format!("HTTP {code}"));
    let error = delivery
        .get("error")
        .and_then(Value::as_str)
        .filter(|error| Some(*error) != status.as_deref());
    match (status, error) {
        (Some(status), Some(error)) => format!("{status}: {error}"),
        (Some(status), None) => status,
        (None, Some(error)) => error.to_string(),
        (None, None) => "no answer yet".to_string(),
    }
}

fn current_problems(record: &Value) -> String {
    record
        .get("problems")
        .and_then(Value::as_object)
        .map(|problems| {
            let mut pairs: Vec<_> = problems.iter().collect();
            pairs.sort_by_key(|(key, _)| key.as_str());
            pairs
                .iter()
                .map(|(key, message)| format!("{key}: {}", message.as_str().unwrap_or("")))
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_default()
}

fn run_note(run: &Value) -> &str {
    match field(run, "error") {
        "" => field(run, "summary"),
        error => error,
    }
}

pub fn edges_from(
    page: &Value,
    inbound: bool,
    titles: &std::collections::HashMap<String, String>,
) -> String {
    let empty = serde_json::Map::new();
    let map = page.as_object().unwrap_or(&empty);
    let rows: Vec<Vec<String>> = map
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|edge| {
            let other = other_end(edge, inbound);
            vec![
                field(edge, "id").to_string(),
                field(edge, "edge_type").to_string(),
                field(edge, "created_at").to_string(),
                format!("{} {other}", if inbound { "<-" } else { "->" }),
                titles.get(other).cloned().unwrap_or_default(),
            ]
        })
        .collect();
    let mut text = table_with_head(
        &["id", "type", "created", "link", "title"].map(String::from),
        &rows,
    );
    finish(&mut text, map);
    text.join("\n")
}

pub fn other_end(edge: &Value, inbound: bool) -> &str {
    field(edge, if inbound { "from_id" } else { "to_id" })
}

pub fn titles(answer: &Value) -> Vec<(String, String)> {
    named(answer)
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|item| {
            (
                field(item, "id").to_string(),
                record_title(item).to_string(),
            )
        })
        .collect()
}

pub fn body_links(links: &marfa_core::BodyLinks) -> String {
    let named = |target: &marfa_core::BodyTarget| match target {
        marfa_core::BodyTarget::Item { id } => id.clone(),
        marfa_core::BodyTarget::Pending => "pending: not yet looked up on the server".into(),
        marfa_core::BodyTarget::Missing => "missing: names no item".into(),
        marfa_core::BodyTarget::Ambiguous => "ambiguous: names more than one item".into(),
        marfa_core::BodyTarget::Refused { reason } => format!("refused: {reason}"),
    };
    let lines: Vec<String> = links
        .links
        .iter()
        .chain(&links.embeds)
        .map(|name| {
            format!(
                "{}\t{}",
                printable(&name.text),
                printable(&named(&name.target))
            )
        })
        .collect();
    if lines.is_empty() {
        "the body carries no link or embed of a file".into()
    } else {
        lines.join("\n")
    }
}

pub fn link_parts(parts: &[marfa_core::LinkParts]) -> String {
    if parts.is_empty() {
        return "the text carries no link".into();
    }
    parts
        .iter()
        .map(|link| {
            let mut line = format!(
                "{}-{}\t{}\tname: {}",
                link.start,
                link.end,
                printable(&link.text),
                printable(&link.name.text)
            );
            if let Some(heading) = &link.heading {
                line.push_str(&format!("\theading: {}", printable(&heading.text)));
            }
            if let Some(row) = &link.row {
                line.push_str(&format!("\trow: {}", printable(&row.text)));
            }
            if let Some(alias) = &link.alias {
                line.push_str(&format!("\talias: {}", printable(&alias.text)));
            }
            line
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn link_candidates(answers: &[marfa_core::LinkCandidates]) -> String {
    answers
        .iter()
        .map(|answer| {
            let state = match answer.state {
                marfa_core::LinkState::Bound => "bound",
                marfa_core::LinkState::Ambiguous => "ambiguous",
                marfa_core::LinkState::Unresolved => "unresolved",
            };
            let listed = if answer.candidates.is_empty() {
                "no item the copy holds".to_string()
            } else {
                answer.candidates.join(", ")
            };
            format!(
                "[[{}]]\t{state}\t{}",
                printable(&answer.target),
                printable(&listed)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;

    use super::{
        answered_words, counts, describe, edges_from, printable, printable_lines, snippet_text,
    };
    use marfa_core::{DrainReport, DrainVerdict, Verdict, WriteKind};
    use serde_json::{Value, json};

    pub(crate) fn verdict(kind: WriteKind, verdict: Option<Verdict>) -> DrainVerdict {
        DrainVerdict {
            id: "write".into(),
            kind,
            item_id: Some("item".into()),
            edge_id: None,
            verdict,
            reason: None,
            refusal: None,
            conflicted_copy_id: None,
            refusals: 0,
            replayed: false,
            merged_fields: Vec::new(),
            conflicts: Vec::new(),
        }
    }

    pub(crate) fn pass(answered: usize, held: usize, verdicts: Vec<DrainVerdict>) -> DrainReport {
        DrainReport {
            answered,
            held,
            undelivered: 0,
            unsent: 0,
            unmade: 0,
            unavailable: None,
            limited: false,
            verdicts,
            stopped: None,
            refused_by: None,
            unclaimed_sources: Vec::new(),
            retry_after_seconds: None,
        }
    }

    #[test]
    fn an_item_is_titled_by_its_display_name_where_it_carries_one() {
        let titled = |display: Value| {
            super::record_title(&json!({
                "properties": { "title": "A title" },
                "display": display,
            }))
            .to_string()
        };
        assert_eq!(titled(json!({ "name": "Ada Lovelace" })), "Ada Lovelace");
        assert_eq!(titled(json!({ "name": null })), "");
    }

    #[test]
    fn an_item_answered_with_no_display_is_named_by_the_rule() {
        let named = |type_id: &str, properties: Value| {
            let rows =
                super::named(&json!({"data": [{"type": type_id, "properties": properties}]}));
            rows["data"][0]["display"]["name"].clone()
        };
        assert_eq!(
            named("core.note", json!({"body": "## Trip **plan**\nMonday"})),
            "Trip plan"
        );
        assert_eq!(
            named("core.file", json!({"filename": "scan.pdf"})),
            "scan.pdf"
        );
        // A highlight's passage is never its name.
        assert_eq!(
            named("core.highlight", json!({"text": "a passage"})),
            Value::Null
        );
        let edges = json!({"data": [{"edge_type": "attached-to", "properties": {}}]});
        assert_eq!(super::named(&edges), edges);
    }

    #[test]
    fn a_folder_says_a_stopped_pass_without_the_queue_words() {
        let mut report = pass(0, 0, Vec::new());
        assert_eq!(
            super::folder_stopped(&report),
            None,
            "the witness: nothing stopped"
        );
        report.stopped = Some(
            "the server refused the credential, so every queued write is blocked and the drain stopped; 2 row(s) parked".into(),
        );
        let said = super::folder_stopped(&report).expect("a stopped pass is said");
        assert!(said.contains("refused the credential"), "{said}");
        for word in ["queue", "write", "drain", "parked"] {
            assert!(!said.contains(word), "{word} in {said}");
        }
    }

    #[test]
    fn a_folder_says_a_pass_in_words_about_changes_and_the_device_keeps_the_queue_words() {
        let mut report = pass(
            4,
            2,
            vec![
                verdict(WriteKind::CreateItem, Some(Verdict::Accepted)),
                verdict(WriteKind::UpdateItem, Some(Verdict::Accepted)),
            ],
        );
        report.unsent = 1;
        report.unmade = 1;
        report.undelivered = 3;
        report.unavailable = Some("the server is away".into());
        report.unclaimed_sources = vec!["crm".into()];
        let said = [
            vec![super::folder_counts(&report)],
            super::folder_undelivered(&report, "the next push")
                .into_iter()
                .collect(),
            super::folder_unclaimed(&report),
        ]
        .concat()
        .join("\n");
        assert_eq!(
            said,
            "the server answered 4 change(s), creating 1 item(s); 2 more held back until the change each follows is answered, 1 settled without being sent, 1 that could not be sent because the request could not be made\n\
             3 change(s) not delivered, waiting for the next push: the server is away\n\
             this credential's key does not claim the source crm, so each new item naming it waits; they are sent on the first push after the key claims it"
        );
        for word in ["queue", "drain", "write", "verdict", "_item"] {
            assert!(!said.contains(word), "{word}: {said}");
        }
        // The witness: the device's words for the same report name them.
        let device = [
            vec![super::counts(&report)],
            super::undelivered(&report).into_iter().collect(),
            super::unclaimed(&report),
        ]
        .concat()
        .join("\n");
        assert!(
            device.contains("write(s)") && device.contains("drain"),
            "{device}"
        );
    }

    #[test]
    fn a_pass_says_what_the_server_answered_and_how_many_items_that_created() {
        let report = pass(
            4,
            0,
            vec![
                verdict(WriteKind::CreateItem, Some(Verdict::Accepted)),
                verdict(WriteKind::CreateItem, Some(Verdict::Accepted)),
                verdict(WriteKind::CreateItem, Some(Verdict::Refused)),
                verdict(WriteKind::UpdateItem, Some(Verdict::Accepted)),
            ],
        );
        assert_eq!(
            answered_words(&report),
            "the server answered 4 write(s), creating 2 item(s)"
        );
        assert_eq!(
            counts(&report),
            "the server answered 4 write(s), creating 2 item(s)"
        );
        assert_eq!(
            counts(&pass(1, 0, vec![verdict(WriteKind::UpdateItem, None)])),
            "the server answered 1 write(s)"
        );
    }

    #[test]
    fn held_writes_are_said_as_waiting_on_a_write_with_no_answer_yet() {
        let said = counts(&pass(1101, 12377, Vec::new()));
        assert_eq!(
            said,
            "the server answered 1101 write(s); 12377 more held back until the write each follows is answered"
        );
        assert!(!said.contains("held 12377"), "{said}");
    }

    #[test]
    fn an_item_read_for_its_files_reading_shows_it() {
        let text = describe(&json!({
            "item": {"id": "f1", "type": "core.file"},
            "reading": {"state": "not_read", "reason": "encrypted"},
        }))
        .unwrap();
        assert!(text.contains("reading.state   not_read"), "{text}");
        assert!(text.contains("reading.reason  encrypted"), "{text}");
    }

    #[test]
    fn a_page_of_table_rows_shows_each_rows_values() {
        let text = describe(&json!({"data":[
            {"id":"r1","values":{"amount":12.5,"memo":"Coffee"},"updated_at":"2026-10-03T09:30:00.000Z"},
            {"id":"r2","values":{},"updated_at":"2026-10-03T09:31:00.000Z"},
        ], "next_cursor":null}))
        .unwrap();
        assert!(
            text.contains(r#"{"amount":12.5,"memo":"Coffee"}"#),
            "{text}"
        );
        assert!(text.contains("r2"), "{text}");
    }

    #[test]
    fn summary_lists_show_the_name_and_version_needed_for_an_action() {
        let row = json!({"id":"item-one", "type":"core.note", "version":3, "name":"Shopping list", "source":"notes", "created_at":"2026-01-01T00:00:00Z"});
        let text = describe(&json!({"data":[row], "next_cursor":null})).unwrap();
        assert!(text.contains("Shopping list"));
        assert!(text.contains("v3"));
    }

    #[test]
    fn counts_are_drawn_with_a_column_for_each_status_group() {
        let text = describe(&json!({"counts":[
            {"id":"one","total":3,"status_groups":{"not_started":1,"in_progress":0,"completed":2,"canceled":0}},
            {"id":"two","total":4}
        ]}))
        .unwrap();
        let rows: Vec<Vec<&str>> = text
            .lines()
            .map(|l| l.split_whitespace().collect())
            .collect();
        assert_eq!(
            rows[0],
            [
                "id",
                "total",
                "not",
                "started",
                "in",
                "progress",
                "completed",
                "canceled"
            ]
        );
        assert_eq!(rows[1], ["one", "3", "1", "0", "2", "0"]);
        assert_eq!(rows[2], ["two", "4", "-", "-", "-", "-"]);
    }

    #[test]
    fn uncertain_bin_batch_reports_unknown_without_continuation() {
        let text = describe(&json!({"purged":1,"failures":[{"id":"one","message":"Refresh before retrying", "details":{"write_outcome":"unknown"}}], "next_cursor":"unsafe"})).unwrap();
        assert!(text.contains("1 items deleted"));
        assert!(text.contains("deletion could not be confirmed"));
        assert!(!text.contains("--cursor"));
    }

    #[test]
    fn an_item_in_the_bin_is_drawn_as_an_item_not_a_bin_summary() {
        let text = describe(&super::named(&json!({"data":[{"id":"item-one", "type":"core.note", "version":3, "state":"trashed", "properties":{"title":"Shopping list"}, "created_at":"2026-01-01T00:00:00Z", "updated_at":"2026-01-02T00:00:00Z", "trashed_at":"2026-01-02T00:00:00Z", "tags":[]}], "next_cursor":null}))).unwrap();
        assert!(text.contains("Shopping list"), "{text}");
        assert!(!text.contains("Not recorded"), "{text}");
        assert!(!text.contains("automatic deletion"), "{text}");
    }

    #[test]
    fn item_versions_show_number_time_writer_and_title() {
        let text = describe(&super::named(&json!({"data":[
            {"id":"snap-2", "item_id":"item-one", "version":2, "type":"core.note", "tier":"library", "occurred_at":"2026-01-01T00:00:00Z", "source_id":null, "writer":{"kind":"key", "id":"k1", "name":"CRM sync"}, "created_at":"2026-01-03T10:00:00.000Z", "properties":{"title":"Second"}},
            {"id":"snap-1", "item_id":"item-one", "version":1, "type":"core.note", "tier":"library", "occurred_at":"2026-01-01T00:00:00Z", "source_id":null, "writer":null, "created_at":"2026-01-02T09:00:00.000Z", "properties":{"title":"First"}}
        ], "next_cursor":null}))).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let cells = |line: &str| {
            line.split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            cells(lines[0]),
            ["version", "written", "writer", "title"].map(String::from),
            "{text}"
        );
        assert_eq!(
            cells(lines[1]),
            [
                "v2",
                "2026-01-03T10:00:00.000Z",
                "CRM",
                "sync",
                "(key)",
                "Second"
            ]
            .map(String::from),
            "{text}"
        );
        assert_eq!(
            cells(lines[2]),
            ["v1", "2026-01-02T09:00:00.000Z", "Not", "recorded", "First"].map(String::from),
            "{text}"
        );
        assert!(!text.contains("snap-"), "{text}");
    }

    #[test]
    fn bin_lists_show_deletion_identity_version_and_retention() {
        let text = describe(&json!({"data":[{"id":"item-one", "type":"core.note", "version":3, "name":"Shopping list", "trashed_at":"2026-01-02T00:00:00Z", "eligible_for_deletion_at":"2026-02-01T00:00:00Z", "trashed_by":{"name":"Notes app"}}], "next_cursor":null, "retention_days":30})).unwrap();
        for word in [
            "Shopping list",
            "v3",
            "Notes app",
            "2026-01-02",
            "retention: 30 days",
            "eligible from 2026-02-01T00:00:00Z",
        ] {
            assert!(text.contains(word), "missing {word}: {text}");
        }
        assert!(
            describe(&json!({"data":[], "next_cursor":null, "retention_days":0}))
                .unwrap()
                .contains("retention: automatic deletion off")
        );
    }

    #[test]
    fn a_snippet_prints_as_the_text_it_was_cut_from() {
        assert_eq!(
            snippet_text(
                "&lt;b&gt;<mark>numbat</mark>&lt;/b&gt; &amp;lt; &amp; &quot;q&quot; &#39;p&#39; &lt;mark&gt;"
            ),
            "<b>numbat</b> &lt; & \"q\" 'p' <mark>"
        );
    }

    #[test]
    fn drain_exit_distinguishes_undelivered_held_and_credential_stopped() {
        use crate::error::Exit;
        let mut report = marfa_core::DrainReport {
            answered: 0,
            held: 1,
            undelivered: 0,
            unsent: 0,
            unmade: 0,
            unavailable: None,
            limited: false,
            verdicts: Vec::new(),
            stopped: None,
            refused_by: None,
            unclaimed_sources: Vec::new(),
            retry_after_seconds: None,
        };
        assert_eq!(super::drain_exit(&report), Exit::Done);
        report.undelivered = 1;
        assert_eq!(super::drain_exit(&report), Exit::Environment);
        report.stopped = Some("credential refused".into());
        assert_eq!(super::drain_exit(&report), Exit::Credential);
    }

    #[test]
    fn a_page_with_a_cursor_names_how_to_continue() {
        let text = describe(&json!({
            "data": [{"id": "i1", "type": "core.note", "created_at": "2026-01-01T00:00:00Z"}],
            "next_cursor": "c2",
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  type       when\ni1  core.note  2026-01-01T00:00:00Z\nmore: --cursor c2"
        );
    }

    #[test]
    fn the_last_page_names_no_cursor() {
        let text = describe(&json!({"data": [], "next_cursor": null})).unwrap();
        assert_eq!(text, "(none)");
    }

    #[test]
    fn an_occurrence_leads_with_when_it_falls() {
        let text = describe(&super::named(&json!({
            "data": [{
                "starts_at": "2026-01-02T09:00:00Z",
                "ends_at": "2026-01-02T10:00:00Z",
                "item": {"id": "e1", "type": "core.event", "properties": {"title": "Standup"}},
            }],
            "next_cursor": null,
            "window": {},
            "scan": {},
        })))
        .unwrap();
        assert_eq!(
            text,
            "when                                          id  type        title\n\
             2026-01-02T09:00:00Z to 2026-01-02T10:00:00Z  e1  core.event  Standup"
        );
    }

    #[test]
    fn a_lookup_names_the_tombstones_beside_the_rows() {
        let tombstone = json!({
            "key": "v2",
            "purged_at": "2026-01-01T00:00:00.000Z",
            "settled_at": "2026-01-02T00:00:00.000Z",
        });
        let text = describe(&json!({
            "data": [{"id": "i1", "type": "user.issue", "created_at": "2026-01-01T00:00:00Z"}],
            "tombstones": [tombstone],
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  type        when\n\
             i1  user.issue  2026-01-01T00:00:00Z\n\
             tombstone  v2  purged 2026-01-01T00:00:00.000Z  settled 2026-01-02T00:00:00.000Z"
        );
        let purged_only = describe(&json!({"data": [], "tombstones": [tombstone]})).unwrap();
        assert_eq!(
            purged_only,
            "tombstone  v2  purged 2026-01-01T00:00:00.000Z  settled 2026-01-02T00:00:00.000Z"
        );
        let moved = describe(&json!({"data": [tombstone]})).unwrap();
        assert_eq!(moved, purged_only);
    }

    #[test]
    fn a_search_hit_leads_with_its_score() {
        let text = describe(&super::named(&json!({
            "data": [{
                "item": {"id": "n1", "type": "core.note", "properties": {"title": "Wombat"}},
                "relevance_score": 1.5,
            }],
            "next_cursor": null,
        })))
        .unwrap();
        assert_eq!(
            text,
            "score    id  type       title\n  1.500  n1  core.note  Wombat"
        );
        let text = describe(&super::named(&json!({
            "data": [{
                "item": {"id": "c1", "type": "core.conversation", "properties": {"title": "Chat"}},
                "relevance_score": 1.0,
                "row": {"table": "messages", "id": "r1", "column": "text"},
            }],
            "next_cursor": null,
        })))
        .unwrap();
        assert_eq!(
            text,
            "score    id  type               title  row\n  1.000  c1  core.conversation  Chat   row r1 in messages"
        );
    }

    fn edge(id: &str, source: &str, target: &str) -> serde_json::Value {
        json!({
            "id": id,
            "from_id": source,
            "to_id": target,
            "edge_type": "references",
            "properties": {},
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z",
            "version": 1,
        })
    }

    #[test]
    fn an_items_edges_name_the_other_end_and_what_it_is_called() {
        let page = json!({
            "data": [edge("e1", "a", "b"), edge("e2", "a", "c")],
            "next_cursor": null,
        });
        let titles = HashMap::from([("b".to_string(), "Wombat".to_string())]);
        assert_eq!(
            edges_from(&page, false, &titles),
            "id  type        created               link  title\n\
             e1  references  2026-01-01T00:00:00Z  -> b  Wombat\n\
             e2  references  2026-01-01T00:00:00Z  -> c"
        );
        assert_eq!(
            edges_from(&page, true, &HashMap::new()),
            "id  type        created               link\n\
             e1  references  2026-01-01T00:00:00Z  <- a\n\
             e2  references  2026-01-01T00:00:00Z  <- a"
        );
    }

    #[test]
    fn an_edge_names_both_ends_where_no_item_is_the_point_of_view() {
        let text = describe(&json!({"edge": edge("e1", "a", "b"), "acknowledged": false})).unwrap();
        assert_eq!(text, "e1  references  2026-01-01T00:00:00Z  a -> b");
    }

    fn edge_type(id: &str, label: &str, count: Option<u64>) -> serde_json::Value {
        let mut found = json!({
            "id": id,
            "label": label,
            "reverse_label": label,
            "description": "An edge type.",
            "cardinality": "many-to-many",
            "from_type_constraints": ["*"],
            "to_type_constraints": ["*"],
            "cascade_on_delete": "orphan",
            "written_from": "from",
            "property_schema": {},
            "shipped": true,
        });
        if let Some(count) = count {
            found["count"] = json!(count);
        }
        found
    }

    #[test]
    fn edge_types_show_each_count_when_the_answer_carries_one() {
        let counted = describe(&json!({
            "data": [
                edge_type("about", "About", Some(12)),
                edge_type("parent-of", "Children", Some(0)),
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            counted,
            "id         title     count\n\
             about      About     12\n\
             parent-of  Children  0"
        );
        let plain = describe(&json!({
            "data": [edge_type("about", "About", None)],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(plain, "id     title\nabout  About");
    }

    #[test]
    fn a_door_that_answers_only_ok_reads_as_done() {
        assert_eq!(describe(&json!({"ok": true})).unwrap(), "done");
    }

    #[test]
    fn a_listing_lines_up_its_columns_and_leaves_out_empty_ones() {
        let text = describe(&json!({
            "data": [
                {"id": "core.bookmark", "label": "Bookmark", "fields": {}, "version": 1},
                {"id": "core.entity.person", "label": "Person", "fields": {}, "version": 1},
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "id                  title\n\
             core.bookmark       Bookmark\n\
             core.entity.person  Person"
        );
    }

    #[test]
    fn a_person_is_called_by_its_name() {
        let text = describe(&super::named(&json!({
            "data": [{
                "id": "p1",
                "type": "core.entity.person",
                "created_at": "2026-01-01T00:00:00Z",
                "properties": {"name": "Ada"},
            }],
            "next_cursor": null,
        })))
        .unwrap();
        assert_eq!(
            text,
            "id  type                when                  title\n\
             p1  core.entity.person  2026-01-01T00:00:00Z  Ada"
        );
    }

    #[test]
    fn a_connector_shows_its_source_name_and_last_run() {
        let text = describe(&json!({
            "data": [
                {
                    "id": "c1", "key_id": "k1", "source": "github", "name": "Issues",
                    "last_run": {
                        "id": "r1", "connector_id": "c1", "outcome": "failed",
                        "started_at": "2026-01-01T00:00:00Z",
                        "finished_at": "2026-01-01T00:01:00Z",
                        "summary": null, "error": "rate limited",
                    },
                },
                {"id": "c2", "key_id": "k1", "source": "linear", "name": "Tickets", "last_run": null},
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  source  name     last run   finished              note          host sandbox\n\
             c1  github  Issues   failed     2026-01-01T00:01:00Z  rate limited  unreported\n\
             c2  linear  Tickets  never run                                      unreported"
        );
    }

    #[test]
    fn an_agreement_shows_its_item_and_leaves_the_record_to_json() {
        let text = describe(&json!({
            "data": [
                {"item_id": "i1", "waiting": true, "record": {"issue": 4}, "updated_at": "2026-01-01T00:00:00Z"},
                {"item_id": "i2", "waiting": false, "record": {}, "updated_at": "2026-01-02T00:00:00Z"},
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "item  waiting  updated\n\
             i1    yes      2026-01-01T00:00:00Z\n\
             i2    no       2026-01-02T00:00:00Z"
        );
    }

    #[test]
    fn a_connector_shows_its_current_problems_by_key() {
        let text = describe(&json!({
            "data": [
                {
                    "id": "c1", "key_id": "k1", "source": "github", "name": "Issues",
                    "last_run": null,
                    "problems": {"feed": "Feed unavailable", "auth": "Token expired"},
                },
                {"id": "c2", "key_id": "k1", "source": "linear", "name": "Tickets", "last_run": null, "problems": {}},
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  source  name     last run   host sandbox  problems\n\
             c1  github  Issues   never run  unreported    auth: Token expired; feed: Feed unavailable\n\
             c2  linear  Tickets  never run  unreported"
        );
    }

    #[test]
    fn current_problems_are_in_key_order_not_in_the_order_of_their_messages() {
        let record = json!({"problems": {"feed-2": "b", "feed": "a", "a b": "c"}});
        assert_eq!(
            crate::output::current_problems(&record),
            "a b: c; feed: a; feed-2: b"
        );
    }

    #[test]
    fn a_connector_host_shows_its_name_link_last_look_and_connectors() {
        let text = describe(&json!({
            "data": [
                {
                    "id": "h1", "name": "Studio", "linked": true, "link_expires_at": null,
                    "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
                    "last_seen_at": "2026-01-02T00:00:00Z",
                    "connectors": [
                        {"plugin": "github", "version": "1.0.0", "key_minted": true},
                        {"plugin": "rss", "version": "1.0.0", "key_minted": false},
                    ],
                },
                {
                    "id": "h2", "name": "Spare\u{1b}[2J", "linked": false,
                    "link_expires_at": "2026-01-01T00:10:00Z",
                    "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
                    "last_seen_at": null, "connectors": [],
                },
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  name            linked  last looked           connectors\n\
             h1  Studio          yes     2026-01-02T00:00:00Z  github, rss\n\
             h2  Spare\\u{1b}[2J  no      never                 none"
        );
    }

    #[test]
    fn a_delivery_shows_its_status_event_attempts_and_last_answer() {
        use serde_json::Value;
        let delivery = |id: &str, status: &str, code: Value, attempt: u64, error: Value| {
            json!({
                "id": id, "webhook_id": "w1", "event_type": "item.created",
                "status": status, "status_code": code, "attempt": attempt,
                "succeeded": status == "succeeded", "error": error,
                "created_at": "2026-01-01T00:00:00Z",
            })
        };
        let text = describe(&json!({
            "data": [
                delivery("d1", "failed", json!(503), 9, json!("Max attempts reached")),
                delivery("d2", "failed", json!(404), 1, json!("HTTP 404")),
                delivery("d3", "failed", Value::Null, 2, json!("The receiver could not be reached.")),
                delivery("d4", "succeeded", json!(204), 1, Value::Null),
                delivery("d5", "pending", Value::Null, 0, Value::Null),
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  status     event         attempts    answer\n\
             d1  failed     item.created  9 attempts  HTTP 503: Max attempts reached\n\
             d2  failed     item.created  1 attempt   HTTP 404\n\
             d3  failed     item.created  2 attempts  The receiver could not be reached.\n\
             d4  succeeded  item.created  1 attempt   HTTP 204\n\
             d5  pending    item.created  0 attempts  no answer yet"
        );
    }

    #[test]
    fn housekeeping_jobs_read_as_columns_with_the_cadence_in_words() {
        let job = |name: &str, every: u64, outcome: serde_json::Value| {
            json!({
                "name": name, "interval_seconds": every, "next_run_at": "2026-01-01T01:00:00.000Z",
                "running_since": null, "last_started_at": null,
                "last_finished_at": "2026-01-01T00:00:00.000Z", "last_outcome": outcome,
                "last_error": null, "last_result": {"deleted": 2},
            })
        };
        let text = describe(&json!({"data": [
            job("trash-purge", 86_400, json!("succeeded")),
            job("blob-replicate", 60, json!("succeeded")),
            job("enrichment-sweep", 30, json!(null)),
        ]}))
        .unwrap();
        assert_eq!(
            text,
            "name              every  next run                  last run                            result\n\
             trash-purge       1 d    2026-01-01T01:00:00.000Z  succeeded 2026-01-01T00:00:00.000Z  {\"deleted\":2}\n\
             blob-replicate    1 min  2026-01-01T01:00:00.000Z  succeeded 2026-01-01T00:00:00.000Z  {\"deleted\":2}\n\
             enrichment-sweep  30 s   2026-01-01T01:00:00.000Z                                      {\"deleted\":2}"
        );
    }

    #[test]
    fn settings_tags_stores_and_batches_read_as_columns_too() {
        let settings = describe(&json!({"data": [
            {"key": "audit_retention_days", "value": 90, "default": 90, "stored": null, "rule": "r", "together": []},
            {"key": "cors_origins", "value": ["https://a.example"], "default": [], "stored": ["https://a.example"], "rule": "r", "together": []},
        ], "rules": [], "start_only": [
            {"name": "MARFA_PORT", "description": "d", "secret": false, "set": true},
            {"name": "MARFA_KEY_SALT", "description": "d", "secret": true, "set": false},
        ]}))
        .unwrap();
        assert_eq!(
            settings,
            "key                   value              from\n\
             audit_retention_days  90                 default\n\
             cors_origins          https://a.example  stored\n\
             \n\
             start-only      value\n\
             MARFA_PORT      (set)\n\
             MARFA_KEY_SALT  (not set)"
        );
        let secret = |key: &str, set: bool| json!({"key": key, "value": null, "default": null, "stored": null, "rule": "r", "secret": true, "set": set, "together": []});
        let mut unreadable = secret("backup_secret", false);
        unreadable["unreadable"] = json!(true);
        let settings = describe(&json!({"data": [
            secret("webhook_secret", true),
            secret("heartbeat_url", false),
            unreadable,
            {"key": "trash_retention_days", "value": 60, "default": 60, "stored": "soon", "rule": "r", "secret": false, "unreadable": true, "together": []},
        ], "rules": [], "start_only": []}))
        .unwrap();
        assert_eq!(
            settings,
            "key                   value      from\n\
             webhook_secret        (set)      stored\n\
             heartbeat_url         (not set)  default\n\
             backup_secret         (not set)  unreadable\n\
             trash_retention_days  60         unreadable"
        );
        assert_eq!(
            describe(&json!({"data": [{"tag": "work", "count": 3}, {"tag": "home", "count": 12}], "next_cursor": null})).unwrap(),
            "tag   items\nwork  3\nhome  12"
        );
        let stores = describe(&json!({"data": [{
            "id": "s1", "kind": "disk", "locator": "/data/blobs",
            "attached_at": "2026-01-01T00:00:00.000Z", "detached_at": null,
        }], "next_cursor": null, "min_copies": 1}))
        .unwrap();
        assert_eq!(
            stores,
            "id  kind  where        attached\ns1  disk  /data/blobs  2026-01-01T00:00:00.000Z"
        );
        let refused = describe(&json!({"data": [
            {"id": "s1", "kind": "disk", "locator": "/data/blobs",
             "attached_at": "2026-01-01T00:00:00.000Z", "detached_at": null, "error": null},
            {"id": "s2", "kind": "s3", "locator": "s3://marfa/files",
             "attached_at": "2026-01-02T00:00:00.000Z", "detached_at": null,
             "error": "The object store cannot be used."},
        ], "next_cursor": null, "min_copies": 1}))
        .unwrap();
        assert_eq!(
            refused,
            "id  kind  where             attached                  error\n\
             s1  disk  /data/blobs       2026-01-01T00:00:00.000Z\n\
             s2  s3    s3://marfa/files  2026-01-02T00:00:00.000Z  The object store cannot be used."
        );
        let batches = describe(&json!({"data": [
            {"id": "b2", "at": "2026-01-02T00:00:00.000Z", "rows": 2, "undoes": "b1"},
            {"id": "b1", "at": "2026-01-01T00:00:00.000Z", "rows": 1, "undoes": null},
        ], "next_cursor": null}))
        .unwrap();
        assert_eq!(
            batches,
            "id  at                        rows  undoes\n\
             b2  2026-01-02T00:00:00.000Z  2     b1\n\
             b1  2026-01-01T00:00:00.000Z  1"
        );
    }

    #[test]
    fn a_document_reads_as_name_and_value_lines() {
        let text = describe(&json!({
            "id": "i1", "type": "core.note", "version": 2, "trashed_at": null,
            "tags": ["a", "b"], "properties": {"title": "Soup", "steps": [], "meta": {"n": 1}},
            "edges": [{"id": "e1"}],
        }))
        .unwrap();
        assert_eq!(
            text,
            "id                 i1\n\
             type               core.note\n\
             version            2\n\
             trashed_at         -\n\
             tags               a, b\n\
             properties.title   Soup\n\
             properties.steps   (none)\n\
             properties.meta.n  1\n\
             edges[0].id        e1"
        );
    }

    #[test]
    fn server_text_in_a_listing_or_table_is_shown_escaped() {
        let hostile = "a\u{1b}]0;x\u{7}\u{1b}[2K\u{85}\u{202e}b\u{2066}c";
        let rows = json!({ "data": [
            { "id": "1", "type": "core.note", "properties": { "title": hostile } },
            { "id": "2", "type": "core.note", "properties": { "body": hostile } },
            { "name": hostile, "count": 1, "tag": hostile },
        ], "next_cursor": hostile });
        let shown = describe(&rows).unwrap();
        assert!(shown.contains("a\\u{1b}]0;x"), "{shown}");
        for text in [&shown, &describe(&json!({ "tags": [hostile] })).unwrap()] {
            assert!(
                !text.chars().any(|c| c != '\n'
                    && (c.is_control()
                        || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))),
                "{text:?}"
            );
        }
    }

    #[test]
    fn a_text_that_could_move_the_cursor_is_shown_escaped_in_a_document() {
        let text = describe(&json!({"name": "a\u{1b}[2Kb", "note": "two\nlines"})).unwrap();
        assert!(!text.contains('\u{1b}'), "{text}");
        assert!(
            text.contains("\\u001b") || text.contains("\\u{1b}"),
            "{text}"
        );
        assert_eq!(text.lines().count(), 2, "{text}");
    }

    #[test]
    fn an_app_grant_shows_its_name_when_it_was_approved_and_its_vendors() {
        let text = describe(&json!({
            "data": [
                {"id": "g1", "kind": "app", "client_id": "c1", "client_name": "Reader",
                 "origins": [], "scopes": ["core.note:read"], "vendors": ["app.reader", "app.sync"],
                 "status": "active",
                 "granted_at": "2026-10-03T09:30:00.000Z", "last_used_at": null},
                {"id": "g2", "kind": "app", "client_id": "c2", "client_name": null,
                 "origins": [], "scopes": [], "vendors": [], "status": "active",
                 "granted_at": "2026-10-04T09:30:00.000Z", "last_used_at": null},
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  name    approved                  vendors\n\
             g1  Reader  2026-10-03T09:30:00.000Z  app.reader, app.sync\n\
             g2  -       2026-10-04T09:30:00.000Z  -"
        );
    }

    #[test]
    fn a_folder_in_the_inventory_shows_its_title_beside_its_id() {
        let text = describe(&json!({
            "data": [
                {"id": "f1", "title": "Home", "created_at": "2026-10-03T09:57:30.610Z"},
                {"id": "f2", "title": "Untitled folder", "created_at": "2026-10-04T09:57:30.610Z"},
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  title            created\n\
             f1  Home             2026-10-03T09:57:30.610Z\n\
             f2  Untitled folder  2026-10-04T09:57:30.610Z"
        );
    }

    #[test]
    fn an_audit_entry_shows_who_acted_and_the_server_by_its_name() {
        let entry = |id: &str, actor: Value| {
            json!({"actor": actor, "id": id, "created_at": "2026-10-03T10:09:45.373Z",
                   "key_id": null, "action": "config.update", "resource_type": "config",
                   "resource_id": null, "client_ip": null, "details": {}})
        };
        let text = describe(&json!({
            "data": [
                entry("a1", json!({"kind": "key", "id": "k1", "name": "CRM sync"})),
                entry("a2", json!({"kind": "server", "id": "server", "name": "Marfa"})),
                entry("a3", Value::Null),
                entry("a4", json!({"kind": "key", "id": "k2", "name": ""})),
            ],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  action         when                      actor\n\
             a1  config.update  2026-10-03T10:09:45.373Z  CRM sync\n\
             a2  config.update  2026-10-03T10:09:45.373Z  Marfa\n\
             a3  config.update  2026-10-03T10:09:45.373Z  no sign-in\n\
             a4  config.update  2026-10-03T10:09:45.373Z  key k2"
        );
    }

    #[test]
    fn a_log_tail_keeps_its_line_breaks_and_escapes_every_other_control_character() {
        assert_eq!(
            printable_lines("ends:\nfirst\n\u{1b}[2Jsecond\r\u{202e}"),
            "ends:\nfirst\n\\u{1b}[2Jsecond\\u{d}\\u{202e}"
        );
        assert_eq!(printable("a\nb"), "a\\u{a}b");
    }

    #[test]
    fn a_connector_run_shows_its_outcome_time_and_summary() {
        let text = describe(&json!({
            "data": [{
                "id": "r1", "connector_id": "c1", "outcome": "succeeded",
                "started_at": "2026-01-01T00:00:00Z",
                "finished_at": "2026-01-01T00:01:00Z",
                "summary": "12 created, 3 updated", "error": null,
            }],
            "next_cursor": null,
        }))
        .unwrap();
        assert_eq!(
            text,
            "id  outcome    finished              note\n\
             r1  succeeded  2026-01-01T00:01:00Z  12 created, 3 updated"
        );
    }
}

/// Escapes each control and bidirectional formatting character as `\u{..}`, so text a server holds cannot move the cursor, erase a line or reorder what follows it.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            if needs_escape(c) {
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// Escape backslashes too so distinct object keys remain distinct.
fn printable_key(name: &str) -> String {
    printable(&name.replace('\\', "\\\\"))
}

pub fn printable_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(printable(text)),
        Value::Array(list) => Value::Array(list.iter().map(printable_value).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(name, held)| (printable_key(name), printable_value(held)))
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn printable_lines(text: &str) -> String {
    text.lines().map(printable).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod printable_tests {
    use super::{printable, printable_value, said};
    use serde_json::json;

    #[test]
    fn two_names_that_differ_only_by_a_control_character_stay_two_entries() {
        let answer = json!({"a\nb": "the real newline", "a\\u{a}b": "the typed escape"});
        let shown = printable_value(&answer);
        assert_eq!(
            shown.as_object().map(serde_json::Map::len),
            Some(2),
            "{shown}"
        );
        let text = said(&answer, |shown| shown.to_string());
        assert!(text.contains("the real newline"), "{text}");
        assert!(text.contains("the typed escape"), "{text}");
        assert!(!text.contains('\n'), "{text:?}");
    }

    #[test]
    fn a_name_with_a_backslash_shows_it_doubled_and_no_two_names_share_a_form() {
        let names = ["a\\b", "a\\\\b", "a\nb", "a\\nb", "a\\u{a}b", "a\\\\u{a}b"];
        let object: serde_json::Map<String, serde_json::Value> = names
            .iter()
            .map(|name| ((*name).to_string(), json!(1)))
            .collect();
        let shown = printable_value(&serde_json::Value::Object(object));
        assert_eq!(
            shown.as_object().map(serde_json::Map::len),
            Some(names.len())
        );
        let keys: Vec<_> = shown.as_object().unwrap().keys().cloned().collect();
        assert!(keys.contains(&"a\\\\b".to_string()), "{keys:?}");
    }

    #[test]
    fn escapes_control_and_bidirectional_characters_and_keeps_the_rest() {
        assert_eq!(printable("a\r\u{1b}[2Kb"), "a\\u{d}\\u{1b}[2Kb");
        assert_eq!(printable("line\nnext\u{85}"), "line\\u{a}next\\u{85}");
        assert_eq!(printable("evil\u{202e}txt.exe"), "evil\\u{202e}txt.exe");
        assert_eq!(printable("x\u{2068}y"), "x\\u{2068}y");
        assert_eq!(printable("Café naïve \u{1F600}"), "Café naïve \u{1F600}");
    }
}

#[cfg(test)]
mod terminal_tests {
    use super::{Terminal, printable, safe};
    use std::io::Write;

    const HOSTILE: &str = "a\u{1b}]0;x\u{7}\u{1b}[2K\r\u{85}\u{9b}31m\u{202e}b\u{2066}c\u{200f}d";

    fn through(text: bool, said: &str) -> String {
        let mut sink = Terminal {
            to: Vec::new(),
            text,
        };
        write!(sink, "{said}").unwrap();
        String::from_utf8(sink.to).unwrap()
    }

    fn bare(text: &str) -> bool {
        !text.chars().any(|c| {
            c != '\n' && c != '\t' && (c.is_control() || printable(&c.to_string()) != c.to_string())
        })
    }

    #[derive(Default)]
    struct Writes(Vec<String>);

    impl Write for Writes {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.push(String::from_utf8_lossy(bytes).into_owned());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_formatted_line_reaches_the_sink_in_one_write() {
        for text in [true, false] {
            let mut sink = Terminal {
                to: Writes::default(),
                text,
            };
            let (dir, place) = ("/one", "synced");
            writeln!(sink, "{dir} is {}", place).unwrap();
            assert_eq!(sink.to.0, ["/one is synced\n"], "text: {text}");
        }
    }

    #[test]
    fn everything_written_for_a_person_shows_stored_text_without_its_controls() {
        let shown = through(true, &format!("title {HOSTILE}\n\tnext"));
        assert!(bare(&shown), "{shown:?}");
        assert!(shown.contains("title a\\u{1b}]0;x\\u{7}"), "{shown}");
        assert!(shown.ends_with("\n\tnext"), "{shown}");
    }

    #[test]
    fn json_passes_unchanged() {
        assert_eq!(through(false, HOSTILE), HOSTILE);
    }

    #[test]
    fn only_the_colours_the_binary_draws_are_let_through() {
        let drawn = "\u{1b}[1;31mbad\u{1b}[0m";
        assert_eq!(safe(drawn), drawn);
        let forged = "\u{1b}[8mhidden\u{1b}[1;3\u{1b}[1m";
        let shown = safe(forged);
        assert!(shown.starts_with("\\u{1b}[8mhidden"), "{shown}");
        assert!(shown.ends_with("\\u{1b}[1;3\u{1b}[1m"), "{shown}");
        assert_eq!(shown.matches('\u{1b}').count(), 1, "{shown}");
    }
}
