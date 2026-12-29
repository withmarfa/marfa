//! The listing grammar as a tree. The parser refuses what the server refuses, with its code. This module names no table and no engine.

use crate::catalog::STATUS_GROUPS;
use crate::error::{Result, RuleError};
use crate::number;
use crate::recurrence::Zone;

mod model;
mod relative;
pub mod sql;

pub use model::{
    EdgeDirection, FilterCondition, FilterExpression, FilterField, FilterJoin, FilterNode,
    FilterOperator, FilterValue, SystemField,
};
use relative::FORM;
pub use relative::{MAX_AWAY, RelativeDate, Settled, Today};

const MAX_INPUT_LENGTH: usize = 2048;
const MAX_CONDITIONS: usize = 10;

const GRAMMAR: &str =
    "See Filter expressions in Marfa's docs: https://docs.marfa.so/reference/filter-expressions";

pub const SYSTEM_FIELDS: [&str; 10] = [
    "state",
    "type",
    "source",
    "occurred_at",
    "created_at",
    "updated_at",
    "tier",
    "version",
    "id",
    "source_id",
];

pub const MAX_LIST_VALUES: usize = 50;

pub const STATUS_GROUP: &str = "status_group";

pub const PART: &str = "part";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reads {
    pub status: bool,
    pub relational: bool,
    /// `state`, `updated_at` or `version`: a column a move between states changes.
    pub moved: bool,
}

const MOVED_FIELDS: [&str; 3] = ["state", "updated_at", "version"];

pub fn reads(filter: &str) -> Result<Reads> {
    let expression = parse(filter)?;
    let mut reads = Reads::default();
    for term in expression.terms() {
        match term {
            Term::StatusGroup(_) => reads.status = true,
            Term::Edge { .. } | Term::Part(_) => reads.relational = true,
            Term::System { column, .. } if MOVED_FIELDS.contains(column) => reads.moved = true,
            Term::TagHeld
            | Term::TagsPresent(_)
            | Term::System { .. }
            | Term::Property { .. }
            | Term::Entry { .. } => {}
        }
    }
    Ok(reads)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    Text(String),
    Number(f64),
    Bool(bool),
    Relative(RelativeDate),
    /// No value: the operator takes none. A `null` in the expression is refused, never read as this.
    Null,
}

impl Literal {
    pub fn text(&self) -> String {
        match self {
            Literal::Text(text) => text.clone(),
            Literal::Number(number) => number::text(*number),
            Literal::Bool(flag) => flag.to_string(),
            Literal::Relative(relative) => relative.to_string(),
            Literal::Null => "null".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Compare {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
    Contains,
    StartsWith,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Compare(Compare),
    Exists,
    NotExists,
}

impl Op {
    pub(crate) fn parse(name: &str) -> Option<Op> {
        Some(match name {
            "eq" => Op::Compare(Compare::Eq),
            "neq" => Op::Compare(Compare::Neq),
            "gt" => Op::Compare(Compare::Gt),
            "gte" => Op::Compare(Compare::Gte),
            "lt" => Op::Compare(Compare::Lt),
            "lte" => Op::Compare(Compare::Lte),
            "contains" => Op::Compare(Compare::Contains),
            "starts_with" => Op::Compare(Compare::StartsWith),
            "exists" => Op::Exists,
            "not_exists" => Op::NotExists,
            _ => return None,
        })
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Op::Compare(Compare::Eq) => "eq",
            Op::Compare(Compare::Neq) => "neq",
            Op::Compare(Compare::Gt) => "gt",
            Op::Compare(Compare::Gte) => "gte",
            Op::Compare(Compare::Lt) => "lt",
            Op::Compare(Compare::Lte) => "lte",
            Op::Compare(Compare::Contains) => "contains",
            Op::Compare(Compare::StartsWith) => "starts_with",
            Op::Exists => "exists",
            Op::NotExists => "not_exists",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Term {
    System {
        column: &'static str,
        compare: Compare,
    },
    Property {
        name: String,
        op: Op,
    },
    Entry {
        field: String,
        member: String,
    },
    TagHeld,
    TagsPresent(bool),
    Edge {
        edge_type: String,
        backref: bool,
        negated: bool,
        to_item: bool,
    },
    StatusGroup(Op),
    Part(Compare),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Condition {
    pub term: Term,
    pub value: Literal,
}

/// A term judged against each of several values, which holds where the term holds for any one of them.
#[derive(Debug, Clone, PartialEq)]
pub struct Membership {
    pub term: Term,
    pub values: Vec<Literal>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Condition(Condition),
    Membership(Membership),
    Group(Expression),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expression {
    pub nodes: Vec<Node>,
    pub any: bool,
}

impl Expression {
    /// The term of every condition, in the groups too.
    pub fn terms(&self) -> Vec<&Term> {
        let mut terms = Vec::new();
        self.collect(&mut terms);
        terms
    }

    fn collect<'a>(&'a self, terms: &mut Vec<&'a Term>) {
        for node in &self.nodes {
            match node {
                Node::Condition(Condition { term, .. })
                | Node::Membership(Membership { term, .. }) => {
                    terms.push(term);
                }
                Node::Group(group) => group.collect(terms),
            }
        }
    }

    /// Whether what the expression selects changes with the date alone.
    pub fn is_relative(&self) -> bool {
        self.nodes.iter().any(|node| match node {
            Node::Condition(condition) => matches!(condition.value, Literal::Relative(_)),
            Node::Membership(membership) => membership
                .values
                .iter()
                .any(|value| matches!(value, Literal::Relative(_))),
            Node::Group(group) => group.is_relative(),
        })
    }

    pub fn reads_status(&self) -> bool {
        self.terms()
            .into_iter()
            .any(|term| matches!(term, Term::StatusGroup(_)))
    }
}

fn is_time(column: &str) -> bool {
    matches!(column, "created_at" | "updated_at" | "occurred_at")
}

/// A time column compared as an instant takes a timestamp, which is normalized, or a relative date; anything else is refused.
pub fn system_literal(column: &str, compare: Compare, value: &Literal) -> Result<Literal> {
    if !is_time(column) || matches!(compare, Compare::Contains | Compare::StartsWith) {
        return Ok(value.clone());
    }
    match value {
        Literal::Text(text) => Ok(Literal::Text(crate::time::normalize_bound(text, column)?)),
        Literal::Relative(_) => Ok(value.clone()),
        _ => Err(crate::time::invalid(column, "expected a timestamp")),
    }
}

pub(crate) fn refused(message: impl Into<String>) -> RuleError {
    RuleError::validation(message)
}

#[derive(Debug, Clone, PartialEq)]
enum TokenKind {
    Identifier(String),
    Text(String),
    Number(f64),
    Bool(bool),
    Relative(RelativeDate),
    Null,
    /// One of `(`, `)`, `[`, `]` and `,`. A bracket or comma is a token only inside an `in` list.
    Punct(char),
}

#[derive(Debug, Clone)]
struct Token {
    kind: TokenKind,
    raw: String,
    pos: usize,
}

impl Token {
    fn is_relative(&self) -> bool {
        matches!(self.kind, TokenKind::Relative(_))
    }
}

/// An edge type a filter term can name: anything but a closing bracket or whitespace, and not nothing.
pub fn edge_type_named(edge_type: &str) -> bool {
    !edge_type.is_empty() && !edge_type.contains(']') && !edge_type.chars().any(char::is_whitespace)
}

fn edge_ref(word: &str) -> Option<(bool, &str)> {
    let (backref, rest) = if let Some(rest) = word.strip_prefix("edge[") {
        (false, rest)
    } else {
        (true, word.strip_prefix("backref[")?)
    };
    let edge_type = rest.strip_suffix(']')?;
    edge_type_named(edge_type).then_some((backref, edge_type))
}

const ROWS_REFUSE_RELATIVE: &str = "A filter on a table's rows takes no date relative to today, such as today-7: the rows are not read in a time zone. Compare with a date in double quotes.";

fn tokenize(input: &str, rows: bool) -> Result<Vec<Token>> {
    let chars: Vec<char> = input.chars().collect();
    let raw = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
    let mut tokens: Vec<Token> = Vec::new();
    let mut in_list = false;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == ' ' || ch == '\t' {
            i += 1;
            continue;
        }
        let opens_list = ch == '['
            && !in_list
            && tokens.last().is_some_and(
                |last| matches!(&last.kind, TokenKind::Identifier(word) if word == "in"),
            );
        if matches!(ch, '(' | ')') || opens_list || (in_list && matches!(ch, ']' | ',')) {
            match ch {
                '[' => in_list = true,
                ']' => in_list = false,
                _ => {}
            }
            tokens.push(Token {
                kind: TokenKind::Punct(ch),
                raw: ch.to_string(),
                pos: i,
            });
            i += 1;
            continue;
        }
        if ch == '"' {
            let start = i;
            i += 1;
            let mut value = String::new();
            while i < chars.len() && chars[i] != '"' {
                if let ('\\', Some(escaped @ ('"' | '\\'))) = (chars[i], chars.get(i + 1).copied())
                {
                    value.push(escaped);
                    i += 2;
                } else {
                    value.push(chars[i]);
                    i += 1;
                }
            }
            if i >= chars.len() {
                return Err(refused(format!(
                    "Unterminated string starting at position {}",
                    start
                )));
            }
            i += 1;
            tokens.push(Token {
                kind: TokenKind::Text(value),
                raw: raw(start, i),
                pos: start,
            });
            continue;
        }
        let digit_at = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
        if ch.is_ascii_digit() || (ch == '-' && digit_at(i + 1)) {
            let start = i;
            if ch == '-' {
                i += 1;
            }
            while digit_at(i) {
                i += 1;
            }
            if chars.get(i) == Some(&'.') {
                i += 1;
                while digit_at(i) {
                    i += 1;
                }
            }
            let text = raw(start, i);
            // Enough digits read as infinity, which is refused.
            let number = text
                .parse::<f64>()
                .ok()
                .filter(|number| number.is_finite())
                .ok_or_else(|| {
                    refused(format!(
                        "Number out of range \"{text}\" at position {}",
                        start
                    ))
                })?;
            tokens.push(Token {
                kind: TokenKind::Number(number),
                raw: text,
                pos: start,
            });
            continue;
        }
        if ch == 'e' || ch == 'b' {
            let end = chars[i..]
                .iter()
                .position(|c| c.is_whitespace())
                .map_or(chars.len(), |offset| i + offset);
            let word = raw(i, end);
            if edge_ref(&word).is_some() {
                tokens.push(Token {
                    kind: TokenKind::Identifier(word.clone()),
                    raw: word,
                    pos: i,
                });
                i = end;
                continue;
            }
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while chars
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
            {
                i += 1;
            }
            let word = raw(start, i);
            if RelativeDate::is_word(&word) {
                if rows {
                    return Err(refused(ROWS_REFUSE_RELATIVE));
                }
                while chars.get(i).is_some_and(|c| {
                    !c.is_whitespace() && !matches!(c, '(' | ')' | '[' | ']' | ',')
                }) {
                    i += 1;
                }
                let whole = raw(start, i);
                let relative = RelativeDate::read(&whole).ok_or_else(|| {
                    refused(format!(
                        "\"{whole}\" at position {start} is not a date relative to today. {FORM}"
                    ))
                })?;
                tokens.push(Token {
                    kind: TokenKind::Relative(relative),
                    raw: whole,
                    pos: start,
                });
                continue;
            }
            let kind = match word.as_str() {
                "true" => TokenKind::Bool(true),
                "false" => TokenKind::Bool(false),
                "null" => TokenKind::Null,
                _ => TokenKind::Identifier(word.clone()),
            };
            tokens.push(Token {
                kind,
                raw: word,
                pos: start,
            });
            continue;
        }
        if let Some((symbol, word)) = symbol_operator(ch, chars.get(i + 1).copied()) {
            return Err(refused(format!(
                "Use \"{word}\", not \"{symbol}\", at position {i}. {GRAMMAR}"
            )));
        }
        let help = match tokens.last() {
            Some(last) if last.is_relative() => FORM,
            _ => GRAMMAR,
        };
        return Err(refused(format!(
            "Unexpected character '{ch}' at position {i}. {help}"
        )));
    }
    Ok(tokens)
}

fn symbol_operator(ch: char, next: Option<char>) -> Option<(&'static str, &'static str)> {
    Some(match (ch, next) {
        ('=', Some('=')) => ("==", "eq"),
        ('=', _) => ("=", "eq"),
        ('!', Some('=')) => ("!=", "neq"),
        ('<', Some('>')) => ("<>", "neq"),
        ('<', Some('=')) => ("<=", "lte"),
        ('<', _) => ("<", "lt"),
        ('>', Some('=')) => (">=", "gte"),
        ('>', _) => (">", "gt"),
        _ => return None,
    })
}

pub(crate) enum Field {
    System(&'static str),
    Property(String),
    Entry { field: String, member: String },
    Tags,
    StatusGroup,
    Part,
    Edge { edge_type: String, backref: bool },
}

fn field(token: &Token) -> Result<Field> {
    let TokenKind::Identifier(name) = &token.kind else {
        return Err(refused(format!(
            "Expected field name at position {}, got {}",
            token.pos, token.raw
        )));
    };
    if let Some((backref, edge_type)) = edge_ref(name) {
        return Ok(Field::Edge {
            edge_type: edge_type.to_string(),
            backref,
        });
    }
    if name == "tags" {
        return Ok(Field::Tags);
    }
    if name == STATUS_GROUP {
        return Ok(Field::StatusGroup);
    }
    if name == PART {
        return Ok(Field::Part);
    }
    if let Some(path) = name.strip_prefix("properties.") {
        if path.is_empty() {
            return Err(refused(format!(
                "Missing property name after \"properties.\" at position {}",
                token.pos
            )));
        }
        let names: Vec<&str> = path.split('.').collect();
        if names.len() > 2 {
            return Err(refused(format!(
                "Nested property paths are not supported. Use \"properties.<field>\", or \"properties.<field>.<member>\" for a member of a list's entries, at position {}",
                token.pos
            )));
        }
        for name in &names {
            let mut chars = name.chars();
            let valid = chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid {
                return Err(refused(format!(
                    "Invalid property name \"{name}\". Property names must match /^[a-zA-Z_][a-zA-Z0-9_]*$/"
                )));
            }
        }
        return Ok(match names.as_slice() {
            [field, member] => Field::Entry {
                field: (*field).to_string(),
                member: (*member).to_string(),
            },
            _ => Field::Property(path.to_string()),
        });
    }
    if let Some(column) = SYSTEM_FIELDS.iter().find(|column| **column == name) {
        return Ok(Field::System(column));
    }
    Err(refused(format!(
        "Unknown field \"{name}\" at position {}. Valid system fields: {}. Use \"properties.<field>\" for custom fields, \"tags\" for tag filtering, \"status_group\" for a status group, or \"{PART}\" for the parts of other items.",
        token.pos,
        SYSTEM_FIELDS.join(", ")
    )))
}

/// What the expression asks: an operator, or `in` with a list.
#[derive(Clone, Copy)]
enum Asked {
    Op(Op),
    In,
}

fn op(token: &Token) -> Result<Asked> {
    let TokenKind::Identifier(name) = &token.kind else {
        return Err(refused(format!(
            "Expected operator at position {}, got {}",
            token.pos, token.raw
        )));
    };
    if name == "in" {
        return Ok(Asked::In);
    }
    Op::parse(name).map(Asked::Op).ok_or_else(|| {
        refused(format!(
            "Unknown operator \"{name}\" at position {}. Valid operators: eq, neq, gt, gte, lt, lte, contains, starts_with, in, exists, not_exists",
            token.pos
        ))
    })
}

/// `in` is `eq` on every field that takes `eq`, and `contains` on `tags`, which is how a tag is named.
pub(crate) fn membership_op(field: &Field) -> Op {
    match field {
        Field::Tags => Op::Compare(Compare::Contains),
        _ => Op::Compare(Compare::Eq),
    }
}

pub(crate) fn term(field: Field, op: Op) -> Result<Term> {
    Ok(match field {
        Field::Tags => match op {
            Op::Compare(Compare::Contains) => Term::TagHeld,
            Op::Exists => Term::TagsPresent(true),
            Op::NotExists => Term::TagsPresent(false),
            Op::Compare(_) => {
                return Err(refused(format!(
                    "Operator \"{}\" is not valid for \"tags\". Use: contains, in, exists, not_exists",
                    op.name()
                )));
            }
        },
        Field::StatusGroup => match op {
            Op::Compare(Compare::Eq | Compare::Neq) | Op::Exists | Op::NotExists => {
                Term::StatusGroup(op)
            }
            Op::Compare(_) => {
                return Err(refused(format!(
                    "Operator \"{}\" is not valid for \"{STATUS_GROUP}\". Use: eq, neq, in, exists, not_exists",
                    op.name()
                )));
            }
        },
        Field::Part => match op {
            Op::Compare(compare @ (Compare::Eq | Compare::Neq)) => Term::Part(compare),
            _ => {
                return Err(refused(format!(
                    "Operator \"{}\" is not valid for \"{PART}\". Use: eq, neq, in, with true or false",
                    op.name()
                )));
            }
        },
        Field::Edge { edge_type, backref } => {
            let (negated, to_item) = match op {
                Op::Compare(Compare::Eq) => (false, true),
                Op::Compare(Compare::Neq) => (true, true),
                Op::Exists => (false, false),
                Op::NotExists => (true, false),
                Op::Compare(_) => {
                    return Err(refused(format!(
                        "Operator \"{}\" is not valid for edge references. Use: eq, neq, in, exists, not_exists",
                        op.name()
                    )));
                }
            };
            Term::Edge {
                edge_type,
                backref,
                negated,
                to_item,
            }
        }
        Field::System(column) => match op {
            Op::Compare(compare) => Term::System { column, compare },
            Op::Exists | Op::NotExists => {
                return Err(refused(format!(
                    "Operator \"{}\" is not valid for system field \"{column}\". System fields always exist.",
                    op.name()
                )));
            }
        },
        Field::Property(name) => Term::Property { name, op },
        Field::Entry { field, member } => match op {
            Op::Compare(Compare::Eq) => Term::Entry { field, member },
            _ => {
                return Err(refused(format!(
                    "Operator \"{}\" is not valid for a member of a list's entries. Use: eq, in",
                    op.name()
                )));
            }
        },
    })
}

/// A comparison with null is unknown in SQL and never matches, so the literal is refused and the operator that asks the question is named.
fn refuse_null(token: &Token, term: &Term, op: Op) -> RuleError {
    let never = format!(
        "Null is not a value to compare with, so \"{} null\" never matches at position {}.",
        op.name(),
        token.pos
    );
    refused(match term {
        Term::Property { .. } => format!(
            "{never} Use \"not_exists\" to ask for a property that is absent or null, and \"exists\" for one that has a value"
        ),
        Term::Edge { .. } => format!(
            "{never} Use \"not_exists\" to ask for rows that draw no edge of this type, and \"exists\" for rows that draw one"
        ),
        Term::System { column, .. } => format!("{never} Compare \"{column}\" with a value"),
        Term::Entry { field, member } => {
            format!("{never} Compare \"properties.{field}.{member}\" with a value")
        }
        Term::TagHeld | Term::TagsPresent(_) => format!("{never} Name the tag to look for"),
        Term::StatusGroup(_) => format!(
            "{never} Use \"not_exists\" to ask for items with no status word their type declares, and \"exists\" for items with one"
        ),
        Term::Part(_) => format!("{never} Compare \"{PART}\" with true or false"),
    })
}

fn value(token: &Token, term: &Term, op: Op, rows: bool) -> Result<Literal> {
    Ok(match &token.kind {
        TokenKind::Text(text) => Literal::Text(text.clone()),
        TokenKind::Number(number) => Literal::Number(*number),
        TokenKind::Bool(flag) => Literal::Bool(*flag),
        TokenKind::Relative(relative) => Literal::Relative(*relative),
        TokenKind::Null => return Err(refuse_null(token, term, op)),
        TokenKind::Identifier(_) | TokenKind::Punct(_) => {
            let help = match token.kind {
                TokenKind::Identifier(_) if !rows && refuse_relative(token, term).is_ok() => {
                    format!(". {FORM} Text goes in double quotes.")
                }
                TokenKind::Identifier(_) => ". Text goes in double quotes.".into(),
                _ => String::new(),
            };
            return Err(refused(format!(
                "Expected value at position {}, got \"{}\"{help}",
                token.pos, token.raw
            )));
        }
    })
}

fn refuse_relative(token: &Token, term: &Term) -> Result<()> {
    let op = match term {
        Term::System { column, compare } if is_time(column) => Op::Compare(*compare),
        Term::Property { op, .. } => *op,
        _ => {
            return Err(refused(format!(
                "{} at position {} is a date relative to today, which compares with created_at, updated_at, occurred_at and properties.<field>, and with no other field",
                token.raw, token.pos
            )));
        }
    };
    if matches!(op, Op::Compare(Compare::Contains | Compare::StartsWith)) {
        return Err(refused(format!(
            "Operator \"{}\" does not compare with a date relative to today, such as {} at position {}. Use: eq, neq, gt, gte, lt, lte, in",
            op.name(),
            token.raw,
            token.pos
        )));
    }
    Ok(())
}

fn quotes_relative(token: &Token, term: &Term) -> bool {
    let compared = match term {
        Term::System { column, compare } => is_time(column) || is_range(*compare),
        Term::Property {
            op: Op::Compare(compare),
            ..
        } => is_range(*compare),
        _ => false,
    };
    compared && matches!(&token.kind, TokenKind::Text(text) if RelativeDate::read(text).is_some())
}

fn is_range(compare: Compare) -> bool {
    matches!(
        compare,
        Compare::Gt | Compare::Gte | Compare::Lt | Compare::Lte
    )
}

fn expect<'a>(tokens: &'a [Token], pos: usize, context: &str) -> Result<&'a Token> {
    tokens.get(pos).ok_or_else(|| {
        let after = pos
            .checked_sub(1)
            .and_then(|previous| tokens.get(previous))
            .map(|previous| format!(" after \"{}\"", previous.raw))
            .unwrap_or_default();
        refused(format!(
            "Unexpected end of expression{after}: expected {context}"
        ))
    })
}

pub fn parse(input: &str) -> Result<Expression> {
    parse_with(input, field, false)
}

/// An expression that no date changes: one that holds a relative date is refused.
pub fn parse_fixed(input: &str) -> Result<Settled> {
    let expression = parse(input)?;
    if expression.is_relative() {
        return Err(refused("This filter takes no date relative to today"));
    }
    Ok(expression.settled(|| Today::on(0, Zone::UTC)))
}

/// The fields of a table's rows: `values.<column>`, `id` and `updated_at`.
pub const ROW_FIELDS: [&str; 2] = ["id", "updated_at"];

/// An expression over a table's rows, where `values.<column>` reads as a property term. It holds no relative date.
pub fn parse_rows(input: &str) -> Result<Expression> {
    parse_with(input, row_field, true)
}

fn row_field(token: &Token) -> Result<Field> {
    let TokenKind::Identifier(name) = &token.kind else {
        return Err(refused(format!(
            "Expected field name at position {}, got {}",
            token.pos, token.raw
        )));
    };
    if let Some(column) = name.strip_prefix("values.") {
        let mut chars = column.chars();
        let valid = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(refused(format!(
                "Invalid column name \"{column}\" at position {}",
                token.pos
            )));
        }
        return Ok(Field::Property(column.to_string()));
    }
    if let Some(column) = SYSTEM_FIELDS
        .iter()
        .find(|column| **column == name && ROW_FIELDS.contains(column))
    {
        return Ok(Field::System(column));
    }
    Err(refused(format!(
        "Unknown field \"{name}\" at position {}. A row's fields are values.<column>, id and updated_at.",
        token.pos
    )))
}

fn parse_with(input: &str, field: fn(&Token) -> Result<Field>, rows: bool) -> Result<Expression> {
    if input.chars().all(char::is_whitespace) {
        return Err(refused("Filter expression cannot be empty"));
    }
    let length = input.chars().count();
    if length > MAX_INPUT_LENGTH {
        return Err(refused(format!(
            "Filter expression too long ({length} characters). Maximum is {MAX_INPUT_LENGTH}"
        )));
    }
    let tokens = tokenize(input, rows)?;
    if tokens.is_empty() {
        return Err(refused("Filter expression cannot be empty"));
    }
    Parser {
        tokens: &tokens,
        pos: 0,
        field,
        rows,
        conditions: 0,
    }
    .expression(None)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    field: fn(&Token) -> Result<Field>,
    rows: bool,
    conditions: usize,
}

impl Parser<'_> {
    fn punct(&self, mark: char) -> bool {
        matches!(self.tokens.get(self.pos), Some(Token { kind: TokenKind::Punct(found), .. }) if *found == mark)
    }

    // `today -7`, and `today+7` where a URL turned the `+` into a space.
    fn form_of_the_date_before(&self) -> String {
        let before = self.pos.checked_sub(1).and_then(|at| self.tokens.get(at));
        match (before, self.tokens.get(self.pos)) {
            (
                Some(before),
                Some(Token {
                    kind: TokenKind::Number(_),
                    ..
                }),
            ) if before.is_relative() => {
                format!(". {FORM}")
            }
            _ => String::new(),
        }
    }

    /// The expression at one level: the top one, or the group opened at `open`.
    fn expression(&mut self, open: Option<usize>) -> Result<Expression> {
        let mut nodes = Vec::new();
        let mut logical: Option<bool> = None;
        loop {
            let node = self.node(open.is_some())?;
            nodes.push(node);
            let Some(token) = self.tokens.get(self.pos) else {
                return match open {
                    Some(at) => Err(refused(format!(
                        "Missing \")\" for the \"(\" at position {at}"
                    ))),
                    None => break,
                };
            };
            if let TokenKind::Punct(')') = token.kind {
                if open.is_some() {
                    break;
                }
                return Err(refused(format!(
                    "Unexpected \")\" at position {}: no group is open",
                    token.pos
                )));
            }
            let any = match &token.kind {
                TokenKind::Identifier(word) if word == "AND" => false,
                TokenKind::Identifier(word) if word == "OR" => true,
                _ => {
                    return Err(refused(format!(
                        "Expected AND or OR at position {}, got \"{}\"{}",
                        token.pos,
                        token.raw,
                        self.form_of_the_date_before()
                    )));
                }
            };
            if logical.is_some_and(|earlier| earlier != any) {
                return Err(refused(format!(
                    "Cannot mix AND and OR at one level of a filter expression. Found \"{}\" at position {} after \"{}\" used earlier. Group conditions with parentheses, as in (a AND b) OR c.",
                    token.raw,
                    token.pos,
                    if any { "AND" } else { "OR" }
                )));
            }
            logical = Some(any);
            self.pos += 1;
            if self.pos >= self.tokens.len() {
                return Err(refused(format!(
                    "Unexpected end of expression after \"{}\": expected another condition",
                    token.raw
                )));
            }
        }
        Ok(Expression {
            nodes,
            any: logical.unwrap_or(false),
        })
    }

    fn node(&mut self, in_group: bool) -> Result<Node> {
        if !self.punct('(') {
            return self.condition();
        }
        let open = self.tokens[self.pos].pos;
        if in_group {
            return Err(refused(format!(
                "A group cannot hold another group: found \"(\" at position {open}. A filter has two levels, the expression and the groups of conditions in it."
            )));
        }
        self.pos += 1;
        if self.punct(')') {
            return Err(refused(format!(
                "Empty parentheses at position {open}: a group holds at least one condition"
            )));
        }
        let group = self.expression(Some(open))?;
        self.pos += 1;
        Ok(Node::Group(group))
    }

    fn condition(&mut self) -> Result<Node> {
        let field = (self.field)(expect(self.tokens, self.pos, "field name")?)?;
        self.pos += 1;
        let asked = op(expect(self.tokens, self.pos, "operator")?)?;
        self.pos += 1;
        let node = match asked {
            Asked::In => {
                let op = membership_op(&field);
                let term = term(field, op)?;
                let values = self.list(&term)?;
                Node::Membership(Membership { term, values })
            }
            Asked::Op(op) => {
                let term = term(field, op)?;
                let value = if matches!(op, Op::Compare(_)) {
                    let token = expect(self.tokens, self.pos, "value")?;
                    let literal = self.literal(token, &term, op)?;
                    self.pos += 1;
                    literal
                } else {
                    Literal::Null
                };
                Node::Condition(Condition { term, value })
            }
        };
        self.conditions += 1;
        if self.conditions > MAX_CONDITIONS {
            return Err(refused(format!(
                "Too many conditions ({}). Maximum is {MAX_CONDITIONS}",
                self.conditions
            )));
        }
        Ok(node)
    }

    fn literal(&self, token: &Token, term: &Term, op: Op) -> Result<Literal> {
        if quotes_relative(token, term) {
            if self.rows {
                return Err(refused(ROWS_REFUSE_RELATIVE));
            }
            return Err(refused(format!(
                "{} at position {} is text, because it is in quotes. Write a date relative to today without quotes, such as today-7, and compare it with created_at, updated_at, occurred_at or properties.<field>",
                token.raw, token.pos
            )));
        }
        let literal = value(token, term, op, self.rows)?;
        checked_literal(token, term, &literal)?;
        Ok(literal)
    }

    fn list(&mut self, term: &Term) -> Result<Vec<Literal>> {
        let open = expect(self.tokens, self.pos, "a list in square brackets")?;
        if !self.punct('[') {
            return Err(refused(format!(
                "Expected \"[\" after \"in\" at position {}, got \"{}\"",
                open.pos, open.raw
            )));
        }
        self.pos += 1;
        let mut values = Vec::new();
        loop {
            let token = expect(self.tokens, self.pos, "a value or \"]\"")?;
            if let TokenKind::Punct(mark @ (']' | ',')) = token.kind {
                return Err(refused(match (mark, values.is_empty()) {
                    (']', true) => format!(
                        "A list after \"in\" needs at least one value, at position {}",
                        token.pos
                    ),
                    (']', false) => {
                        format!("A list cannot end with a comma, at position {}", token.pos)
                    }
                    _ => format!("Expected a value at position {}, got \",\"", token.pos),
                }));
            }
            let literal = match token.kind {
                TokenKind::Null => {
                    return Err(refused(format!(
                        "A list after \"in\" holds text, numbers, booleans and dates relative to today, never null, at position {}",
                        token.pos
                    )));
                }
                _ => self.literal(token, term, Op::Compare(Compare::Eq))?,
            };
            self.pos += 1;
            values.push(literal);
            if values.len() > MAX_LIST_VALUES {
                return Err(refused(format!(
                    "Too many values in a list ({}). Maximum is {MAX_LIST_VALUES}",
                    values.len()
                )));
            }
            let next = expect(self.tokens, self.pos, "\",\" or \"]\"")?;
            match next.kind {
                TokenKind::Punct(',') => self.pos += 1,
                TokenKind::Punct(']') => {
                    self.pos += 1;
                    return Ok(values);
                }
                _ => {
                    return Err(refused(format!(
                        "Expected \",\" or \"]\" at position {}, got \"{}\"{}",
                        next.pos,
                        next.raw,
                        self.form_of_the_date_before()
                    )));
                }
            }
        }
    }
}

fn checked_literal(token: &Token, term: &Term, literal: &Literal) -> Result<()> {
    if token.is_relative() {
        return refuse_relative(token, term);
    }
    if let Term::System { column, compare } = term {
        system_literal(column, *compare, literal)?;
    }
    if matches!(term, Term::StatusGroup(_))
        && !matches!(literal, Literal::Text(group) if STATUS_GROUPS.contains(&group.as_str()))
    {
        return Err(refused(format!(
            "Unknown status group {} at position {}. Status groups: {}",
            token.raw,
            token.pos,
            STATUS_GROUPS.join(", ")
        )));
    }
    if matches!(term, Term::Part(_)) && !matches!(literal, Literal::Bool(_)) {
        return Err(refused(format!(
            "\"{PART}\" compares with true or false, not {}, at position {}",
            token.raw, token.pos
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Code;

    fn leaf(expression: &Expression, index: usize) -> &Condition {
        match &expression.nodes[index] {
            Node::Condition(condition) => condition,
            other => panic!("not a condition: {other:?}"),
        }
    }

    fn code(input: &str) -> Option<String> {
        match parse(input) {
            Ok(_) => None,
            Err(error) if error.code == Code::ValidationError => {
                Some(error.code.as_str().to_string())
            }
            Err(other) => Some(format!("{other:?}")),
        }
    }

    fn message(input: &str) -> String {
        match parse(input) {
            Err(error) if error.code == Code::ValidationError => error.message,
            other => panic!("{input:?} was not refused: {other:?}"),
        }
    }

    #[test]
    fn refuses_what_the_server_refuses_with_its_code() {
        let refusal = Some("validation_error".to_string());
        for input in [
            "",
            "  \t ",
            "properties.a.b.c eq 1",
            "properties.a.b neq 1",
            "properties.a.b exists",
            "properties.a.1b eq 1",
            "properties. eq 1",
            "properties.1a eq 1",
            "properties eq 1",
            "title eq \"x\"",
            "tags eq \"x\"",
            "edge[parent-of] gt \"x\"",
            "id exists",
            "state eq active",
            "state eq \"a",
            "state eq \"a\" AND",
            "state eq \"a\" AND type eq \"b\" OR id eq \"c\"",
            "state eq \"a\" and type eq \"b\"",
            "state eq \"a\" type eq \"b\"",
            "state like \"a\"",
            "state eq",
            "edge[] exists",
            "edge[x]exists",
            "state eq \"a\"\n",
            "-x eq 1",
        ] {
            assert_eq!(code(input), refusal, "{input:?} was not refused");
        }
    }

    #[test]
    fn refuses_a_null_literal_and_names_the_test_that_asks_for_absence() {
        for op in [
            "eq",
            "neq",
            "gt",
            "gte",
            "lt",
            "lte",
            "contains",
            "starts_with",
        ] {
            let input = format!("properties.note {op} null");
            let Err(RuleError { code, message, .. }) = parse(&input) else {
                panic!("{input} was accepted");
            };
            assert_eq!(code, Code::ValidationError);
            assert!(message.contains(&format!("\"{op} null\" never matches")));
            assert!(message.contains("\"not_exists\""), "{message}");
        }
        for (input, advice) in [
            ("edge[about] eq null", "rows that draw no edge"),
            ("source_id eq null", "Compare \"source_id\" with a value"),
            ("tags contains null", "Name the tag to look for"),
            ("state eq \"a\" OR properties.n neq null", "never matches"),
        ] {
            let Err(RuleError { message, .. }) = parse(input) else {
                panic!("{input} was accepted");
            };
            assert!(message.contains(advice), "{input}: {message}");
        }
        assert_eq!(
            leaf(&parse("properties.note eq \"null\"").unwrap(), 0).value,
            Literal::Text("null".into())
        );
        assert!(parse("properties.note not_exists").is_ok());
    }

    #[test]
    fn reads_values_and_edge_references_as_the_server_does() {
        let parsed =
            parse(r#"edge[core.parent-of] eq "a \"b\"" OR properties.n lte -2.5"#).unwrap();
        assert!(parsed.any);
        assert_eq!(
            *leaf(&parsed, 0),
            Condition {
                term: Term::Edge {
                    edge_type: "core.parent-of".into(),
                    backref: false,
                    negated: false,
                    to_item: true,
                },
                value: Literal::Text("a \"b\"".into()),
            }
        );
        assert_eq!(leaf(&parsed, 1).value, Literal::Number(-2.5));
        let parsed = parse("backref[x] not_exists AND properties.f eq true").unwrap();
        assert!(!parsed.any);
        assert_eq!(leaf(&parsed, 1).value, Literal::Bool(true));
    }

    #[test]
    fn reads_groups_as_a_second_level_of_conditions() {
        let parsed = parse("(state eq \"a\" OR type eq \"b\") AND (id eq \"c\")").unwrap();
        assert!(!parsed.any);
        let [Node::Group(first), Node::Group(second)] = &parsed.nodes[..] else {
            panic!("two groups: {parsed:?}");
        };
        assert!(first.any && first.nodes.len() == 2);
        assert!(!second.any && second.nodes.len() == 1);
        assert_eq!(parsed.terms().len(), 3);
        let parsed = parse("state eq \"a\" OR (type eq \"b\" AND id eq \"c\")").unwrap();
        assert!(parsed.any);
        assert_eq!(parsed.terms().len(), 3);
    }

    #[test]
    fn reads_a_list_as_the_values_of_one_condition() {
        let parsed = parse("properties.n in [1, \"a\", true]").unwrap();
        let [Node::Membership(membership)] = &parsed.nodes[..] else {
            panic!("one membership: {parsed:?}");
        };
        assert_eq!(
            membership.values,
            [
                Literal::Number(1.0),
                Literal::Text("a".into()),
                Literal::Bool(true)
            ]
        );
        assert_eq!(parsed.terms().len(), 1);
    }

    #[test]
    fn counts_conditions_not_groups_or_list_values() {
        let leaves = |count: usize| {
            (0..count)
                .map(|n| format!("properties.p{n} eq {n}"))
                .collect::<Vec<_>>()
        };
        let ten = leaves(10);
        let grouped = format!(
            "({}) OR ({})",
            ten[..5].join(" AND "),
            ten[5..].join(" AND ")
        );
        assert!(parse(&grouped).is_ok());
        let eleven = leaves(11);
        let grouped = format!(
            "({}) OR ({})",
            eleven[..5].join(" AND "),
            eleven[5..].join(" AND ")
        );
        assert_eq!(message(&grouped), "Too many conditions (11). Maximum is 10");
        let fifty = (0..50)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let nine = leaves(9).join(" AND ");
        assert!(parse(&format!("{nine} AND properties.n in [{fifty}]")).is_ok());
        let tenth_and_more = format!("{nine} AND properties.n in [{fifty}] AND state eq \"a\"");
        assert_eq!(
            message(&tenth_and_more),
            "Too many conditions (11). Maximum is 10"
        );
        let over = (0..51)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        assert_eq!(
            message(&format!("properties.n in [{over}]")),
            "Too many values in a list (51). Maximum is 50"
        );
    }

    #[test]
    fn keeps_a_parenthesis_or_bracket_in_a_quoted_value_as_text() {
        let parsed = parse("properties.n eq \"(a] in [b, c)\"").unwrap();
        assert_eq!(
            leaf(&parsed, 0).value,
            Literal::Text("(a] in [b, c)".into())
        );
        assert!(parse("properties.n in [\"(\", \")\", \"]\", \",\"]").is_ok());
    }

    #[test]
    fn refuses_untidy_groups_and_lists_naming_the_position() {
        for (input, said) in [
            (
                "(",
                "Unexpected end of expression after \"(\": expected field name",
            ),
            (
                "state eq \"a\" (type eq \"b\")",
                "Expected AND or OR at position 13, got \"(\"",
            ),
            (
                "(state eq \"a\")(type eq \"b\")",
                "Expected AND or OR at position 14, got \"(\"",
            ),
            (
                "state in [\"a\"",
                "Unexpected end of expression after \"\"a\"\": expected \",\" or \"]\"",
            ),
            (
                "state in",
                "Unexpected end of expression after \"in\": expected a list in square brackets",
            ),
        ] {
            assert_eq!(message(input), said, "{input:?}");
        }
    }

    #[test]
    fn takes_untidy_spacing_in_groups_and_lists() {
        for input in [
            "( state eq \"a\" )",
            "(state eq \"a\")AND(type eq \"b\")",
            "state in[\"a\"]",
            "state in [ \"a\" , \"b\" ]",
            "state\tin\t[\"a\",\"b\"]",
        ] {
            assert!(parse(input).is_ok(), "{input:?}");
        }
        assert!(code("state in [\"a\",\n\"b\"]").is_some());
    }

    #[test]
    fn counts_the_length_in_characters() {
        let emoji = |count: usize| format!("id eq \"{}\"", "\u{1F426}".repeat(count));
        assert_eq!(emoji(2040).chars().count(), 2048);
        assert!(parse(&emoji(2040)).is_ok());
        assert_eq!(emoji(2041).chars().count(), 2049);
        assert!(code(&emoji(2041)).is_some());
    }

    #[test]
    fn ends_an_edge_reference_at_unicode_whitespace() {
        let parsed = parse("edge[a\u{feff}b] exists").unwrap();
        assert!(matches!(
            &leaf(&parsed, 0).term,
            Term::Edge { edge_type, .. } if edge_type == "a\u{feff}b"
        ));
        assert!(code("edge[a\u{85}b] exists").is_some());
    }

    #[test]
    fn names_a_position_in_characters() {
        assert_eq!(
            message("id eq \"\u{1F426}\" OR x eq 1"),
            "Unknown field \"x\" at position 13. Valid system fields: state, type, source, occurred_at, created_at, updated_at, tier, version, id, source_id. Use \"properties.<field>\" for custom fields, \"tags\" for tag filtering, \"status_group\" for a status group, or \"part\" for the parts of other items."
        );
        assert_eq!(
            message("id eq \"\u{1F426}\" \u{e9}"),
            format!("Unexpected character '\u{e9}' at position 10. {GRAMMAR}")
        );
        assert_eq!(
            message("id eq \"\u{1F426}\" OR state = \"a\""),
            format!("Use \"eq\", not \"=\", at position 19. {GRAMMAR}")
        );
    }

    #[test]
    fn names_the_word_for_a_symbol_written_as_an_operator() {
        for (symbol, word) in [
            ("=", "eq"),
            ("==", "eq"),
            ("!=", "neq"),
            ("<>", "neq"),
            ("<", "lt"),
            ("<=", "lte"),
            (">", "gt"),
            (">=", "gte"),
        ] {
            assert_eq!(
                message(&format!("status {symbol} \"open\"")),
                format!("Use \"{word}\", not \"{symbol}\", at position 7. {GRAMMAR}"),
                "{symbol}"
            );
            assert_eq!(
                message(&format!("state eq \"a\" AND properties.n{symbol}1")),
                format!("Use \"{word}\", not \"{symbol}\", at position 29. {GRAMMAR}"),
                "{symbol}"
            );
            assert!(parse(&format!("properties.n eq \"a {symbol} b\"")).is_ok());
        }
        for (input, character, at) in [("state ! \"a\"", '!', 6), ("state eq \"a\" @", '@', 13)] {
            assert_eq!(
                message(input),
                format!("Unexpected character '{character}' at position {at}. {GRAMMAR}")
            );
        }
    }

    #[test]
    fn refuses_a_number_no_double_holds() {
        let huge = format!("1{}", "0".repeat(400));
        assert_eq!(
            leaf(
                &parse(&format!("properties.n gt {}", "9".repeat(308))).unwrap(),
                0
            )
            .value,
            Literal::Number("9".repeat(308).parse().unwrap())
        );
        for input in [
            format!("properties.n gt {huge}"),
            format!("properties.n gt -{huge}"),
        ] {
            assert_eq!(code(&input).as_deref(), Some("validation_error"));
        }
    }

    #[test]
    fn a_part_term_takes_only_eq_and_neq_with_true_or_false() {
        for (filter, said) in [
            (
                "part contains true",
                "Operator \"contains\" is not valid for \"part\". Use: eq, neq, in, with true or false",
            ),
            (
                "part exists",
                "Operator \"exists\" is not valid for \"part\". Use: eq, neq, in, with true or false",
            ),
            (
                "part gt true",
                "Operator \"gt\" is not valid for \"part\". Use: eq, neq, in, with true or false",
            ),
            (
                "part eq 1",
                "\"part\" compares with true or false, not 1, at position 8",
            ),
            (
                "part eq \"true\"",
                "\"part\" compares with true or false, not \"true\", at position 8",
            ),
            (
                "part eq null",
                "Null is not a value to compare with, so \"eq null\" never matches at position 8. Compare \"part\" with true or false",
            ),
        ] {
            assert_eq!(message(filter), said, "{filter}");
        }
        assert!(message("parts eq true").ends_with(
            "Use \"properties.<field>\" for custom fields, \"tags\" for tag filtering, \"status_group\" for a status group, or \"part\" for the parts of other items."
        ));
    }

    #[test]
    fn a_row_filter_reads_columns_and_its_own_fields_and_nothing_an_item_has() {
        let expression =
            parse_rows("values.amount gt 5 AND updated_at gte \"2026-01-01\"").unwrap();
        assert_eq!(
            leaf(&expression, 0).term,
            Term::Property {
                name: "amount".into(),
                op: Op::Compare(Compare::Gt)
            }
        );
        assert!(matches!(
            leaf(&expression, 1).term,
            Term::System {
                column: "updated_at",
                ..
            }
        ));
        for refused in [
            "properties.amount eq 1",
            "state eq \"active\"",
            "tags exists",
            "values. eq 1",
            "values.a.b eq 1",
        ] {
            assert!(parse_rows(refused).is_err(), "{refused}");
        }
        for relative in [
            "values.on eq today",
            "values.on gt today-07",
            "values.on gt today - 7",
            "(updated_at gt this_week-1 OR values.on exists)",
            "values.on in [\"2026-01-01\", today]",
            "values.on lt \"today\"",
            "updated_at eq \"today-7\"",
        ] {
            let refused = parse_rows(relative).unwrap_err();
            assert_eq!(refused.message, ROWS_REFUSE_RELATIVE, "{relative}");
        }
        assert!(parse_rows("values.on in [\"today\", \"soon\"]").is_ok());
        let bare = parse_rows("values.on lt yesterday").unwrap_err();
        assert!(!bare.message.contains(FORM), "{}", bare.message);
    }
}
