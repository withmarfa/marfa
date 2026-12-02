//! Shared SQL rules; callers supply storage expressions and bindings through [`Sink`].

use serde_json::{Map, Value};

use super::{Compare, Condition, Expression, Literal, Op, Term, parse_rows, system_literal};
use crate::catalog::{Catalog, StatusField, api_name};
use crate::error::{Result, RuleError};
use crate::query::escape_like;
use crate::schema::{TEXT_KEY_CLOSE, text_key_open};

/// A value a compiled statement binds to a `?`.
#[derive(Clone, Debug, PartialEq)]
pub enum Bind {
    Null,
    Real(f64),
    Text(String),
}

/// Where compiled SQL goes: its text, and the values its `?` marks bind in order.
pub trait Sink {
    fn push(&mut self, text: &str);
    /// Writes a `?` and keeps `value` for it.
    fn bind(&mut self, value: Bind);
}

/// What an item filter's storage differs in.
#[derive(Clone, Copy, Debug)]
pub struct Items<'a> {
    /// The alias of the table holding the items.
    pub alias: &'a str,
    /// Guard malformed JSON so one damaged row cannot fail the query.
    pub unreadable_properties: bool,
}

impl Items<'_> {
    fn properties(&self) -> String {
        format!("{}.properties", self.alias)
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
    /// The item holds this tag.
    Tag(&'a Literal),
    Tags {
        present: bool,
    },
    Edge {
        edge_type: &'a str,
        backref: bool,
        negated: bool,
        /// The item at the far end, when the term names one.
        to: Option<&'a Literal>,
    },
    /// Whether the item is selected as a part of a host, rather than not.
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
        Literal::Null => Bind::Null,
    }
}

/// Binds each entry, with `, ` between.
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

/// `held` compared with `value`.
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

/// How a text compares with a text literal in [`held_property`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Texts {
    /// Byte by byte, for a column whose type the table declares.
    Bytes,
    /// A text that reads as a datetime is its UTC instant, as a sort by the property orders it.
    Instants,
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
    let numeric = |out: &mut S, otherwise: Option<&dyn Fn(&mut S)>| {
        out.push("CASE WHEN ");
        kind(out);
        out.push(" IN ('integer', 'real') THEN CAST(");
        held(out);
        out.push(" AS REAL)");
        if let Some(otherwise) = otherwise {
            out.push(" ELSE ");
            otherwise(out);
        }
        out.push(" END");
    };
    match op {
        Op::Compare(compare @ (Compare::Eq | Compare::Neq))
            if matches!(value, Literal::Number(_)) =>
        {
            compared(out, |out| numeric(out, Some(&held)), compare, value);
        }
        Op::Compare(compare @ (Compare::Gt | Compare::Gte | Compare::Lt | Compare::Lte))
            if matches!(value, Literal::Number(_)) =>
        {
            compared(out, |out| numeric(out, None), compare, value);
        }
        Op::Compare(
            compare @ (Compare::Eq
            | Compare::Neq
            | Compare::Gt
            | Compare::Gte
            | Compare::Lt
            | Compare::Lte),
        ) if matches!(value, Literal::Text(_)) => {
            let ranged = !matches!(compare, Compare::Eq | Compare::Neq);
            let instants = texts == Texts::Instants;
            if !ranged && !instants {
                compared(out, held, compare, value);
                return;
            }
            out.push("CASE WHEN ");
            kind(out);
            out.push(" = 'text' THEN ");
            if instants {
                out.push(&text_key_open());
                held(out);
                out.push(TEXT_KEY_CLOSE);
            } else {
                held(out);
            }
            if !ranged {
                out.push(" ELSE ");
                held(out);
            }
            out.push(" END");
            out.push(operator(compare));
            if instants {
                out.push(&text_key_open());
                out.bind(bound(value));
                out.push(TEXT_KEY_CLOSE);
            } else {
                out.bind(bound(value));
            }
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

fn json_path<S: Sink>(out: &mut S, name: &str) {
    out.bind(Bind::Text(format!("$.{name}")));
}

/// A condition on member `name` of the item's `properties`.
///
/// A list is judged by its scalar members when the literal is text, or when it
/// is a number or a boolean compared with `eq`, `neq` or `contains`. `neq`
/// holds when no member is equal. `contains` with a number or a boolean uses
/// that equality: a text search would still match the digits of another number.
/// Any other comparison reads the whole value.
fn property<S: Sink>(out: &mut S, items: &Items, name: &str, op: Op, value: &Literal) {
    let source = items.properties();
    items.guarded(out, |out| {
        let held = |out: &mut S| {
            out.push(&format!("json_extract({source}, "));
            json_path(out, name);
            out.push(")");
        };
        let kind = |out: &mut S| {
            out.push(&format!("json_type({source}, "));
            json_path(out, name);
            out.push(")");
        };
        let compare = match (op, value) {
            (
                Op::Compare(
                    compare
                    @ (Compare::Eq | Compare::Neq | Compare::Contains | Compare::StartsWith),
                ),
                Literal::Text(_),
            ) => compare,
            (
                Op::Compare(compare @ (Compare::Eq | Compare::Neq | Compare::Contains)),
                Literal::Number(_) | Literal::Bool(_),
            ) => compare,
            _ => return held_property(out, held, kind, op, value, Texts::Instants),
        };
        out.push("CASE WHEN ");
        kind(out);
        out.push(" = 'array' THEN ");
        let (negated, compare) = match (compare, value) {
            (Compare::Neq, _) => (true, Compare::Eq),
            (Compare::Contains, Literal::Number(_) | Literal::Bool(_)) => (false, Compare::Eq),
            (other, _) => (false, other),
        };
        if negated {
            out.push("NOT ");
        }
        out.push(&format!("EXISTS (SELECT 1 FROM json_each({source}, "));
        json_path(out, name);
        out.push(") AS member WHERE member.type NOT IN ('array', 'object') AND (");
        held_property(
            out,
            |out| out.push("member.value"),
            |out| out.push("member.type"),
            Op::Compare(compare),
            value,
            Texts::Instants,
        );
        out.push(")) ELSE ");
        held_property(out, held, kind, op, value, Texts::Instants);
        out.push(" END");
    });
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
    expression: &Expression,
    items: &Items,
    catalog: &Catalog,
    mut relation: impl FnMut(&mut S, Relation) -> Result<()>,
) -> Result<()> {
    let statuses = if expression.reads_status() {
        catalog.status_fields()
    } else {
        Vec::new()
    };
    join(out, expression, |out, condition| {
        let value = &condition.value;
        match &condition.term {
            Term::System { column, compare } => {
                let literal = system_literal(column, *compare, value)?;
                let held = format!("{}.{column}", items.alias);
                compared(out, |out| out.push(&held), *compare, &literal);
            }
            Term::Property { name, op } => property(out, items, name, *op, value),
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

fn join<S: Sink>(
    out: &mut S,
    expression: &Expression,
    mut each: impl FnMut(&mut S, &Condition) -> Result<()>,
) -> Result<()> {
    let joiner = if expression.any { " OR " } else { " AND " };
    out.push("(");
    for (at, condition) in expression.conditions.iter().enumerate() {
        if at > 0 {
            out.push(joiner);
        }
        each(out, condition)?;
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
    join(out, expression, |out, condition| {
        out.push("(");
        match &condition.term {
            Term::Property { name, op } => held_property(
                out,
                |out| held(out, name),
                |out| kind(out, name),
                *op,
                &condition.value,
                Texts::Bytes,
            ),
            Term::System { column, compare } => {
                let literal = system_literal(column, *compare, &condition.value)?;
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

/// A row filter that names only columns `has_column` says the table declares.
pub fn table_filter(filter: &str, has_column: impl Fn(&str) -> bool) -> Result<Expression> {
    let expression = parse_rows(filter)?;
    for condition in &expression.conditions {
        if let Term::Property { name, .. } = &condition.term
            && !has_column(name)
        {
            return Err(RuleError::validation(format!(
                "The table declares no column \"{name}\"."
            )));
        }
    }
    Ok(expression)
}

/// A column a table adds up, by the way it adds.
#[derive(Clone, Debug, PartialEq)]
pub struct Adding {
    pub name: String,
    pub kind: String,
    pub way: String,
}

/// The columns of `columns` that add up and that a client can name.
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

/// `count` counts the rows that hold any value. `number` gives a value held as a number, `typed` a date as itself (`order_value_key_sql`), and `held` the value as stored. A total takes only the values the column's own type takes: an `integer` column's whole numbers in the exact range, and a `datetime` column's times as `datetime_instant_sql` reads them. A datetime extremum is answered as UTC text.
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
