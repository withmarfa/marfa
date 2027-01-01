//! A body's links and embeds, read as Obsidian shows them.

use std::borrow::Cow;
use std::iter::Peekable;
use std::ops::Range;

use serde::Serialize;

/// An id as the server mints one, in its hyphenated form.
pub fn is_id(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

pub fn closes_front_matter(line: &str) -> bool {
    line.trim_end_matches([' ', '\t', '\r', '\n']) == "---"
}

/// What was typed inside `[[ ]]`, and the name it is read as: what comes before a `|` or `#`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed {
    pub raw: String,
    pub name: String,
}

impl Typed {
    pub fn new(raw: &str) -> Typed {
        let raw = raw.trim();
        Typed {
            raw: raw.to_string(),
            name: raw[split(raw, false).name].to_string(),
        }
    }
}

/// With `escaped`, the backslash of a `\|` is part of the bar, so it ends no name or heading.
/// The name runs to the first `|` or `#`; where `#` comes first, a heading runs to the next `|`; an alias follows the first `|`. Each is trimmed, and an empty heading or alias is none.
struct Split {
    name: Range<usize>,
    heading: Option<Range<usize>>,
    alias: Option<Range<usize>>,
}

fn split(inner: &str, escaped: bool) -> Split {
    let present =
        |range: Range<usize>| Some(trimmed(inner, range)).filter(|range| !range.is_empty());
    let before_bar = |bar: usize| bar - usize::from(escaped && inner[..bar].ends_with('\\'));
    let Some(at) = inner.find(['|', '#']) else {
        return Split {
            name: trimmed(inner, 0..inner.len()),
            heading: None,
            alias: None,
        };
    };
    if inner.as_bytes()[at] == b'|' {
        return Split {
            name: trimmed(inner, 0..before_bar(at)),
            heading: None,
            alias: present(at + 1..inner.len()),
        };
    }
    let name = trimmed(inner, 0..at);
    match inner[at + 1..].find('|').map(|bar| at + 1 + bar) {
        Some(bar) => Split {
            name,
            heading: present(at + 1..before_bar(bar)),
            alias: present(bar + 1..inner.len()),
        },
        None => Split {
            name,
            heading: present(at + 1..inner.len()),
            alias: None,
        },
    }
}

fn trimmed(text: &str, range: Range<usize>) -> Range<usize> {
    let part = &text[range.clone()];
    let start = range.start + (part.len() - part.trim_start().len());
    let end = range.end - (part.len() - part.trim_end().len());
    if start >= end {
        range.start..range.start
    } else {
        start..end
    }
}

struct Bracketed {
    whole: Range<usize>,
    inner: Range<usize>,
    embed: bool,
    /// Whether it sits in a table cell and holds a `\|`, which it reads as `|`.
    escaped: bool,
}

impl Bracketed {
    fn read<'a>(&self, body: &'a str) -> Cow<'a, str> {
        read_bars(&body[self.inner.clone()], self.escaped)
    }
}

fn read_bars(written: &str, escaped: bool) -> Cow<'_, str> {
    if escaped {
        Cow::Owned(written.replace("\\|", "|"))
    } else {
        Cow::Borrowed(written)
    }
}

/// The last `[[` before a `]]` on a line opens it, so a bracket left open never takes in the link after it.
/// Found with code and comments blanked, so a `]]` in a code span closes nothing.
fn bracketed(body: &str) -> Vec<Bracketed> {
    let text = without_code(body);
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut cells = TableCells::of(body);
    let mut open: Option<usize> = None;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'[' if bytes.get(at + 1) == Some(&b'[') => {
                open = Some(at);
                at += 2;
            }
            b']' if bytes.get(at + 1) == Some(&b']') && open.is_some() => {
                let start = open.take().expect("checked above");
                let embed = start > 0 && bytes[start - 1] == b'!';
                let inner = start + 2..at;
                let escaped = body[inner.clone()].contains("\\|") && cells.holds(start);
                found.push(Bracketed {
                    whole: if embed { start - 1 } else { start }..at + 2,
                    inner,
                    embed,
                    escaped,
                });
                at += 2;
            }
            b'\n' => {
                open = None;
                at += 1;
            }
            _ => at += 1,
        }
    }
    found
}

fn link_brackets(body: &str) -> impl Iterator<Item = Bracketed> {
    bracketed(body).into_iter().filter(|found| !found.embed)
}

/// A link in a body that names another item.
pub struct BodyLink {
    /// The text between its brackets, trimmed, as read: what the link is bound and recorded by.
    pub target: String,
    /// The same text as it is written.
    pub written: String,
}

/// Links naming another item, in order and once for each way they read; a heading-only link is no edge.
pub fn body_links(body: &str) -> Vec<BodyLink> {
    let mut found: Vec<BodyLink> = Vec::new();
    for bracket in link_brackets(body) {
        let read = bracket.read(body);
        let target = read.trim();
        if !target.is_empty()
            && !target.starts_with('#')
            && !found.iter().any(|held| held.target == target)
        {
            found.push(BodyLink {
                target: target.to_string(),
                written: body[bracket.inner].trim().to_string(),
            });
        }
    }
    found
}

pub fn links(body: &str) -> Vec<String> {
    body_links(body)
        .into_iter()
        .map(|link| link.target)
        .collect()
}

/// A link in a text, as `link_parts` reads it. Every position is a range of
/// UTF-16 code units in the text, as an editor counts them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkParts {
    pub text: String,
    pub start: u64,
    pub end: u64,
    /// The text between the brackets, trimmed, with `\|` in a table cell read as `|`: what a link is bound by.
    pub target: String,
    /// What the link names. Empty for a link to a heading of the same text.
    pub name: LinkPart,
    pub heading: Option<LinkPart>,
    /// The row a `#^` names, in place of a heading: `[[item#^row]]`.
    pub row: Option<LinkPart>,
    pub alias: Option<LinkPart>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkPart {
    /// As read, so a `\|` in the alias of a table-cell link is `|`; `start` and `end` place it as written.
    pub text: String,
    pub start: u64,
    pub end: u64,
}

/// Every link in `text` in order, repeats and heading-only links included.
pub fn link_parts(text: &str) -> Vec<LinkParts> {
    let mut units = Utf16::new(text);
    let mut found = Vec::new();
    for bracket in link_brackets(text) {
        let Bracketed {
            whole,
            inner,
            escaped,
            ..
        } = bracket;
        let content = &text[inner.clone()];
        let target = trimmed(content, 0..content.len());
        if target.is_empty() {
            continue;
        }
        let parts = split(content, escaped);
        let base = inner.start;
        let start = units.at(whole.start);
        let mut part = |range: Range<usize>| LinkPart {
            text: read_bars(&content[range.clone()], escaped).into_owned(),
            start: units.at(base + range.start),
            end: units.at(base + range.end),
        };
        let (heading, row) = match parts.heading {
            Some(range) if content[range.clone()].starts_with('^') => (
                None,
                Some(trimmed(content, range.start + 1..range.end)).filter(|row| !row.is_empty()),
            ),
            heading => (heading, None),
        };
        let name = part(parts.name);
        let heading = heading.map(&mut part);
        let row = row.map(&mut part);
        let alias = parts.alias.map(&mut part);
        found.push(LinkParts {
            text: text[whole.clone()].to_string(),
            start,
            end: units.at(whole.end),
            target: read_bars(&content[target], escaped).into_owned(),
            name,
            heading,
            row,
            alias,
        });
    }
    found
}

struct Utf16<'a> {
    text: &'a str,
    byte: usize,
    unit: u64,
}

impl<'a> Utf16<'a> {
    fn new(text: &'a str) -> Utf16<'a> {
        Utf16 {
            text,
            byte: 0,
            unit: 0,
        }
    }

    fn at(&mut self, byte: usize) -> u64 {
        debug_assert!(byte >= self.byte, "offsets are asked in order");
        self.unit += self.text[self.byte..byte].encode_utf16().count() as u64;
        self.byte = byte;
        self.unit
    }
}

pub fn render_link(target: &str) -> String {
    format!("[[{target}]]")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Embed {
    /// `![[name]]`, the name before any `|` or `#`, with `\|` read as `|` in
    /// a table cell.
    Named { raw: String, name: String },
    /// `![alt](path)`, the path as `local` reads it.
    Path { raw: String, path: String },
    /// `![alt](a b.png)`: a raw space ends a Markdown path, so what the parentheses hold is kept whole.
    Spaced { raw: String, path: String },
}

impl Embed {
    pub fn raw(&self) -> &str {
        match self {
            Embed::Named { raw, .. } | Embed::Path { raw, .. } | Embed::Spaced { raw, .. } => raw,
        }
    }
}

pub fn embeds(body: &str) -> Vec<Embed> {
    let text = without_code(body);
    let mut named = bracketed(body)
        .into_iter()
        .filter(|found| found.embed)
        .peekable();
    let mut found: Vec<Embed> = Vec::new();
    let mut at = 0usize;
    while let Some(start) = text[at..].find("![") {
        let open = at + start;
        let rest = &text[open + 2..];
        while named
            .next_if(|bracket| bracket.whole.start < open)
            .is_some()
        {}
        let (embed, used) = if rest.starts_with('[') {
            match named.next_if(|bracket| bracket.whole.start == open) {
                Some(bracket) => {
                    let name = Typed::new(&bracket.read(body)).name;
                    let embed = (!name.is_empty()).then(|| Embed::Named {
                        raw: body[bracket.whole.clone()].to_string(),
                        name,
                    });
                    (embed, bracket.whole.len())
                }
                None => (None, 3),
            }
        } else {
            match image(rest) {
                Some(Image::Path(path, length)) => {
                    let used = 2 + length;
                    let path = (!is_address(&path)).then(|| local(&path));
                    let embed = path
                        .filter(|path| !path.is_empty())
                        .map(|path| Embed::Path {
                            raw: body[open..open + used].to_string(),
                            path,
                        });
                    (embed, used)
                }
                Some(Image::Spaced(path, length)) => {
                    let used = 2 + length;
                    let embed = (!is_address(&path)).then(|| Embed::Spaced {
                        raw: body[open..open + used].to_string(),
                        path: local(&path),
                    });
                    (embed, used)
                }
                None => (None, 2),
            }
        };
        if let Some(embed) = embed
            && !found.contains(&embed)
        {
            found.push(embed);
        }
        at = open + used;
    }
    found
}

struct TableCells<'a> {
    text: &'a str,
    cells: Option<Peekable<std::vec::IntoIter<Range<usize>>>>,
}

impl<'a> TableCells<'a> {
    fn of(text: &'a str) -> TableCells<'a> {
        TableCells { text, cells: None }
    }

    fn holds(&mut self, at: usize) -> bool {
        let text = self.text;
        let cells = self
            .cells
            .get_or_insert_with(|| table_cells_of(text).into_iter().peekable());
        while cells.next_if(|cell| cell.end <= at).is_some() {}
        cells.peek().is_some_and(|cell| cell.contains(&at))
    }
}

/// Read from the raw body: a blanked code span would change what a header row says, and so whether a table is one.
fn table_cells_of(text: &str) -> Vec<Range<usize>> {
    pulldown_cmark::Parser::new_ext(text, pulldown_cmark::Options::ENABLE_TABLES)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            matches!(
                event,
                pulldown_cmark::Event::Start(pulldown_cmark::Tag::TableCell)
            )
            .then_some(range)
        })
        .collect()
}

/// A body with code and comments blanked byte for byte, as Obsidian shows an embed in either as text.
fn without_code(body: &str) -> String {
    let blank = |out: &mut [u8]| {
        out.iter_mut()
            .filter(|byte| !matches!(**byte, b'\n' | b'\r'))
            .for_each(|byte| *byte = b' ');
    };
    let code_ranges = |text: &str| {
        pulldown_cmark::Parser::new(text)
            .into_offset_iter()
            .filter_map(|(event, range)| {
                matches!(
                    event,
                    pulldown_cmark::Event::Code(_)
                        | pulldown_cmark::Event::Start(pulldown_cmark::Tag::CodeBlock(_))
                )
                .then_some(range)
            })
            .collect::<Vec<_>>()
    };
    let bytes = body.as_bytes();
    let mut out = bytes.to_vec();
    let mut comments = vec![false; bytes.len()];
    let mut codes = code_ranges(body).into_iter().peekable();
    let mut at = 0;
    // Obsidian comments are not Markdown syntax. A comment marker inside
    // code is literal, but code opened inside a comment cannot extend past it.
    while at < bytes.len() {
        while codes.peek().is_some_and(|range| range.end <= at) {
            codes.next();
        }
        if codes.peek().is_some_and(|range| range.start <= at) {
            at = codes.next().expect("checked above").end;
            continue;
        }
        let comment = if bytes[at..].starts_with(b"%%") {
            Some((2, &b"%%"[..]))
        } else if bytes[at..].starts_with(b"<!--") {
            Some((4, &b"-->"[..]))
        } else {
            None
        };
        let Some((opened, close)) = comment else {
            at += 1;
            continue;
        };
        let end = bytes[at + opened..]
            .windows(close.len())
            .position(|window| window == close)
            .map_or(bytes.len(), |offset| at + opened + offset + close.len());
        blank(&mut out[at..end]);
        comments[at..end].fill(true);
        while codes.peek().is_some_and(|range| range.start < end) {
            codes.next();
        }
        at = end;
    }
    // Parse again without comments: a fence or span inside one must not hide
    // visible text after it. A comment before visible text must not turn its
    // replacement spaces into an indented code block.
    let mut parsing = out.clone();
    let mut start = 0;
    for line in out.split_inclusive(|byte| *byte == b'\n') {
        if let Some(visible) = line.iter().position(|byte| !byte.is_ascii_whitespace())
            && let Some(comment) = comments[start..start + visible]
                .iter()
                .position(|held| *held)
        {
            parsing[start + comment] = b'x';
        }
        start += line.len();
    }
    let uncommented = String::from_utf8(parsing).expect("only whole characters were blanked");
    for range in code_ranges(&uncommented) {
        blank(&mut out[range]);
    }
    String::from_utf8(out).expect("only whole characters were blanked")
}

enum Image {
    /// A destination, and how much of the text after `![` the image takes.
    Path(String, usize),
    Spaced(String, usize),
}

/// `rest` is the text after the image's `![`.
fn image(rest: &str) -> Option<Image> {
    let close = rest.find(']')?;
    if rest[..close].contains('\n') || !rest[close + 1..].starts_with('(') {
        return None;
    }
    let from = close + 2;
    let tail = &rest[from..];
    let skipped = tail.len() - tail.trim_start_matches([' ', '\t']).len();
    let tail = &tail[skipped..];
    let (destination, after) = match tail.strip_prefix('<') {
        Some(inner) => {
            let end = inner.find('>')?;
            (&inner[..end], 1 + end + 1)
        }
        None => {
            let end = destination_end(tail.char_indices()).unwrap_or(tail.len());
            (&tail[..end], end)
        }
    };
    let paren = tail[after..].find(')')?;
    let between = &tail[after..after + paren];
    if between.contains('\n') {
        return None;
    }
    let length = from + skipped + after + paren + 1;
    // A title is quoted; anything else after a space is the path going on.
    let title = between.trim();
    if title.is_empty()
        || title.len() >= 2
            && (title.starts_with('"') && title.ends_with('"')
                || title.starts_with('\'') && title.ends_with('\''))
    {
        Some(Image::Path(destination.to_string(), length))
    } else if tail[..after + paren].contains("![") {
        // The `)` found is a later embed's.
        None
    } else {
        Some(Image::Spaced(
            tail[..after + paren].trim().to_string(),
            length,
        ))
    }
}

// Where a destination with no angle brackets ends, by https://spec.commonmark.org/0.31.2/#link-destination.
pub(crate) fn destination_end(glyphs: impl Iterator<Item = (usize, char)>) -> Option<usize> {
    let mut open = 0usize;
    let mut escaped = false;
    for (at, glyph) in glyphs {
        match glyph {
            '(' | ')' | '\\' if escaped => {}
            '\\' => {
                escaped = true;
                continue;
            }
            // CommonMark lets a reader limit the nesting, which keeps a long run of `(` cheap.
            '(' if open == 32 => return None,
            '(' => open += 1,
            ')' if open == 0 => return Some(at),
            ')' => open -= 1,
            _ if glyph.is_whitespace() => return Some(at),
            _ => {}
        }
        escaped = false;
    }
    None
}

fn is_address(destination: &str) -> bool {
    if destination.starts_with("//") || destination.starts_with('#') {
        return true;
    }
    let scheme = destination.split(':').next().unwrap_or_default();
    destination.contains(':')
        && scheme.starts_with(|glyph: char| glyph.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|glyph| glyph.is_ascii_alphanumeric() || matches!(glyph, '+' | '.' | '-'))
}

/// CommonMark's order: a backslash before ASCII punctuation is that character, then the first `?` or `#` ends the path, then each percent escape is its byte, so `%5C` and `%23` stay a backslash and a `#` in the name.
fn local(destination: &str) -> String {
    let bytes = destination.as_bytes();
    let mut unescaped = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'\\' && bytes.get(at + 1).is_some_and(u8::is_ascii_punctuation) {
            unescaped.push(bytes[at + 1]);
            at += 2;
        } else {
            unescaped.push(bytes[at]);
            at += 1;
        }
    }
    let end = unescaped
        .iter()
        .position(|byte| matches!(byte, b'?' | b'#'))
        .unwrap_or(unescaped.len());
    let path = &unescaped[..end];
    let mut decoded = Vec::with_capacity(path.len());
    let mut at = 0;
    while at < path.len() {
        let byte = (path[at] == b'%')
            .then(|| path.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = byte {
            decoded.push(byte);
            at += 3;
        } else {
            decoded.push(path[at]);
            at += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_read_in_order_and_once_each() {
        assert_eq!(
            links("see [[one]] and [[two|as shown]] and [[one]] again"),
            vec!["one", "two|as shown"],
            "a link was missed, repeated or lost its alias, so the edges \
             this body becomes are not the links it carries"
        );
        assert!(links("a [[ ]] and an [[unclosed").is_empty());
        assert_eq!(
            links("![[picture.png]] beside [[note]]"),
            vec!["note"],
            "an embed was read as a link, so a picture shown in a note became a reference"
        );
        assert_eq!(render_link("abc"), "[[abc]]");
    }

    #[test]
    fn an_unclosed_or_reopened_link_does_not_swallow_the_next() {
        assert_eq!(links("[[open\n[[next]]"), ["next"]);
        assert_eq!(links("[[outer [[inner]] after"), ["inner"]);
        assert_eq!(links("[[unclosed and [[a]] then [[b]]"), ["a", "b"]);
        assert_eq!(
            links("[[[b]] [[[[c]]"),
            ["[b", "c"],
            "pairs of `[` are read from the start of the line, a lone `[` after a pair \
             being part of the name"
        );
    }

    #[test]
    fn an_embed_is_bounded_as_a_link_is_so_a_span_is_read_once() {
        assert_eq!(links("![[a [[b]]"), ["b"]);
        assert!(
            embeds("![[a [[b]]").is_empty(),
            "an embed took in a link, so one span was read as both"
        );
        assert_eq!(
            embeds("![[open\n![[x.png]] [[a]] ![[a ![[y.png|20]]"),
            vec![
                Embed::Named {
                    raw: "![[x.png]]".into(),
                    name: "x.png".into()
                },
                Embed::Named {
                    raw: "![[y.png|20]]".into(),
                    name: "y.png".into()
                },
            ]
        );
    }

    #[test]
    fn code_inside_a_link_neither_closes_it_nor_leaves_its_name() {
        assert_eq!(
            links("[[a `b` c]]"),
            ["a `b` c"],
            "a code span inside a link was blanked out of its name"
        );
        assert_eq!(
            links("[[a `]]` c]]"),
            ["a `]]` c"],
            "a `]]` inside a code span closed a link"
        );
        let parts = link_parts("x [[a `]]` c|al]]");
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].name.text, "a `]]` c");
        assert_eq!(parts[0].alias.as_ref().unwrap().text, "al");
        assert_eq!(
            embeds("![[a `]]` b.png]]"),
            vec![Embed::Named {
                raw: "![[a `]]` b.png]]".into(),
                name: "a `]]` b.png".into()
            }]
        );
    }

    fn shown(parts: &LinkParts) -> (String, Option<String>, Option<String>) {
        (
            parts.name.text.clone(),
            parts.heading.as_ref().map(|part| part.text.clone()),
            parts.alias.as_ref().map(|part| part.text.clone()),
        )
    }

    #[test]
    fn link_parts_split_a_link_as_its_edge_is_read() {
        let text = "[[ Plan # Goals | the plan ]] [[Plan|C#]] [[#local]] [[a#]] [[|bare]] [[Plan]]";
        let parts = link_parts(text);
        let some = |text: &str| Some(text.to_string());
        assert_eq!(
            parts.iter().map(shown).collect::<Vec<_>>(),
            vec![
                ("Plan".into(), some("Goals"), some("the plan")),
                ("Plan".into(), None, some("C#")),
                (String::new(), some("local"), None),
                ("a".into(), None, None),
                (String::new(), None, some("bare")),
                ("Plan".into(), None, None),
            ]
        );
        for part in &parts {
            assert_eq!(part.name.text, Typed::new(&part.target).name);
        }
        assert_eq!(parts[0].target, "Plan # Goals | the plan");
        assert_eq!(
            links(text),
            ["Plan # Goals | the plan", "Plan|C#", "a#", "|bare", "Plan"],
            "the links a body's edges are read from are not the links read for their parts"
        );
    }

    #[test]
    fn link_parts_place_each_part_in_utf16_units() {
        let text = "é😀 [[Café 😀#Über|naïve]] then [[x]]";
        let parts = link_parts(text);
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let at = |start: u64, end: u64| {
            String::from_utf16(&utf16[start as usize..end as usize]).unwrap()
        };
        let first = &parts[0];
        assert_eq!(at(first.start, first.end), "[[Café 😀#Über|naïve]]");
        assert_eq!(
            first.start, 4,
            "an offset was counted in bytes or characters, not UTF-16 units"
        );
        assert_eq!(at(first.name.start, first.name.end), "Café 😀");
        let heading = first.heading.as_ref().unwrap();
        assert_eq!(at(heading.start, heading.end), "Über");
        let alias = first.alias.as_ref().unwrap();
        assert_eq!(at(alias.start, alias.end), "naïve");
        assert_eq!(at(parts[1].start, parts[1].end), "[[x]]");
        assert_eq!(at(parts[1].name.start, parts[1].name.end), "x");
    }

    #[test]
    fn link_parts_leave_out_code_comments_embeds_and_what_never_closes() {
        let text = "`[[inline]]` <!-- [[html]] --> %% [[comment]] %% ![[embed.png]] [[ ]] [[a\nb]] \\[[escaped]] [[x\\]] [[open\n```\n[[fenced]]\n```\n[[seen]] [[seen]]";
        let parts = link_parts(text);
        assert_eq!(
            parts
                .iter()
                .map(|part| part.text.as_str())
                .collect::<Vec<_>>(),
            ["[[escaped]]", "[[x\\]]", "[[seen]]", "[[seen]]"],
            "a link in code, a comment or an embed was read, a backslash was read as an escape, \
             or a repeat was dropped where an editor needs every place a link is"
        );
    }

    #[test]
    fn link_parts_read_a_long_text_in_one_pass() {
        let opened = "[[".repeat(200_000);
        let started = std::time::Instant::now();
        assert_eq!(link_parts(&format!("{opened}tail]]")).len(), 1);
        let many = "[[a]] ".repeat(100_000);
        assert_eq!(link_parts(&many).len(), 100_000);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "reading took {:?}, so a long text is not read in one pass",
            started.elapsed()
        );
    }

    #[test]
    fn body_links_keep_names_and_ignore_code_comments_and_self_headings() {
        assert_eq!(
            links(
                "[[Note#Heading|shown]] [[#local]] `[[inline]]` <!-- [[html]] --> %% [[comment]] %% ![[embed]]\n```md\n[[fenced]]\n```\n~~~\n[[tilde]]\n~~~\n[[real]]"
            ),
            ["Note#Heading|shown", "real"]
        );
    }

    #[test]
    fn code_masking_preserves_visible_links_and_ignores_markdown_code() {
        for body in [
            "```literal```\n[[Visible]] `[[Hidden]]`\n",
            "`first\n[[Hidden]]\nlast`\n[[Visible]]\n",
            "> ```\n> [[Hidden]]\n> ```\n\n[[Visible]]\n",
            "- item\n\n  ```\n  [[Hidden]]\n  ```\n\n[[Visible]]\n",
            "    [[Hidden]]\n\n[[Visible]]\n",
            "- outer\n\n    [[Visible]]\n",
        ] {
            assert_eq!(links(body), ["Visible"], "{body}");
            let embedded = body.replace("[[", "![[");
            assert_eq!(embeds(&embedded).len(), 1, "{embedded}");
        }
    }

    #[test]
    fn comment_markers_in_code_and_code_markers_in_comments_stay_literal() {
        for body in [
            "`%%` [[Visible]]",
            "`<!--` [[Visible]]",
            "%%\n```\n[[Hidden]]\n%%\n[[Visible]]",
            "<!--\n```\n[[Hidden]]\n-->\n[[Visible]]",
            "%% ` %% [[Visible]] `",
            "%% [[Hidden]] %% [[Visible]] <!-- [[Hidden]] -->",
            "[[Visible]] %% [[Hidden]]",
        ] {
            assert_eq!(links(body), ["Visible"], "{body}");
        }
    }

    #[test]
    fn embeds_are_read_in_order_and_once_each() {
        let named = |raw: &str, name: &str| Embed::Named {
            raw: raw.into(),
            name: name.into(),
        };
        let path = |raw: &str, path: &str| Embed::Path {
            raw: raw.into(),
            path: path.into(),
        };
        assert_eq!(
            embeds(
                "![[a.png|300]] and ![shown](img/b%20c.png \"title\") and \
                 ![](<d e.png>) and ![[a.png|300]] and [[link]] and \
                 ![](https://example.com/x.png) and ![](doc.pdf#page=2) and ![[#part]]"
            ),
            vec![
                named("![[a.png|300]]", "a.png"),
                path("![shown](img/b%20c.png \"title\")", "img/b c.png"),
                path("![](<d e.png>)", "d e.png"),
                path("![](doc.pdf#page=2)", "doc.pdf"),
            ],
            "an embed was missed, repeated or read past its size, title or fragment, \
             or an address was read as a file in the folder"
        );
        assert!(
            embeds("![alt\ntext](x.png) and ![unclosed](x.png").is_empty(),
            "an image split across lines, or never closed, was read as an embed"
        );
        assert_eq!(
            embeds(
                "```md\n![](a.png)\n```\n`![](b.png)` and ``![[c.png]]`` ~~~\n![](d.png) ![[é.png]]"
            ),
            vec![path("![](d.png)", "d.png"), named("![[é.png]]", "é.png"),],
            "an embed shown in code was read as one, or one after the code was missed"
        );
        assert_eq!(
            embeds(
                "````\n```\n![](in.png)\n````\n%% ![](a.png)\n![](b.png) %% <!-- ![[c.png]]\n--> ![](seen.png)"
            ),
            vec![path("![](seen.png)", "seen.png")],
            "an embed in a comment, or in a fence a shorter run did not close, was read"
        );
        assert_eq!(
            embeds("![](raw x.png) and ![](y.png 'title')"),
            vec![
                Embed::Spaced {
                    raw: "![](raw x.png)".into(),
                    path: "raw x.png".into()
                },
                path("![](y.png 'title')", "y.png"),
            ],
            "a raw space was read as ending the path, or a title as part of it"
        );
    }

    fn named(raw: &str, name: &str) -> Embed {
        Embed::Named {
            raw: raw.into(),
            name: name.into(),
        }
    }

    #[test]
    fn a_sized_embed_in_a_table_cell_reads_its_escaped_pipe_as_the_bar() {
        let table = "| h | h |\n| - | - |\n| a | ![[t.png\\|200]] |";
        assert_eq!(
            embeds(table),
            vec![named("![[t.png\\|200]]", "t.png")],
            "the escaped pipe cut the name at the backslash"
        );
        let callout = "> [!note]\n> | h | h |\n> | - | - |\n> | a | ![[t.png\\|200]] |";
        assert_eq!(embeds(callout), vec![named("![[t.png\\|200]]", "t.png")]);
        // Witnesses: the same text outside a table keeps the backslash.
        assert_eq!(
            embeds("| a | ![[t.png\\|200]] |"),
            vec![named("![[t.png\\|200]]", "t.png\\")],
            "a line that is no table cell read the backslash as an escape"
        );
        assert_eq!(
            embeds("![[t.png\\|200]]"),
            vec![named("![[t.png\\|200]]", "t.png\\")]
        );
        // A code span in the header row does not stop the table being one.
        let coded = "| `a|b` | h |\n| - | - | - |\n| a | ![[t.png\\|200]] | c |";
        assert_eq!(embeds(coded), vec![named("![[t.png\\|200]]", "t.png")]);
    }

    fn tables_holding(cell: &str) -> [String; 3] {
        let table = format!("| h | h |\n| - | - |\n| a | {cell} |");
        let quoted = |first: &str| {
            format!(
                "{first}{}",
                table
                    .lines()
                    .map(|line| format!("> {line}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        let quote = quoted("");
        let callout = quoted("> [!note]\n");
        [table, quote, callout]
    }

    #[test]
    fn a_link_in_a_table_cell_reads_its_escaped_pipe_as_the_bar() {
        let some = |text: &str| Some(text.to_string());
        for (cell, target, read) in [
            (
                "[[Plan\\|Label]]",
                "Plan|Label",
                ("Plan".to_string(), None, some("Label")),
            ),
            (
                "[[Plan#Part\\|Label]]",
                "Plan#Part|Label",
                ("Plan".to_string(), some("Part"), some("Label")),
            ),
            (
                "[[Plan#^block\\|Label]]",
                "Plan#^block|Label",
                ("Plan".to_string(), None, some("Label")),
            ),
            (
                "[[ Plan \\| Label ]]",
                "Plan | Label",
                ("Plan".to_string(), None, some("Label")),
            ),
        ] {
            for body in tables_holding(cell) {
                assert_eq!(links(&body), [target], "{body}");
                let parts = link_parts(&body);
                assert_eq!(parts.len(), 1, "{body}");
                assert_eq!(parts[0].text, cell, "the text is as written");
                assert_eq!(parts[0].target, target);
                assert_eq!(shown(&parts[0]), read, "{body}");
                assert_eq!(
                    parts[0].row.as_ref().map(|row| row.text.as_str()),
                    target.contains('^').then_some("block"),
                    "{body}"
                );
                assert_eq!(parts[0].name.text, Typed::new(&parts[0].target).name);
            }
        }
    }

    #[test]
    fn a_link_in_a_table_cell_places_its_parts_in_the_text_as_written() {
        let body = "| h |\n| - |\n| é [[Plan#Part\\|a\\|b]] |";
        let parts = link_parts(body);
        let utf16: Vec<u16> = body.encode_utf16().collect();
        let at = |start: u64, end: u64| {
            String::from_utf16(&utf16[start as usize..end as usize]).unwrap()
        };
        let link = &parts[0];
        assert_eq!(at(link.start, link.end), "[[Plan#Part\\|a\\|b]]");
        assert_eq!(at(link.name.start, link.name.end), "Plan");
        let heading = link.heading.as_ref().unwrap();
        assert_eq!(at(heading.start, heading.end), "Part");
        let alias = link.alias.as_ref().unwrap();
        assert_eq!(at(alias.start, alias.end), "a\\|b");
        assert_eq!(alias.text, "a|b", "each escaped pipe reads as the bar");
        assert_eq!(link.target, "Plan#Part|a|b");
    }

    #[test]
    fn links_in_a_table_cell_are_each_read_and_one_with_no_bar_is_unchanged() {
        let body = "| h | h |\n| - | - |\n| [[A\\|one]] [[B\\|two]] | [[C]] [[D#Part]] |";
        assert_eq!(links(body), ["A|one", "B|two", "C", "D#Part"]);
        let parts = link_parts(body);
        assert_eq!(
            parts.iter().map(shown).collect::<Vec<_>>(),
            vec![
                ("A".to_string(), None, Some("one".to_string())),
                ("B".to_string(), None, Some("two".to_string())),
                ("C".to_string(), None, None),
                ("D".to_string(), Some("Part".to_string()), None),
            ]
        );
        assert_eq!(parts[2].text, "[[C]]");
        assert_eq!(parts[2].target, "C");
    }

    #[test]
    fn a_link_outside_a_table_cell_keeps_its_backslash() {
        let cell = "[[Plan\\|Label]]";
        // The witness: the same link in a table reads the bar.
        assert_eq!(links(&format!("| h |\n| - |\n| {cell} |")), ["Plan|Label"]);
        for body in [
            cell.to_string(),
            format!("> {cell}"),
            format!("- {cell}"),
            // No delimiter row, so no table.
            format!("| a | {cell} |"),
            format!("| h | h |\n| a | {cell} |"),
            // The paragraph after a table, which a blank line ends.
            format!("| h |\n| - |\n| a |\n\n{cell}"),
        ] {
            assert_eq!(links(&body), ["Plan\\|Label"], "{body}");
            let parts = link_parts(&body);
            assert_eq!(parts[0].name.text, "Plan\\", "{body}");
            assert_eq!(parts[0].alias.as_ref().unwrap().text, "Label", "{body}");
            assert_eq!(parts[0].target, "Plan\\|Label", "{body}");
        }
        // A backslash before anything but a bar stays in a table too.
        assert_eq!(
            links("| h |\n| - |\n| [[Pl\\an#Pa\\rt]] |"),
            ["Pl\\an#Pa\\rt"]
        );
    }

    #[test]
    fn code_in_a_table_cell_stays_unread_and_a_fence_is_no_table() {
        let inline = "| h | h |\n| - | - |\n| `[[Hidden\\|x]]` | [[Seen\\|y]] |";
        assert_eq!(links(inline), ["Seen|y"]);
        assert_eq!(link_parts(inline).len(), 1);
        let fenced = "```\n| h |\n| - |\n| [[Hidden\\|x]] |\n```\n\n| h |\n| - |\n| [[Seen\\|y]] |";
        assert_eq!(links(fenced), ["Seen|y"]);
        assert_eq!(
            embeds("| h | h |\n| - | - |\n| `![[hidden.png\\|2]]` | ![[seen.png\\|3]] |"),
            vec![named("![[seen.png\\|3]]", "seen.png")]
        );
    }

    #[test]
    fn a_link_and_an_embed_in_one_cell_read_their_pipes_alike() {
        let body = "| h |\n| - |\n| [[Plan\\|Label]] ![[t.png\\|200]] |";
        assert_eq!(links(body), ["Plan|Label"]);
        assert_eq!(embeds(body), vec![named("![[t.png\\|200]]", "t.png")]);
    }

    #[test]
    fn a_body_of_many_cells_with_escaped_pipes_is_read_in_one_pass() {
        let rows = "| [[a\\|b]] | ![[c.png\\|2]] |\n".repeat(50_000);
        let body = format!("| h | h |\n| - | - |\n{rows}");
        let started = std::time::Instant::now();
        assert_eq!(link_parts(&body).len(), 50_000);
        assert_eq!(links(&body), ["a|b"]);
        assert_eq!(embeds(&body).len(), 1);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "reading took {:?}, so each link looks through every cell",
            started.elapsed()
        );
    }

    #[test]
    fn an_embed_path_keeps_balanced_and_escaped_parentheses() {
        for (written, path) in [
            ("![](image%20(2).png)", "image (2).png"),
            ("![](image%20\\(2\\).png)", "image (2).png"),
            ("![shown](a(b(c))(d).png \"title\")", "a(b(c))(d).png"),
            ("![](a\\(b.png)", "a(b.png"),
            ("![](a(1)\\\\).png)", "a(1)\\"),
            ("![](a).png)", "a"),
        ] {
            assert!(
                matches!(&embeds(written)[..], [Embed::Path { path: read, .. }] if read == path),
                "{written} read as {:?}",
                embeds(written)
            );
        }
        assert!(
            embeds("![](a(.png)").is_empty(),
            "a parenthesis left open took the embed's own closer as its end"
        );
        assert_eq!(
            embeds("![](a(1) b.png)"),
            vec![Embed::Spaced {
                raw: "![](a(1) b.png)".into(),
                path: "a(1) b.png".into()
            }]
        );
        assert_eq!(
            embeds("![](<a (1.png>) ![](b(2).png)").len(),
            2,
            "angle brackets take a lone parenthesis, and the next embed is still read"
        );
    }

    #[test]
    fn an_unclosed_parenthesis_leaves_the_next_embed_of_its_line() {
        for written in [
            "![](a(.png) then ![](b.png)",
            "| ![](a(.png) | ![](b.png) |",
            "![](a(.png)![](b.png) (note)",
        ] {
            assert!(
                matches!(&embeds(written)[..], [Embed::Path { path, .. }] if path == "b.png"),
                "{written} read as {:?}",
                embeds(written)
            );
        }
    }

    #[test]
    fn a_destination_nests_parentheses_to_thirty_two_and_no_deeper() {
        let nested = |depth| format!("![]({}{}.png)", "(".repeat(depth), ")".repeat(depth));
        assert_eq!(embeds(&nested(32)).len(), 1);
        assert!(embeds(&nested(33)).is_empty());
        assert!(embeds(&"![](()".repeat(20_000)).is_empty());
    }

    #[test]
    fn an_embed_path_reads_markdown_escapes_and_percent_escapes_once() {
        let path = |text: &str| match embeds(text).remove(0) {
            Embed::Path { path, .. } | Embed::Spaced { path, .. } => path,
            other => panic!("{other:?}"),
        };
        assert_eq!(path("![](my\\_pic.png)"), "my_pic.png");
        assert_eq!(path("![](my\\_pic%20one.png)"), "my_pic one.png");
        assert_eq!(path("![](<my\\_pic.png>)"), "my_pic.png");
        assert_eq!(path("![](<my\\_pic one.png>)"), "my_pic one.png");
        assert_eq!(path("![](my\\_pic one.png)"), "my_pic one.png");
        assert_eq!(path("![](a\\b.png)"), "a\\b.png");
        assert_eq!(path("![](my%5C_pic.png)"), "my\\_pic.png");
        assert_eq!(path("![](a\\%41.png)"), "aA.png");
        // An escaped `?` or `#` is literal in the destination, which is still
        // a URL, so it ends the path; a percent escape of either stays.
        assert_eq!(path("![](a\\#b.png#frag)"), "a");
        assert_eq!(path("![](a\\?b.png?x=1)"), "a");
        assert_eq!(path("![](a%23b.png#frag)"), "a#b.png");
        assert_eq!(path("![](a%3Fb.png?x=1)"), "a?b.png");
        assert_eq!(
            embeds("![[my\\_pic.png]]"),
            vec![named("![[my\\_pic.png]]", "my\\_pic.png")],
            "a wiki embed's name was unescaped, which Obsidian does not do"
        );
    }
}
