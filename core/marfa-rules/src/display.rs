//! An item's name and preview, read from its properties and its type's effective display hints.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::iter::{Enumerate, Peekable};

use serde_json::{Map, Value};

const NAME_POINTS: usize = 120;
const PREVIEW_POINTS: usize = 240;
const SETEXT_POINTS: usize = 1_000;
const BODY_PROPERTY: &str = "body";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemDisplay {
    /// None where no name field holds text, so each app chooses its own word.
    pub name: Option<String>,
    /// The body's text with Markdown removed, from after the headings it starts with; None where nothing is left beyond them and the line the item is named by.
    pub preview: Option<String>,
}

/// The name `display` gives, without building the preview.
pub fn display_name(
    properties: &Map<String, Value>,
    title_field: Option<&str>,
    body_field: Option<&str>,
    name_from_body: bool,
) -> Option<String> {
    name(properties, title_field, body_field, name_from_body).map(|named| named.text)
}

pub fn display(
    properties: &Map<String, Value>,
    title_field: Option<&str>,
    body_field: Option<&str>,
    name_from_body: bool,
) -> ItemDisplay {
    let named = name(properties, title_field, body_field, name_from_body);
    let body_property = body_field.unwrap_or(BODY_PROPERTY);
    let preview = properties
        .get(body_property)
        .and_then(Value::as_str)
        .and_then(|body| {
            let skipped = named
                .as_ref()
                .filter(|named| named.field == body_property)
                .map(|named| named.line);
            preview(body, skipped)
        });
    ItemDisplay {
        name: named.map(|named| named.text),
        preview,
    }
}

/// From the effective `display_hints.title_field`, then `title`, then `name`; none where none holds text.
pub fn title_name(properties: &Map<String, Value>, title_field: Option<&str>) -> Option<String> {
    let mut tried: Vec<&str> = Vec::with_capacity(3);
    [title_field, Some("title"), Some("name")]
        .into_iter()
        .flatten()
        .find_map(|field| {
            if tried.contains(&field) {
                return None;
            }
            tried.push(field);
            plain_name(properties.get(field)?.as_str()?).map(|(_, text)| text)
        })
}

/// The name of a part named after its host: the edge type's label, a space and the host's name.
pub fn part_name(label: &str, host_name: &str) -> Option<String> {
    let mut plain = Plain::new(NAME_POINTS);
    plain.push_str(label);
    plain.push(' ');
    plain.push_str(host_name);
    plain.finish()
}

/// A part named after its host. Its name comes from no line of its body, so the preview leaves none out for the name.
pub fn part_display(
    properties: &Map<String, Value>,
    body_field: Option<&str>,
    label: &str,
    host_name: &str,
) -> ItemDisplay {
    ItemDisplay {
        name: part_name(label, host_name),
        preview: properties
            .get(body_field.unwrap_or(BODY_PROPERTY))
            .and_then(Value::as_str)
            .and_then(|body| preview(body, None)),
    }
}

struct Named<'a> {
    field: &'a str,
    line: usize,
    text: String,
}

/// The body properties are left out where the type's `name_from_body` is false.
fn name<'a>(
    properties: &Map<String, Value>,
    title_field: Option<&'a str>,
    body_field: Option<&'a str>,
    name_from_body: bool,
) -> Option<Named<'a>> {
    let body = |field: Option<&'a str>| field.filter(|_| name_from_body);
    let candidates = [
        (title_field, false),
        (Some("title"), false),
        (Some("name"), false),
        (body(body_field), true),
        (body(Some(BODY_PROPERTY)), true),
        (body(Some("text")), true),
        (Some("filename"), false),
        (Some("url"), false),
        (Some("address"), false),
    ];
    let mut tried: Vec<&str> = Vec::with_capacity(candidates.len());
    candidates.into_iter().find_map(|(field, markdown)| {
        let field = field?;
        if tried.contains(&field) {
            return None;
        }
        tried.push(field);
        let value = properties.get(field)?.as_str()?;
        let (line, text) = if markdown {
            markdown_name(value)
        } else {
            plain_name(value)
        }?;
        Some(Named { field, line, text })
    })
}

fn plain_name(value: &str) -> Option<(usize, String)> {
    let (at, line) = lines(value)
        .enumerate()
        .find(|(_, line)| line.chars().any(|c| !c.is_whitespace()))?;
    let mut plain = Plain::new(NAME_POINTS);
    plain.push_str(line);
    plain.finish().map(|text| (at, text))
}

fn markdown_name(value: &str) -> Option<(usize, String)> {
    let notes = Notes::new(value);
    for (at, line) in Markdown::new(value) {
        let mut plain = Plain::new(NAME_POINTS);
        line.write(&mut plain, &notes);
        if plain.seen {
            return plain.finish().map(|text| (at, text));
        }
    }
    None
}

const LINE_BREAKS: [char; 4] = ['\n', '\r', '\u{2028}', '\u{2029}'];

#[derive(Clone)]
struct Lines<'a> {
    rest: Option<&'a str>,
}

fn lines(text: &str) -> Lines<'_> {
    Lines { rest: Some(text) }
}

impl<'a> Iterator for Lines<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let rest = self.rest?;
        let Some(at) = rest.find(LINE_BREAKS) else {
            self.rest = None;
            return Some(rest);
        };
        let width = if rest[at..].starts_with("\r\n") {
            2
        } else {
            rest[at..].chars().next().map_or(1, char::len_utf8)
        };
        self.rest = Some(&rest[at + width..]);
        Some(&rest[..at])
    }
}

/// Control characters read as spaces, whitespace runs collapsed, ends trimmed, cut at `limit` code points. It stops taking text past `limit`, so a long body is not read to its end.
struct Plain {
    text: String,
    points: usize,
    space: bool,
    /// Whether it was given anything but whitespace, a control character included.
    seen: bool,
    limit: usize,
}

impl Plain {
    fn new(limit: usize) -> Self {
        Plain {
            text: String::new(),
            points: 0,
            space: false,
            seen: false,
            limit,
        }
    }

    fn full(&self) -> bool {
        self.points > self.limit
    }

    fn push(&mut self, c: char) {
        if self.full() {
            return;
        }
        self.seen |= !c.is_whitespace();
        let c = if c.is_control() { ' ' } else { c };
        if c.is_whitespace() {
            self.space = self.points > 0;
            return;
        }
        if self.space {
            self.text.push(' ');
            self.points += 1;
            self.space = false;
        }
        self.text.push(c);
        self.points += 1;
    }

    fn push_str(&mut self, text: &str) {
        for c in text.chars() {
            if self.full() {
                return;
            }
            self.push(c);
        }
    }

    fn finish(self) -> Option<String> {
        if self.points == 0 {
            return None;
        }
        if !self.full() {
            return Some(self.text);
        }
        let cut = self
            .text
            .char_indices()
            .nth(self.limit - 1)
            .map_or(self.text.len(), |(at, _)| at);
        Some(format!("{}…", &self.text[..cut]))
    }
}

/// Lines up to and including the index `skipped` are left out, and so are the headings before the first text.
fn preview(text: &str, skipped: Option<usize>) -> Option<String> {
    let mut plain = Plain::new(PREVIEW_POINTS);
    let notes = Notes::new(text);
    let mut markdown = Markdown::new(text);
    markdown.skip_headings = true;
    while !plain.full() {
        let Some((at, line)) = markdown.next() else {
            break;
        };
        if skipped.is_some_and(|skipped| at <= skipped) {
            continue;
        }
        line.write(&mut plain, &notes);
        plain.push(' ');
        markdown.skip_headings &= plain.points == 0;
    }
    plain.finish()
}

enum Line<'a> {
    Code(&'a str),
    Text(&'a str),
    /// A table row, its cells split at the pipes that are not escaped or in code.
    Cells(Vec<String>),
}

impl Line<'_> {
    fn write(&self, out: &mut Plain, notes: &Notes) {
        match self {
            Line::Code(line) => out.push_str(line),
            Line::Text(line) => inline(line, out, notes),
            Line::Cells(cells) => {
                for cell in cells {
                    inline(cell, out, notes);
                    out.push(' ');
                }
            }
        }
    }
}

/// The footnote labels a text defines on the lines `Markdown` reads as text, case folded, read on the first reference that asks.
struct Notes<'a> {
    text: &'a str,
    defined: OnceCell<HashSet<String>>,
}

impl<'a> Notes<'a> {
    fn new(text: &'a str) -> Self {
        Notes {
            text,
            defined: OnceCell::new(),
        }
    }

    fn defines(&self, label: &str) -> bool {
        self.defined
            .get_or_init(|| Markdown::definitions(self.text))
            .contains(&fold(label))
    }
}

fn fold(label: &str) -> String {
    label.chars().flat_map(char::to_lowercase).collect()
}

/// The label of a footnote definition that opens `content`, `[^label]:`.
fn footnote_definition(content: &str) -> Option<&str> {
    let rest = content.strip_prefix("[^")?;
    let close = rest.find(']')?;
    let label = &rest[..close];
    (footnote_label(label) && rest[close + 1..].starts_with(':')).then_some(label)
}

fn footnote_label(label: &str) -> bool {
    !label.is_empty() && !label.contains(|c: char| c.is_whitespace() || c == '[')
}

/// The index of the line that closes the front matter `text` opens with, where every line between reads as YAML.
fn front_matter_end(text: &str) -> Option<usize> {
    let mut rest = lines(text.strip_prefix('\u{feff}').unwrap_or(text));
    if rest.next()? != "---" || rest.clone().next()?.is_empty() {
        return None;
    }
    for (at, line) in rest.enumerate() {
        if line == "---" {
            return Some(at + 1);
        }
        if !yaml_line(line) {
            return None;
        }
    }
    None
}

/// A blank or indented line, a comment, a list item or a `key:` line.
fn yaml_line(line: &str) -> bool {
    if line.starts_with([' ', '\t', '#']) || line.chars().all(char::is_whitespace) {
        return true;
    }
    if line
        .strip_prefix('-')
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    {
        return true;
    }
    line.match_indices(':')
        .find(|&(at, _)| {
            let rest = &line[at + 1..];
            rest.is_empty() || rest.starts_with(' ')
        })
        .is_some_and(|(at, _)| at > 0)
}

struct Markdown<'a> {
    lines: Peekable<Enumerate<Lines<'a>>>,
    fence: Option<(char, usize)>,
    /// Inside a footnote definition, which runs on over the indented lines after its first.
    footnote: bool,
    /// Inside a table, whose rows follow its delimiter row.
    table: bool,
    /// Set while the lines of headings are passed over.
    skip_headings: bool,
    /// Inside a paragraph, a quote's or a list item's included, so no later line of it opens a setext heading.
    paragraph: bool,
    /// Where set, the labels of the footnote definitions read.
    labels: Option<HashSet<String>>,
}

impl<'a> Markdown<'a> {
    fn new(text: &'a str) -> Self {
        let mut lines = lines(text).enumerate().peekable();
        if let Some(end) = front_matter_end(text) {
            lines.nth(end);
        }
        Markdown {
            lines,
            fence: None,
            footnote: false,
            table: false,
            skip_headings: false,
            paragraph: false,
            labels: None,
        }
    }

    /// The case folded labels of the footnote definitions on the lines that are not in a fence, front matter or another definition.
    fn definitions(text: &'a str) -> HashSet<String> {
        let mut markdown = Markdown::new(text);
        markdown.labels = Some(HashSet::new());
        while markdown.next().is_some() {}
        markdown.labels.unwrap_or_default()
    }
}

impl<'a> Iterator for Markdown<'a> {
    type Item = (usize, Line<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let (at, line) = self.lines.next()?;
            let in_table = std::mem::take(&mut self.table);
            let paragraph = std::mem::take(&mut self.paragraph);
            let content = line.trim_start_matches(char::is_whitespace);
            if let Some((mark, length)) = self.fence {
                if closes_fence(content, mark, length) {
                    self.fence = None;
                    continue;
                }
                return Some((at, Line::Code(line)));
            }
            if self.footnote {
                if content.is_empty() || line.starts_with("    ") || line.starts_with('\t') {
                    continue;
                }
                self.footnote = false;
            }
            if let Some(opened) = opens_fence(content) {
                self.fence = Some(opened);
                continue;
            }
            if let Some(label) = footnote_definition(content) {
                if let Some(labels) = &mut self.labels {
                    labels.insert(fold(label));
                }
                self.footnote = true;
                continue;
            }
            if self.skip_headings {
                if heading(content).is_some() {
                    continue;
                }
                if !paragraph
                    && !(in_table && line.contains('|'))
                    && let Some(underline) = setext_underline(line, self.lines.clone())
                {
                    self.lines.nth(underline - at - 1);
                    continue;
                }
            }
            if is_reference(content) {
                self.paragraph = paragraph;
                continue;
            }
            if is_break(content) {
                continue;
            }
            let text = strip_blocks(content);
            if in_table && text.contains('|') {
                self.table = true;
                return Some((at, Line::Cells(cells(text))));
            }
            let next = self.lines.peek().map(|&(_, next)| next);
            if let Some(header) = table_header(text, next) {
                self.lines.next();
                self.table = true;
                return Some((at, Line::Cells(header)));
            }
            let indented_code = !paragraph && unindented(line).is_none();
            self.paragraph = !text.is_empty() && !indented_code;
            return Some((at, Line::Text(text)));
        }
    }
}

/// The cells of `text` where `next` is the delimiter row that makes it a table's header.
fn table_header(text: &str, next: Option<&str>) -> Option<Vec<String>> {
    if !text.contains('|') {
        return None;
    }
    let header = cells(text);
    (next.and_then(|next| delimiter_columns(strip_blocks(next))) == Some(header.len()))
        .then_some(header)
}

/// The line after at most three spaces; none where it is indented further.
fn unindented(line: &str) -> Option<&str> {
    let content = line.trim_start_matches(' ');
    (line.len() - content.len() <= 3 && !content.starts_with('\t')).then_some(content)
}

fn is_underline(line: &str) -> bool {
    unindented(line).is_some_and(|content| {
        let marks = content.trim_end_matches([' ', '\t']);
        ['=', '-']
            .iter()
            .any(|&mark| !marks.is_empty() && marks.chars().all(|c| c == mark))
    })
}

/// Whether `line`, which is no underline, ends the paragraph above it.
fn ends_paragraph(line: &str, next: Option<&str>) -> bool {
    let content = line.trim_start_matches(char::is_whitespace);
    // CommonMark lets a list item end a paragraph only where it holds text and is a bullet or numbered 1.
    let item = || {
        list_marker(content).is_some_and(|rest| {
            let number = &content[..content.len() - rest.len() - 1];
            !rest.trim().is_empty() && (number.is_empty() || number.parse() == Ok(1_u32))
        })
    };
    content.is_empty()
        || heading(content).is_some()
        || opens_fence(content).is_some()
        || footnote_definition(content).is_some()
        || unindented(line).is_some() && (is_break(content) || content.starts_with('>') || item())
        || table_header(strip_blocks(content), next).is_some()
}

/// The index of the line that underlines the paragraph `first` opens. It looks no further than `SETEXT_POINTS`, so a long paragraph is not read to its end.
fn setext_underline(first: &str, mut rest: Peekable<Enumerate<Lines>>) -> Option<usize> {
    let content = unindented(first)?;
    let next = rest.peek().map(|&(_, next)| next);
    if list_marker(content).is_some() || is_reference(content) || ends_paragraph(first, next) {
        return None;
    }
    let counted = |line: &str| line.chars().take(SETEXT_POINTS + 1).count();
    let mut points = counted(first);
    while points <= SETEXT_POINTS {
        let (at, line) = rest.next()?;
        if is_underline(line) {
            return Some(at);
        }
        if ends_paragraph(line, rest.peek().map(|&(_, next)| next)) {
            return None;
        }
        points += counted(line);
    }
    None
}

/// A row's cells, split at the pipes that are neither escaped nor in a code span.
fn cells(row: &str) -> Vec<String> {
    let chars: Vec<char> = row.trim().chars().collect();
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut at = usize::from(chars.first() == Some(&'|'));
    let mut closed = at == chars.len();
    while at < chars.len() {
        closed = false;
        match chars[at] {
            '\\' if chars.get(at + 1) == Some(&'|') => {
                cell.push('|');
                at += 2;
            }
            '\\' if at + 1 < chars.len() => {
                cell.extend(&chars[at..at + 2]);
                at += 2;
            }
            '`' => {
                let length = run_at(&chars, at, '`');
                let end = closing_run(&chars, at + length, length)
                    .map_or(at + length, |close| close + length);
                let span: String = chars[at..end].iter().collect();
                cell.push_str(&span.replace("\\|", "|"));
                at = end;
            }
            '|' => {
                cells.push(std::mem::take(&mut cell));
                closed = true;
                at += 1;
            }
            c => {
                cell.push(c);
                at += 1;
            }
        }
    }
    if !closed {
        cells.push(cell);
    }
    cells
}

/// The column count of a delimiter row, none where `row` is not one.
fn delimiter_columns(row: &str) -> Option<usize> {
    let row = row.trim();
    if !row.contains('|') {
        return None;
    }
    let row = row.strip_prefix('|').unwrap_or(row);
    let row = row.strip_suffix('|').unwrap_or(row);
    let mut columns = 0;
    for cell in row.split('|') {
        let dashes = cell.trim().trim_start_matches(':').trim_end_matches(':');
        if dashes.is_empty() || !dashes.chars().all(|c| c == '-') {
            return None;
        }
        columns += 1;
    }
    Some(columns)
}

fn run_of(text: &str, mark: char) -> usize {
    text.chars().take_while(|&c| c == mark).count()
}

fn opens_fence(content: &str) -> Option<(char, usize)> {
    ['`', '~'].into_iter().find_map(|mark| {
        let length = run_of(content, mark);
        (length >= 3).then_some((mark, length))
    })
}

fn closes_fence(content: &str, mark: char, length: usize) -> bool {
    let content = content.trim_end_matches(char::is_whitespace);
    content.chars().count() >= length && content.chars().all(|c| c == mark)
}

fn is_break(content: &str) -> bool {
    let mut marks = content.chars().filter(|c| !c.is_whitespace());
    match marks.next() {
        Some('=') => content
            .trim_end_matches(char::is_whitespace)
            .chars()
            .all(|c| c == '='),
        Some(first @ ('-' | '*' | '_')) => {
            let mut count = 1;
            marks.all(|c| {
                count += 1;
                c == first
            }) && count >= 3
        }
        _ => false,
    }
}

fn is_reference(content: &str) -> bool {
    let Some(rest) = content.strip_prefix('[') else {
        return false;
    };
    let Some(close) = rest.find("]:") else {
        return false;
    };
    close > 0
        && !rest[..close].contains(']')
        && rest[close + 2..].chars().any(|c| !c.is_whitespace())
}

fn marker<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(prefix)?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(rest)
}

/// The text after a heading's marker, one to six `#` and then whitespace or the line's end.
fn heading(line: &str) -> Option<&str> {
    let hashes = run_of(line, '#');
    if !(1..=6).contains(&hashes) {
        return None;
    }
    marker(line, &line[..hashes])
}

fn list_marker(line: &str) -> Option<&str> {
    if let Some(rest) = ["-", "*", "+"].iter().find_map(|m| marker(line, m)) {
        return Some(rest);
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if !(1..=9).contains(&digits) {
        return None;
    }
    let rest = &line[digits..];
    marker(rest, ".").or_else(|| marker(rest, ")"))
}

/// The rest of `line` after a callout's `[!type]` marker and its `+` or `-`.
fn callout_marker(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("[!")?;
    let close = rest.find(']')?;
    let kind = &rest[..close];
    if kind.is_empty()
        || !kind
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    {
        return None;
    }
    let rest = &rest[close + 1..];
    let rest = rest.strip_prefix(['+', '-']).unwrap_or(rest);
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(rest)
}

fn strip_blocks(mut line: &str) -> &str {
    let mut quoted = false;
    loop {
        line = line.trim_start_matches(char::is_whitespace);
        if let Some(rest) = line.strip_prefix('>') {
            line = rest;
            quoted = true;
            continue;
        }
        if quoted && let Some(rest) = callout_marker(line) {
            line = rest;
            quoted = false;
            continue;
        }
        if let Some(rest) = heading(line) {
            let rest = rest.trim_end_matches(char::is_whitespace);
            let kept = rest.trim_end_matches('#');
            return if kept.is_empty() || kept.ends_with(char::is_whitespace) {
                kept
            } else {
                rest
            };
        }
        if let Some(rest) = list_marker(line) {
            let rest = rest.trim_start_matches(char::is_whitespace);
            line = ["[ ]", "[x]", "[X]"]
                .iter()
                .find_map(|box_| marker(rest, box_))
                .unwrap_or(rest);
            continue;
        }
        return line;
    }
}

fn find(chars: &[char], from: usize, needle: &[char]) -> Option<usize> {
    (from..chars.len().saturating_sub(needle.len() - 1)).find(|&at| chars[at..].starts_with(needle))
}

fn link_end(chars: &[char], open: usize) -> Option<(usize, usize, usize)> {
    let close = find(chars, open + 1, &[']'])?;
    let closer = match chars.get(close + 1)? {
        '(' => ')',
        '[' => ']',
        _ => return None,
    };
    let end = find(chars, close + 2, &[closer])?;
    Some((open + 1, close, end + 1))
}

fn autolink_end(chars: &[char], open: usize) -> Option<usize> {
    let scheme = chars[open + 1..]
        .iter()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        .count();
    if !(2..=32).contains(&scheme) || !chars[open + 1].is_ascii_alphabetic() {
        return None;
    }
    if chars.get(open + 1 + scheme) != Some(&':') {
        return None;
    }
    let mut at = open + 2 + scheme;
    while let Some(&c) = chars.get(at) {
        match c {
            '>' => return Some(at),
            '<' => return None,
            c if c.is_whitespace() => return None,
            _ => at += 1,
        }
    }
    None
}

fn run_at(chars: &[char], at: usize, mark: char) -> usize {
    chars[at..].iter().take_while(|&&c| c == mark).count()
}

fn closing_run(chars: &[char], from: usize, length: usize) -> Option<usize> {
    let mut at = from;
    while at < chars.len() {
        if chars[at] != '`' {
            at += 1;
            continue;
        }
        let run = run_at(chars, at, '`');
        if run == length {
            return Some(at);
        }
        at += run;
    }
    None
}

fn word(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric())
}

/// Whether `c` is a letter, digit or underscore, which `==` between does not open or close a highlight.
fn in_word(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || *c == '_')
}

fn inline(text: &str, out: &mut Plain, notes: &Notes) {
    let chars: Vec<char> = text.chars().collect();
    inline_chars(&chars, out, notes);
}

/// The text and length of the character reference at the start of `chars`. The Markdown parser holds the entity table, so it decides what a reference is.
fn reference(chars: &[char]) -> Option<(String, usize)> {
    let name = chars[1..]
        .iter()
        .take(32)
        .take_while(|c| c.is_ascii_alphanumeric() || **c == '#')
        .count();
    if name == 0 || chars.get(name + 1) != Some(&';') {
        return None;
    }
    let source: String = chars[..name + 2].iter().collect();
    let decoded: String = pulldown_cmark::Parser::new(&source)
        .filter_map(|event| match event {
            pulldown_cmark::Event::Text(text) => Some(text.into_string()),
            _ => None,
        })
        .collect();
    (decoded != source).then_some((decoded, name + 2))
}

/// The index of the `==` that closes a highlight whose text starts at `from`.
fn highlight_close(chars: &[char], from: usize) -> Option<usize> {
    let mut at = from;
    while at < chars.len() {
        match chars[at] {
            '\\' => at += 2,
            '`' => {
                let length = run_at(chars, at, '`');
                at = closing_run(chars, at + length, length)
                    .map_or(at + length, |close| close + length);
            }
            '=' => {
                let length = run_at(chars, at, '=');
                if length == 2 && !chars[at - 1].is_whitespace() && !in_word(chars.get(at + 2)) {
                    return Some(at);
                }
                at += length;
            }
            _ => at += 1,
        }
    }
    None
}

fn inline_chars(chars: &[char], out: &mut Plain, notes: &Notes) {
    let mut at = 0;
    while at < chars.len() && !out.full() {
        let c = chars[at];
        let next = chars.get(at + 1);
        match c {
            '\\' if next.is_some_and(char::is_ascii_punctuation) => {
                out.push(chars[at + 1]);
                at += 2;
            }
            '`' => {
                let length = run_at(chars, at, '`');
                match closing_run(chars, at + length, length) {
                    Some(close) => {
                        chars[at + length..close].iter().for_each(|&c| out.push(c));
                        at = close + length;
                    }
                    None => {
                        (0..length).for_each(|_| out.push('`'));
                        at += length;
                    }
                }
            }
            '!' if chars[at + 1..].starts_with(&['[', '[']) => {
                match find(chars, at + 3, &[']', ']']) {
                    Some(end) => at = end + 2,
                    None => {
                        out.push('!');
                        at += 1;
                    }
                }
            }
            '[' if next == Some(&'[') => match find(chars, at + 2, &[']', ']']) {
                Some(end) => {
                    let inner = &chars[at + 2..end];
                    let shown = inner
                        .iter()
                        .position(|&c| c == '|')
                        .map_or(inner, |bar| &inner[bar + 1..]);
                    shown.iter().for_each(|&c| out.push(c));
                    at = end + 2;
                }
                None => {
                    out.push('[');
                    at += 1;
                }
            },
            '!' if next == Some(&'[') => match link_end(chars, at + 1) {
                Some((_, _, after)) => at = after,
                None => {
                    out.push('!');
                    at += 1;
                }
            },
            '[' if next == Some(&'^') => {
                let close = find(chars, at + 2, &[']']);
                let label: Option<String> =
                    close.map(|close| chars[at + 2..close].iter().collect());
                match close.zip(label) {
                    Some((close, label)) if footnote_label(&label) && notes.defines(&label) => {
                        at = close + 1;
                    }
                    _ => {
                        out.push('[');
                        at += 1;
                    }
                }
            }
            '[' => match link_end(chars, at) {
                Some((start, close, after)) => {
                    inline_chars(&chars[start..close], out, notes);
                    at = after;
                }
                None => {
                    out.push('[');
                    at += 1;
                }
            },
            '<' => match autolink_end(chars, at) {
                Some(close) => {
                    chars[at + 1..close].iter().for_each(|&c| out.push(c));
                    at = close + 1;
                }
                None => {
                    out.push('<');
                    at += 1;
                }
            },
            '&' => match reference(&chars[at..]) {
                Some((decoded, length)) => {
                    out.push_str(&decoded);
                    at += length;
                }
                None => {
                    out.push('&');
                    at += 1;
                }
            },
            '=' => {
                let length = run_at(chars, at, '=');
                let opens = length == 2
                    && chars.get(at + 2).is_some_and(|c| !c.is_whitespace())
                    && !in_word(at.checked_sub(1).and_then(|before| chars.get(before)));
                match opens.then(|| highlight_close(chars, at + 2)).flatten() {
                    Some(close) => {
                        inline_chars(&chars[at + 2..close], out, notes);
                        at = close + 2;
                    }
                    None => {
                        (0..length).for_each(|_| out.push('='));
                        at += length;
                    }
                }
            }
            '*' | '_' | '~' => {
                let length = run_at(chars, at, c);
                let removed = if length >= 2 {
                    true
                } else if c == '~' {
                    false
                } else {
                    let before = at.checked_sub(1).and_then(|b| chars.get(b));
                    word(before) != word(chars.get(at + 1))
                };
                if !removed {
                    (0..length).for_each(|_| out.push(c));
                }
                at += length;
            }
            _ => {
                out.push(c);
                at += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;
    use crate::catalog::Catalog;
    use crate::wire::WireType;

    const SHARED: &str = include_str!("../../../conformance/fixtures/item-display.json");

    #[derive(Deserialize)]
    struct Shared {
        types: Vec<Value>,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    struct Case {
        description: String,
        r#type: String,
        properties: Map<String, Value>,
        name: Option<String>,
        preview: Option<String>,
    }

    fn catalog(types: &[Value]) -> Catalog {
        let mut listed = crate::builtin::catalog().unwrap();
        for registered in types {
            let mut row = registered.clone();
            row["version"] = Value::from(0);
            listed
                .types
                .push(serde_json::from_value::<WireType>(row).unwrap());
        }
        Catalog::from_wire(&listed.types, None)
    }

    #[test]
    fn names_and_previews_every_shared_case() {
        let shared: Shared = serde_json::from_str(SHARED).unwrap();
        let catalog = catalog(&shared.types);
        let mut failed = Vec::new();
        for case in &shared.cases {
            let got = catalog.display(&case.r#type, &case.properties);
            let want = ItemDisplay {
                name: case.name.clone(),
                preview: case.preview.clone(),
            };
            if got != want {
                failed.push(format!("{}: got {got:?}, want {want:?}", case.description));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
    }

    #[test]
    fn names_every_shared_case_without_building_the_preview() {
        let shared: Shared = serde_json::from_str(SHARED).unwrap();
        let catalog = catalog(&shared.types);
        let mut failed = Vec::new();
        for case in &shared.cases {
            let got = catalog.display_name(&case.r#type, &case.properties);
            if got != case.name {
                failed.push(format!(
                    "{}: got {got:?}, want {:?}",
                    case.description, case.name
                ));
            }
        }
        assert!(failed.is_empty(), "{}", failed.join("\n"));
        let long = "x".repeat(300);
        let properties = serde_json::json!({ "body": "Note", "title": "T" });
        let shown = part_display(properties.as_object().unwrap(), None, "Comment On", &long);
        assert_eq!(part_name("Comment On", &long), shown.name);
        assert_eq!(shown.name.unwrap().chars().count(), NAME_POINTS);
    }

    #[test]
    fn passes_over_values_that_are_not_strings() {
        let properties = serde_json::json!({
            "title": {}, "name": 17, "body": [], "text": null, "filename": " document.pdf "
        });
        let shown = display(properties.as_object().unwrap(), None, None, true);
        assert_eq!(shown.name.as_deref(), Some("document.pdf"));
        assert_eq!(shown.preview, None);
    }

    #[test]
    fn names_an_unknown_type_by_the_fallback_fields() {
        let catalog = catalog(&[]);
        let properties = serde_json::json!({ "body": "Fallback\nrest" });
        let shown = catalog.display("user.nothing-registered", properties.as_object().unwrap());
        assert_eq!(shown.name.as_deref(), Some("Fallback"));
        assert_eq!(shown.preview.as_deref(), Some("rest"));
    }

    #[test]
    fn stops_reading_a_long_body_once_the_preview_is_full() {
        let body = format!("{}\n{}", "a ".repeat(200), "b".repeat(1_000_000));
        let properties = serde_json::json!({ "title": "T", "body": body });
        let shown = display(properties.as_object().unwrap(), None, None, true);
        let preview = shown.preview.unwrap();
        assert_eq!(preview.chars().count(), PREVIEW_POINTS);
        assert!(preview.ends_with('…'));
        assert!(preview.starts_with("a a a"));
    }

    #[test]
    fn stops_reading_a_long_body_after_front_matter_and_a_table() {
        let body = format!(
            "---\ntitle: x\n---\n| a | b |\n|---|---|\n{}",
            "| 1 | 2 |\n".repeat(100_000)
        );
        let properties = serde_json::json!({ "title": "T", "body": body });
        let preview = display(properties.as_object().unwrap(), None, None, true)
            .preview
            .unwrap();
        assert_eq!(preview.chars().count(), PREVIEW_POINTS);
        assert!(preview.starts_with("a b 1 2 1 2"));
        assert!(preview.ends_with('…'));
    }

    #[test]
    fn looks_for_an_underline_no_further_than_its_bound() {
        let underline = |body: &str| {
            let mut rest = lines(body).enumerate().peekable();
            let (_, first) = rest.next().unwrap();
            setext_underline(first, rest)
        };
        assert_eq!(underline("word\nword\n===\n"), Some(2));
        assert_eq!(
            underline(&format!("{}===\n", "word\n".repeat(100_000))),
            None
        );
    }

    #[test]
    fn reads_untidy_markup_within_the_limit_and_without_panicking() {
        #[rustfmt::skip]
        let pieces = [
            "|", "\\", "`", "=", "==", "&", "#", ";", "[", "]", "^", ">", "-", "---", ":", "\n", "\r\n",
            "!", "*", "_", "~", "x", "1", " ", "    ", "\t", "[^1]", "[^1]:", "[!n]", "k: ", "| a |", "|-|",
            "&#x20;", "&amp;", "\u{2028}", "é", "\u{1F600}", "\u{feff}", "# ", "===", "- ", "1. ", "2. ",
            "```", "\n\n", "\r",
        ];
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut draw = |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % bound as u64) as usize
        };
        for _ in 0..30_000 {
            let body: String = (0..draw(40)).map(|_| pieces[draw(pieces.len())]).collect();
            let properties = serde_json::json!({ "body": body });
            let shown = display(properties.as_object().unwrap(), None, None, draw(2) == 0);
            if let Some(preview) = shown.preview {
                assert!(preview.chars().count() <= PREVIEW_POINTS, "{body:?}");
                assert!(!preview.is_empty(), "{body:?}");
            }
        }
    }
}
