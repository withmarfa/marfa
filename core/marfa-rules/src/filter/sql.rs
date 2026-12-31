//! Shared SQL rules; callers supply storage expressions and bindings through [`Sink`].

use serde_json::{Map, Value};

use super::relative::{Days, Edge, instant_bound};
use super::{
    Compare, Condition, Expression, Literal, Membership, Node, Op, Settled, Term, parse_rows,
    system_literal,
};
use crate::catalog::{Catalog, StatusField, api_name};
use crate::error::{Result, RuleError};
use crate::query::escape_like;
use crate::schema::{TEXT_KEY_CLOSE, text_key_open};
use crate::whole_day;

#[derive(Clone, Debug, PartialEq)]
pub enum Bind {
    Null,
    Real(f64),
    Text(String),
}

/// Where compiled SQL goes: its text, and the values its `?` marks bind in order.
pub trait Sink {
    fn push(&mut self, text: &str);
    fn bind(&mut self, value: Bind);
}

#[derive(Clone, Copy, Debug)]
pub struct Items<'a> {
    pub alias: &'a str,
    /// Guard malformed JSON so one damaged row cannot fail the query.
    pub unreadable_properties: bool,
}

impl Items<'_> {
    fn properties(&self) -> String {
        format!("{}.properties", self.alias)
    }

    fn held<S: Sink>(&self, out: &mut S, name: &str) {
        out.push(&format!("json_extract({}, ", self.properties()));
        json_path(out, name);
        out.push(")");
    }

    fn kind<S: Sink>(&self, out: &mut S, name: &str) {
        out.push(&format!("json_type({}, ", self.properties()));
        json_path(out, name);
        out.push(")");
    }

    /// `CASE`, not `AND`, because SQLite promises no order of evaluation for `AND`.
    fn guarded<S: Sink>(&self, out: &mut S, inner: impl FnOnce(&mut S)) {
        if !self.unreadable_properties {
            return inner(out);
        }
        out.push(&format!(
            "CASE WHEN json_valid({}) THEN (",
            self.properties()
        ));
        inner(out);
        out.push(") ELSE 0 END");
    }
}

/// A term of an item filter that reads a relation, which each storage writes in its own tables.
#[derive(Clone, Copy, Debug)]
pub enum Relation<'a> {
    Tag(&'a Literal),
    Tags {
        present: bool,
    },
    Edge {
        edge_type: &'a str,
        backref: bool,
        negated: bool,
        to: Option<&'a Literal>,
    },
    Part {
        selected: bool,
    },
}

/// Bind numbers and booleans as REAL so text affinity converts `5` to `'5.0'` on both callers.
pub fn bound(literal: &Literal) -> Bind {
    match literal {
        Literal::Text(text) => Bind::Text(text.clone()),
        Literal::Number(number) => Bind::Real(*number),
        Literal::Bool(flag) => Bind::Real(if *flag { 1.0 } else { 0.0 }),
        Literal::Relative(_) | Literal::Null => Bind::Null,
    }
}

pub fn list<S: Sink>(out: &mut S, entries: &[impl AsRef<str>]) {
    for (at, entry) in entries.iter().enumerate() {
        if at > 0 {
            out.push(", ");
        }
        out.bind(Bind::Text(entry.as_ref().to_string()));
    }
}

fn operator(compare: Compare) -> &'static str {
    match compare {
        Compare::Eq => " = ",
        Compare::Neq => " != ",
        Compare::Gt => " > ",
        Compare::Gte => " >= ",
        Compare::Lt => " < ",
        Compare::Lte => " <= ",
        Compare::Contains | Compare::StartsWith => " LIKE ",
    }
}

pub fn compared<S: Sink>(
    out: &mut S,
    held: impl FnOnce(&mut S),
    compare: Compare,
    value: &Literal,
) {
    held(out);
    out.push(operator(compare));
    match compare {
        Compare::Contains => out.bind(Bind::Text(format!("%{}%", escape_like(&value.text())))),
        Compare::StartsWith => out.bind(Bind::Text(format!("{}%", escape_like(&value.text())))),
        _ => return out.bind(bound(value)),
    }
    out.push(" ESCAPE '\\'");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Texts {
    /// Byte by byte, for a column whose type the table declares.
    Bytes,
    /// A text that reads as a datetime is its UTC instant, as a sort by the property orders it.
    Instants,
}

impl Texts {
    fn key<S: Sink>(self, out: &mut S, text: impl FnOnce(&mut S)) {
        match self {
            Texts::Bytes => text(out),
            Texts::Instants => {
                out.push(&text_key_open());
                text(out);
                out.push(TEXT_KEY_CLOSE);
            }
        }
    }

    // `asked`, a value of the kind of `value`, as equality compares it.
    fn wanted<S: Sink>(self, out: &mut S, value: &Literal, asked: impl FnOnce(&mut S)) {
        match value {
            Literal::Text(_) => self.key(out, asked),
            _ => asked(out),
        }
    }
}

// The value `held` as equality with `value` compares it.
fn equated<S: Sink>(
    out: &mut S,
    held: impl Fn(&mut S),
    kind: impl Fn(&mut S),
    value: &Literal,
    texts: Texts,
) {
    match value {
        Literal::Number(_) => {
            out.push("CASE WHEN ");
            kind(out);
            out.push(" IN ('integer', 'real') THEN CAST(");
            held(out);
            out.push(" AS REAL)");
        }
        Literal::Text(_) if texts == Texts::Instants => {
            out.push("CASE WHEN ");
            kind(out);
            out.push(" = 'text' THEN ");
            texts.key(out, &held);
        }
        _ => return held(out),
    }
    out.push(" ELSE ");
    held(out);
    out.push(" END");
}

/// A condition on the value `held`, whose JSON type is `kind`. A range comparison with a number holds only for a JSON number.
pub fn held_property<S: Sink>(
    out: &mut S,
    held: impl Fn(&mut S),
    kind: impl Fn(&mut S),
    op: Op,
    value: &Literal,
    texts: Texts,
) {
    match op {
        Op::Compare(compare @ (Compare::Eq | Compare::Neq)) => {
            equated(out, held, kind, value, texts);
            out.push(operator(compare));
            texts.wanted(out, value, |out| out.bind(bound(value)));
        }
        Op::Compare(compare @ (Compare::Gt | Compare::Gte | Compare::Lt | Compare::Lte))
            if matches!(value, Literal::Number(_)) =>
        {
            out.push("CASE WHEN ");
            kind(out);
            out.push(" IN ('integer', 'real') THEN CAST(");
            held(out);
            out.push(" AS REAL) END");
            out.push(operator(compare));
            out.bind(bound(value));
        }
        Op::Compare(compare @ (Compare::Gt | Compare::Gte | Compare::Lt | Compare::Lte))
            if matches!(value, Literal::Text(_)) =>
        {
            out.push("CASE WHEN ");
            kind(out);
            out.push(" = 'text' THEN ");
            texts.key(out, held);
            out.push(" END");
            out.push(operator(compare));
            texts.key(out, |out| out.bind(bound(value)));
        }
        Op::Compare(compare) => compared(out, held, compare, value),
        Op::Exists => {
            held(out);
            out.push(" IS NOT NULL");
        }
        Op::NotExists => {
            held(out);
            out.push(" IS NULL");
        }
    }
}

// The values before a day, or on it and after. Each later pair of turns is a stretch a clock change put back on the other side.
fn beside<S: Sink>(
    out: &mut S,
    held: &impl Fn(&mut S),
    before: bool,
    turns: &[i64],
    bind: fn(i64) -> Bind,
) {
    let compared = |out: &mut S, operator: &str, turn: i64| {
        held(out);
        out.push(operator);
        out.bind(bind(turn));
    };
    let outer = if before { turns.last() } else { turns.first() };
    if let Some(turn) = outer {
        compared(out, if before { " < " } else { " >= " }, *turn);
    }
    let pairs = if before {
        turns
    } else {
        turns.get(1..).unwrap_or_default()
    };
    for [from, to] in pairs.as_chunks::<2>().0 {
        out.push(" AND (");
        compared(out, " < ", *from);
        out.push(" OR ");
        compared(out, " >= ", *to);
        out.push(")");
    }
}

fn beside_days<S: Sink>(
    out: &mut S,
    compare: Compare,
    days: &Days,
    mut side: impl FnMut(&mut S, bool, &Edge),
) {
    match compare {
        Compare::Lt => side(out, true, &days.start),
        Compare::Gte => side(out, false, &days.start),
        Compare::Lte => side(out, true, &days.end),
        Compare::Gt => side(out, false, &days.end),
        _ => {
            side(out, false, &days.start);
            out.push(" AND ");
            side(out, true, &days.end);
        }
    }
}

fn column_on_days<S: Sink>(out: &mut S, column: &str, compare: Compare, days: &Days) {
    out.push(if compare == Compare::Neq {
        "NOT ("
    } else {
        "("
    });
    beside_days(out, compare, days, |out, before, edge| {
        beside(
            out,
            &|out: &mut S| out.push(column),
            before,
            &edge.turns,
            |ms| Bind::Text(instant_bound(ms)),
        );
    });
    out.push(")");
}

// The day of a value as `group::day_of_text` reads it, which no text that names no date has. `own` is the SQL of the day the text `v` names where it is a whole day of the item's own, and is asked only of a text near `days`, because it reads the item's JSON again.
fn held_on_days<S: Sink>(
    out: &mut S,
    held: impl Fn(&mut S),
    kind: impl Fn(&mut S),
    compare: Compare,
    days: &Days,
    own: Option<&str>,
) {
    if compare == Compare::Neq {
        out.push("(");
        held(out);
        out.push(" IS NOT NULL AND NOT IFNULL(");
    }
    out.push("CASE WHEN ");
    kind(out);
    out.push(" = 'text' THEN (SELECT CASE WHEN ");
    out.push(crate::schema::IS_DATE);
    out.push(" THEN ");
    beside_days(out, compare, days, |out, before, edge| {
        out.push(if before { "v < " } else { "v >= " });
        out.bind(Bind::Text(edge.date.clone()));
    });
    out.push(" ELSE (SELECT ");
    if own.is_some() {
        out.push("CASE WHEN own IS NOT NULL THEN ");
        beside_days(out, compare, days, |out, before, edge| {
            out.push(if before { "own < " } else { "own >= " });
            out.bind(Bind::Real(edge.day as f64));
        });
        out.push(" ELSE ");
    }
    beside_days(out, compare, days, |out, before, edge| {
        beside(
            out,
            &|out: &mut S| out.push("s"),
            before,
            &edge.turns,
            |ms| Bind::Real(ms.div_euclid(1000) as f64),
        );
    });
    if own.is_some() {
        out.push(" END");
    }
    out.push(&format!(
        " FROM (SELECT {} AS s",
        crate::schema::utc_seconds_sql()
    ));
    if let Some(own) = own {
        let [from, before] = days.near();
        out.push(", CASE WHEN v >= ");
        out.bind(Bind::Text(from));
        out.push(" AND v < ");
        out.bind(Bind::Text(before));
        out.push(&format!(" THEN {own} END AS own"));
    }
    out.push(" LIMIT -1 OFFSET 0)) END FROM (SELECT ");
    held(out);
    out.push(" AS v LIMIT -1 OFFSET 0)) END");
    if compare == Compare::Neq {
        out.push(", 0))");
    }
}

fn json_path<S: Sink>(out: &mut S, name: &str) {
    out.bind(Bind::Text(format!("$.{name}")));
}

/// A condition on member `name` of the item's `properties`. A list is judged by its scalar members for text, and for a number, a boolean or a relative date under `eq`, `neq` or `contains`; `neq` holds when no member is equal, and any other comparison reads the whole value. `contains` with a number or a boolean uses equality, because a text search would match the digits of another number.
fn property<S: Sink>(
    out: &mut S,
    items: &Items,
    name: &str,
    op: Op,
    value: &Literal,
    days: Option<&Days>,
) {
    let own = days.and_then(|_| whole_day::day_sql(&items.properties(), name, "v"));
    let judged =
        |out: &mut S, held: &dyn Fn(&mut S), kind: &dyn Fn(&mut S), op: Op| match (days, op) {
            (Some(days), Op::Compare(compare)) => {
                held_on_days(out, held, kind, compare, days, own.as_deref())
            }
            _ => held_property(out, held, kind, op, value, Texts::Instants),
        };
    let compare = match (op, value) {
        (
            Op::Compare(
                compare @ (Compare::Eq | Compare::Neq | Compare::Contains | Compare::StartsWith),
            ),
            Literal::Text(_),
        ) => compare,
        (
            Op::Compare(compare @ (Compare::Eq | Compare::Neq | Compare::Contains)),
            Literal::Number(_) | Literal::Bool(_) | Literal::Relative(_),
        ) => compare,
        _ => {
            return items.guarded(out, |out| {
                let held = |out: &mut S| items.held(out, name);
                judged(out, &held, &|out| items.kind(out, name), op);
            });
        }
    };
    let (negated, member) = match (compare, value) {
        (Compare::Neq, _) => (true, Compare::Eq),
        (Compare::Contains, Literal::Number(_) | Literal::Bool(_)) => (false, Compare::Eq),
        (other, _) => (false, other),
    };
    through_list(out, items, name, negated, |out, held, kind, listed| {
        let op = if listed { Op::Compare(member) } else { op };
        judged(out, held, kind, op);
    });
}

// `judge` writes the test of the value itself, and that of a member where the value is a list.
fn through_list<S: Sink>(
    out: &mut S,
    items: &Items,
    name: &str,
    negated: bool,
    judge: impl Fn(&mut S, &dyn Fn(&mut S), &dyn Fn(&mut S), bool),
) {
    let source = items.properties();
    items.guarded(out, |out| {
        out.push("CASE WHEN ");
        items.kind(out, name);
        out.push(" = 'array' THEN ");
        if negated {
            out.push("NOT ");
        }
        out.push(&format!("EXISTS (SELECT 1 FROM json_each({source}, "));
        json_path(out, name);
        out.push(") AS member WHERE member.type NOT IN ('array', 'object') AND (");
        judge(
            out,
            &|out| out.push("member.value"),
            &|out| out.push("member.type"),
            true,
        );
        out.push(")) ELSE ");
        let held = |out: &mut S| items.held(out, name);
        judge(out, &held, &|out| items.kind(out, name), false);
        out.push(" END");
    });
}

/// Selects what `eq` on member `name` of the item's `properties` selects for any one of `values`, by one test however many they are. Each value is bound twice.
pub fn property_among<S: Sink>(out: &mut S, items: &Items, name: &str, values: &[Literal]) {
    out.push("(0");
    for alike in values.chunk_by(|a, b| std::mem::discriminant(a) == std::mem::discriminant(b)) {
        let one = &alike[0];
        out.push(" OR ");
        through_list(out, items, name, false, |out, held, kind, _| {
            equated(out, held, kind, one, Texts::Instants);
            out.push(" IN (SELECT ");
            Texts::Instants.wanted(out, one, |out| out.push("column1"));
            out.push(" FROM (VALUES ");
            for (at, value) in alike.iter().enumerate() {
                out.push(if at > 0 { ", (" } else { "(" });
                out.bind(bound(value));
                out.push(")");
            }
            out.push("))");
        });
    }
    out.push(")");
}

/// `CASE` keeps `json_extract` off entries that are not objects.
fn entry<S: Sink>(out: &mut S, items: &Items, field: &str, member: &str, value: &Literal) {
    let source = items.properties();
    items.guarded(out, |out| {
        out.push(&format!("EXISTS (SELECT 1 FROM json_each({source}, "));
        json_path(out, field);
        out.push(&format!(") AS entry WHERE json_type({source}, "));
        json_path(out, field);
        out.push(") = 'array' AND ");
        if matches!(value, Literal::Number(_)) {
            out.push("CASE WHEN entry.type <> 'object' THEN NULL WHEN json_type(entry.value, ");
            json_path(out, member);
            out.push(") IN ('integer', 'real') THEN CAST(json_extract(entry.value, ");
            json_path(out, member);
            out.push(") AS REAL) ELSE json_extract(entry.value, ");
            json_path(out, member);
            out.push(") END");
        } else {
            out.push("CASE WHEN entry.type = 'object' THEN json_extract(entry.value, ");
            json_path(out, member);
            out.push(") END");
        }
        out.push(" = ");
        out.bind(bound(value));
        out.push(")");
    });
}

/// Unknown status words match neither `eq` nor `neq`, but do match `not_exists`.
fn status_group<S: Sink>(
    out: &mut S,
    items: &Items,
    op: Op,
    value: &Literal,
    statuses: &[StatusField],
) {
    let wanted = |group: &str| match (op, value) {
        (Op::Compare(Compare::Eq), Literal::Text(asked)) => group == asked,
        (Op::Compare(Compare::Neq), Literal::Text(asked)) => group != asked,
        _ => true,
    };
    // Types that share a field and the words it selects are compared together.
    let mut selections: Vec<(&str, Vec<&str>, Vec<&str>)> = Vec::new();
    for status in statuses {
        let words: Vec<&str> = status
            .words
            .iter()
            .filter(|(_, group)| wanted(group))
            .map(|(word, _)| word.as_str())
            .collect();
        if words.is_empty() {
            continue;
        }
        match selections
            .iter_mut()
            .find(|(name, selected, _)| *name == status.name && *selected == words)
        {
            Some((_, _, types)) => types.push(&status.type_id),
            None => selections.push((&status.name, words, vec![&status.type_id])),
        }
    }
    if op == Op::NotExists {
        out.push("NOT ");
    }
    if selections.is_empty() {
        return out.push("0");
    }
    let source = items.properties();
    // `IFNULL` lets `NOT` select absent values instead of preserving SQL's unknown.
    out.push("IFNULL((");
    for (at, (name, words, types)) in selections.iter().enumerate() {
        if at > 0 {
            out.push(" OR ");
        }
        out.push(&format!("({}.type IN (", items.alias));
        list(out, types);
        out.push(") AND ");
        items.guarded(out, |out| {
            out.push(&format!("json_extract({source}, "));
            out.bind(Bind::Text(format!(
                "$.{}",
                Value::String((*name).to_string())
            )));
            out.push(") IN (");
            list(out, words);
            out.push(")");
        });
        out.push(")");
    }
    out.push("), 0)");
}

/// The caller supplies relation SQL because its tables differ between server and device.
pub fn item_filter<S: Sink>(
    out: &mut S,
    filter: &Settled,
    items: &Items,
    catalog: &Catalog,
    mut relation: impl FnMut(&mut S, Relation) -> Result<()>,
) -> Result<()> {
    let expression = filter.expression();
    let statuses = if expression.reads_status() {
        catalog.status_fields()
    } else {
        Vec::new()
    };
    join(out, expression, &mut |out, term, value| {
        let days = match value {
            Literal::Relative(relative) => Some(filter.days(relative)),
            _ => None,
        };
        match term {
            Term::System { column, compare } => {
                let held = format!("{}.{column}", items.alias);
                match &days {
                    Some(days) => column_on_days(out, &held, *compare, days),
                    None => {
                        let literal = system_literal(column, *compare, value)?;
                        compared(out, |out| out.push(&held), *compare, &literal);
                    }
                }
            }
            Term::Property { name, op } => property(out, items, name, *op, value, days.as_ref()),
            Term::Entry { field, member } => entry(out, items, field, member, value),
            Term::StatusGroup(op) => status_group(out, items, *op, value, &statuses),
            Term::TagHeld => relation(out, Relation::Tag(value))?,
            Term::TagsPresent(present) => relation(out, Relation::Tags { present: *present })?,
            Term::Edge {
                edge_type,
                backref,
                negated,
                to_item,
            } => relation(
                out,
                Relation::Edge {
                    edge_type,
                    backref: *backref,
                    negated: *negated,
                    to: to_item.then_some(value),
                },
            )?,
            Term::Part(compare) => relation(
                out,
                Relation::Part {
                    selected: matches!(value, Literal::Bool(true)) == (*compare == Compare::Eq),
                },
            )?,
        }
        Ok(())
    })
}

/// A group is parenthesized. A membership is each of its values compared as `eq` is, joined by `OR`, so it selects what that `OR` selects on every term.
fn join<S: Sink>(
    out: &mut S,
    expression: &Expression,
    each: &mut impl FnMut(&mut S, &Term, &Literal) -> Result<()>,
) -> Result<()> {
    let joiner = if expression.any { " OR " } else { " AND " };
    out.push("(");
    for (at, node) in expression.nodes.iter().enumerate() {
        if at > 0 {
            out.push(joiner);
        }
        match node {
            Node::Condition(Condition { term, value }) => each(out, term, value)?,
            Node::Membership(Membership { term, values }) => {
                out.push("(");
                for (at, value) in values.iter().enumerate() {
                    if at > 0 {
                        out.push(" OR ");
                    }
                    each(out, term, value)?;
                }
                out.push(")");
            }
            Node::Group(group) => join(out, group, each)?,
        }
    }
    out.push(")");
    Ok(())
}

/// Requires alias `r`; `held` and `kind` supply each column's value and JSON type.
pub fn row_filter<S: Sink>(
    out: &mut S,
    expression: &Expression,
    held: impl Fn(&mut S, &str),
    kind: impl Fn(&mut S, &str),
) -> Result<()> {
    join(out, expression, &mut |out, term, value| {
        out.push("(");
        match term {
            Term::Property { name, op } => held_property(
                out,
                |out| held(out, name),
                |out| kind(out, name),
                *op,
                value,
                Texts::Bytes,
            ),
            Term::System { column, compare } => {
                let literal = system_literal(column, *compare, value)?;
                let held = format!("r.{column}");
                compared(out, |out| out.push(&held), *compare, &literal);
            }
            _ => {
                return Err(RuleError::validation(
                    "A row filter names columns, id and updated_at.",
                ));
            }
        }
        out.push(")");
        Ok(())
    })
}

pub fn table_filter(filter: &str, has_column: impl Fn(&str) -> bool) -> Result<Expression> {
    let expression = parse_rows(filter)?;
    for term in expression.terms() {
        if let Term::Property { name, .. } = term
            && !has_column(name)
        {
            return Err(RuleError::validation(format!(
                "The table declares no column \"{name}\"."
            )));
        }
    }
    Ok(expression)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Adding {
    pub name: String,
    pub kind: String,
    pub way: String,
}

pub fn adding(columns: &Map<String, Value>) -> Vec<Adding> {
    columns
        .iter()
        .filter_map(|(name, definition)| {
            let way = definition.get("adds_up")?.as_str()?;
            let kind = definition.get("type")?.as_str()?;
            api_name(name).then(|| Adding {
                name: name.clone(),
                kind: kind.to_string(),
                way: way.to_string(),
            })
        })
        .collect()
}

/// `count` counts the rows that hold any value. `number` gives a value held as a number, `typed` a date as itself (`order_value_key_sql`), `held` the value as stored. A total takes only the values the column's own type takes; a datetime extremum is answered as UTC text.
pub fn total<S: Sink>(
    out: &mut S,
    adding: &Adding,
    held: impl Fn(&mut S),
    number: impl Fn(&mut S),
    typed: impl Fn(&mut S),
) {
    let wrapped = |out: &mut S, open: &str, inner: &dyn Fn(&mut S), close: &str| {
        out.push(open);
        inner(out);
        out.push(close);
    };
    // `OFFSET 0` keeps SQLite from reading the value again at each place the check names it.
    let instant = |out: &mut S, extremum: &str| {
        out.push(&format!(
            "strftime('%Y-%m-%dT%H:%M:%fZ', {extremum}((SELECT {} FROM (SELECT ",
            crate::schema::datetime_instant_sql()
        ));
        held(out);
        out.push(" AS v LIMIT -1 OFFSET 0))) / 1000.0, 'unixepoch')");
    };
    let own = |out: &mut S| {
        if adding.kind != "integer" {
            return number(out);
        }
        out.push("(SELECT CASE WHEN n = round(n) AND abs(n) <= 9007199254740991 THEN n END FROM (SELECT ");
        number(out);
        out.push(" AS n LIMIT -1 OFFSET 0))");
    };
    match (adding.way.as_str(), adding.kind.as_str()) {
        ("count", _) => wrapped(out, "COUNT(", &held, ")"),
        ("sum", _) => wrapped(out, "TOTAL(", &own, ")"),
        ("average", _) => wrapped(out, "AVG(", &own, ")"),
        ("min", "date") => wrapped(out, "MIN(", &typed, ")"),
        ("max", "date") => wrapped(out, "MAX(", &typed, ")"),
        ("min", "datetime") => instant(out, "MIN"),
        ("max", "datetime") => instant(out, "MAX"),
        ("min", _) => wrapped(out, "MIN(", &own, ")"),
        _ => wrapped(out, "MAX(", &own, ")"),
    }
}

/// Integer totals and counts use whole numbers only within the client's exact range.
pub fn whole_total(kind: &str, way: &str, value: f64) -> Option<i64> {
    let integer = kind == "integer" || way == "count";
    (integer && value.fract() == 0.0 && value.abs() <= 9_007_199_254_740_991.0)
        .then_some(value as i64)
}
