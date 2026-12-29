//! The listing grammar's `filter` as values, so an app builds and edits a filter without writing the grammar by hand.
//!
//! `FilterExpression::decode(&expression.encode()?)` gives back the same expression, except that the join of an expression or group with one node is not in the text and reads back as `All`. `encode` of decoded text is canonical: one space between words, none inside parentheses or brackets, quotes and backslashes escaped, numbers in their shortest decimal spelling.

use serde::{Deserialize, Serialize};

use super::{
    Compare, Condition, Expression, Field, Literal, MAX_AWAY, Membership, Node, Op, RelativeDate,
    Term, membership_op, parse, refused, system_literal, term,
};
use crate::error::Result;

/// One level of a filter: its conditions and groups joined by `AND`, or all by `OR`, never both. The grammar allows a group inside the expression and no group inside a group, which `encode` and `decode` refuse.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterExpression {
    pub join: FilterJoin,
    pub conditions: Vec<FilterNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FilterNode {
    Condition(FilterCondition),
    /// Conditions in parentheses, joined as the group says.
    Group(FilterExpression),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterJoin {
    All,
    Any,
}

/// `value` is `None` exactly where the operator takes none (`exists`, `not_exists`), and a list exactly with `in`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilterCondition {
    pub field: FilterField,
    pub operator: FilterOperator,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<FilterValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FilterField {
    System {
        name: SystemField,
    },
    Property {
        name: String,
    },
    /// `properties.<field>.<member>`: a member of the objects in the list `<field>` holds, compared with `eq` or `in`.
    Member {
        field: String,
        member: String,
    },
    Tags,
    StatusGroup,
    /// Out of the bin, with a host out of the bin. Compared with `eq`, `neq` or `in` and booleans.
    Part,
    Edge {
        edge_type: String,
        direction: EdgeDirection,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemField {
    State,
    Type,
    Source,
    OccurredAt,
    CreatedAt,
    UpdatedAt,
    Tier,
    Version,
    Id,
    SourceId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeDirection {
    Outbound,
    Backref,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOperator {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
    Contains,
    StartsWith,
    /// The field equals any value of the list; on `tags`, the item holds any of them.
    In,
    Exists,
    NotExists,
}

/// A literal, or the list of one to 50 literals `in` takes. The grammar has no `null`: `not_exists` asks for an absent or
/// null property.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FilterValue {
    Text(String),
    Number(f64),
    Bool(bool),
    /// Compared as a whole day, week, month or year, where a date as text is its midnight in UTC.
    Relative(RelativeDate),
    List(Vec<FilterValue>),
}

const OPERATORS: [FilterOperator; 11] = [
    FilterOperator::Eq,
    FilterOperator::Neq,
    FilterOperator::Gt,
    FilterOperator::Gte,
    FilterOperator::Lt,
    FilterOperator::Lte,
    FilterOperator::Contains,
    FilterOperator::StartsWith,
    FilterOperator::In,
    FilterOperator::Exists,
    FilterOperator::NotExists,
];

impl FilterExpression {
    pub fn encode(&self) -> Result<String> {
        let text = self.write()?;
        let read = Self::decode(&text)?;
        if !self.reads_as(&read) {
            return Err(refused(format!(
                "The filter does not read back as it was built: {text}"
            )));
        }
        Ok(text)
    }

    fn write(&self) -> Result<String> {
        let mut parts = Vec::with_capacity(self.conditions.len());
        for node in &self.conditions {
            parts.push(match node {
                FilterNode::Condition(condition) => condition.encode()?,
                FilterNode::Group(group) => format!("({})", group.write()?),
            });
        }
        let joiner = match self.join {
            FilterJoin::All => " AND ",
            FilterJoin::Any => " OR ",
        };
        Ok(parts.join(joiner))
    }

    /// The join of one node is not in the text, so it reads back as `All`.
    fn reads_as(&self, read: &FilterExpression) -> bool {
        (read.join == self.join || self.conditions.len() < 2)
            && read.conditions.len() == self.conditions.len()
            && self
                .conditions
                .iter()
                .zip(&read.conditions)
                .all(|pair| match pair {
                    (FilterNode::Group(built), FilterNode::Group(read)) => built.reads_as(read),
                    (built, read) => built == read,
                })
    }

    pub fn decode(text: &str) -> Result<FilterExpression> {
        Self::read(&parse(text)?)
    }

    fn read(expression: &Expression) -> Result<FilterExpression> {
        let conditions = expression
            .nodes
            .iter()
            .map(|node| match node {
                Node::Condition(Condition { term, value }) => {
                    FilterCondition::read(term, value).map(FilterNode::Condition)
                }
                Node::Membership(Membership { term, values }) => {
                    FilterCondition::read_members(term, values).map(FilterNode::Condition)
                }
                Node::Group(group) => Self::read(group).map(FilterNode::Group),
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(FilterExpression {
            join: if expression.any {
                FilterJoin::Any
            } else {
                FilterJoin::All
            },
            conditions,
        })
    }
}

impl FilterCondition {
    fn encode(&self) -> Result<String> {
        let field = self.field.encode()?;
        let operator = self.operator.name();
        let in_list = self.operator == FilterOperator::In;
        match (self.operator.takes_value(), &self.value) {
            (true, Some(value)) if matches!(value, FilterValue::List(_)) == in_list => {
                Ok(format!("{field} {operator} {}", value.encode()?))
            }
            (true, Some(_)) => Err(refused(format!(
                "Operator \"{operator}\" takes {}",
                if in_list { "a list" } else { "a single value" }
            ))),
            (false, None) => Ok(format!("{field} {operator}")),
            (true, None) => Err(refused(format!("Operator \"{operator}\" takes a value"))),
            (false, Some(_)) => Err(refused(format!("Operator \"{operator}\" takes no value"))),
        }
    }

    fn read(term: &Term, value: &Literal) -> Result<FilterCondition> {
        let (field, operator) = Self::named(term, value)?;
        Ok(FilterCondition {
            field,
            operator,
            value: FilterValue::read(value),
        })
    }

    fn read_members(term: &Term, values: &[Literal]) -> Result<FilterCondition> {
        let mut field = None;
        let mut list = Vec::with_capacity(values.len());
        for value in values {
            field = Some(Self::named(term, value)?.0);
            list.push(FilterValue::read(value).ok_or_else(|| refused("A list holds no null"))?);
        }
        Ok(FilterCondition {
            field: field.ok_or_else(|| refused("A list needs at least one value"))?,
            operator: FilterOperator::In,
            value: Some(FilterValue::List(list)),
        })
    }

    /// The field a term reads and the operator it applies, after the checks that name the value's kind.
    fn named(term: &Term, value: &Literal) -> Result<(FilterField, FilterOperator)> {
        Ok(match term {
            Term::System { column, compare } => {
                system_literal(column, *compare, value)?;
                let name = SystemField::named(column)
                    .ok_or_else(|| refused(format!("Unknown field \"{column}\"")))?;
                (
                    FilterField::System { name },
                    FilterOperator::from_op(Op::Compare(*compare)),
                )
            }
            Term::Property { name, op } => (
                FilterField::Property { name: name.clone() },
                FilterOperator::from_op(*op),
            ),
            Term::Entry { field, member } => (
                FilterField::Member {
                    field: field.clone(),
                    member: member.clone(),
                },
                FilterOperator::Eq,
            ),
            Term::TagHeld => (FilterField::Tags, FilterOperator::Contains),
            Term::TagsPresent(present) => (
                FilterField::Tags,
                if *present {
                    FilterOperator::Exists
                } else {
                    FilterOperator::NotExists
                },
            ),
            Term::Edge {
                edge_type,
                backref,
                negated,
                to_item,
            } => (
                FilterField::Edge {
                    edge_type: edge_type.clone(),
                    direction: if *backref {
                        EdgeDirection::Backref
                    } else {
                        EdgeDirection::Outbound
                    },
                },
                match (negated, to_item) {
                    (false, true) => FilterOperator::Eq,
                    (true, true) => FilterOperator::Neq,
                    (false, false) => FilterOperator::Exists,
                    (true, false) => FilterOperator::NotExists,
                },
            ),
            Term::StatusGroup(op) => (FilterField::StatusGroup, FilterOperator::from_op(*op)),
            Term::Part(compare) => (
                FilterField::Part,
                FilterOperator::from_op(Op::Compare(*compare)),
            ),
        })
    }
}

impl FilterField {
    /// In the order the refusal message lists them.
    pub fn operators(&self) -> Vec<FilterOperator> {
        OPERATORS
            .into_iter()
            .filter(|operator| {
                let field = self.parsed();
                let op = operator.op().unwrap_or_else(|| membership_op(&field));
                term(field, op).is_ok()
            })
            .collect()
    }

    fn parsed(&self) -> Field {
        match self {
            FilterField::System { name } => Field::System(name.name()),
            FilterField::Property { name } => Field::Property(name.clone()),
            FilterField::Member { field, member } => Field::Entry {
                field: field.clone(),
                member: member.clone(),
            },
            FilterField::Tags => Field::Tags,
            FilterField::StatusGroup => Field::StatusGroup,
            FilterField::Part => Field::Part,
            FilterField::Edge {
                edge_type,
                direction,
            } => Field::Edge {
                edge_type: edge_type.clone(),
                backref: *direction == EdgeDirection::Backref,
            },
        }
    }

    fn encode(&self) -> Result<String> {
        Ok(match self {
            FilterField::System { name } => name.name().to_string(),
            FilterField::Property { name } => format!("properties.{}", property_name(name)?),
            FilterField::Member { field, member } => format!(
                "properties.{}.{}",
                property_name(field)?,
                property_name(member)?
            ),
            FilterField::Tags => "tags".into(),
            FilterField::StatusGroup => super::STATUS_GROUP.into(),
            FilterField::Part => super::PART.into(),
            FilterField::Edge {
                edge_type,
                direction,
            } => match direction {
                EdgeDirection::Outbound => format!("edge[{edge_type}]"),
                EdgeDirection::Backref => format!("backref[{edge_type}]"),
            },
        })
    }
}

fn property_name(name: &str) -> Result<&str> {
    let mut chars = name.chars();
    let valid = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if valid {
        Ok(name)
    } else {
        Err(refused(format!(
            "Invalid property name \"{name}\". Property names must match /^[a-zA-Z_][a-zA-Z0-9_]*$/"
        )))
    }
}

impl SystemField {
    fn name(self) -> &'static str {
        match self {
            SystemField::State => "state",
            SystemField::Type => "type",
            SystemField::Source => "source",
            SystemField::OccurredAt => "occurred_at",
            SystemField::CreatedAt => "created_at",
            SystemField::UpdatedAt => "updated_at",
            SystemField::Tier => "tier",
            SystemField::Version => "version",
            SystemField::Id => "id",
            SystemField::SourceId => "source_id",
        }
    }

    fn named(column: &str) -> Option<SystemField> {
        [
            SystemField::State,
            SystemField::Type,
            SystemField::Source,
            SystemField::OccurredAt,
            SystemField::CreatedAt,
            SystemField::UpdatedAt,
            SystemField::Tier,
            SystemField::Version,
            SystemField::Id,
            SystemField::SourceId,
        ]
        .into_iter()
        .find(|field| field.name() == column)
    }
}

impl FilterOperator {
    pub fn takes_value(self) -> bool {
        self == FilterOperator::In || matches!(self.op(), Some(Op::Compare(_)))
    }

    /// `None` for `in`, which no single operator of a term names.
    fn op(self) -> Option<Op> {
        Some(match self {
            FilterOperator::Eq => Op::Compare(Compare::Eq),
            FilterOperator::Neq => Op::Compare(Compare::Neq),
            FilterOperator::Gt => Op::Compare(Compare::Gt),
            FilterOperator::Gte => Op::Compare(Compare::Gte),
            FilterOperator::Lt => Op::Compare(Compare::Lt),
            FilterOperator::Lte => Op::Compare(Compare::Lte),
            FilterOperator::Contains => Op::Compare(Compare::Contains),
            FilterOperator::StartsWith => Op::Compare(Compare::StartsWith),
            FilterOperator::In => return None,
            FilterOperator::Exists => Op::Exists,
            FilterOperator::NotExists => Op::NotExists,
        })
    }

    fn from_op(op: Op) -> FilterOperator {
        OPERATORS
            .into_iter()
            .find(|operator| operator.op() == Some(op))
            .expect("every operator the parser reads has a model operator")
    }

    fn name(self) -> &'static str {
        self.op().map_or("in", Op::name)
    }
}

impl FilterValue {
    fn read(literal: &Literal) -> Option<FilterValue> {
        Some(match literal {
            Literal::Text(text) => FilterValue::Text(text.clone()),
            Literal::Number(number) => FilterValue::Number(*number),
            Literal::Bool(flag) => FilterValue::Bool(*flag),
            Literal::Relative(relative) => FilterValue::Relative(*relative),
            Literal::Null => return None,
        })
    }

    fn encode(&self) -> Result<String> {
        match self {
            FilterValue::Text(text) => Ok(format!(
                "\"{}\"",
                text.replace('\\', "\\\\").replace('"', "\\\"")
            )),
            // Rust writes the fewest digits that read back as the same double, in fixed notation: the grammar takes no exponent.
            FilterValue::Number(number) => {
                if !number.is_finite() {
                    return Err(refused(format!("Number out of range \"{number}\"")));
                }
                Ok(number.to_string())
            }
            FilterValue::Bool(flag) => Ok(flag.to_string()),
            FilterValue::Relative(relative) => {
                if !(-MAX_AWAY..=MAX_AWAY).contains(&relative.offset) {
                    return Err(refused(format!(
                        "A date relative to today is at most {MAX_AWAY} days, weeks, months or years away, not {}",
                        relative.offset
                    )));
                }
                Ok(relative.to_string())
            }
            FilterValue::List(values) => {
                let mut written = Vec::with_capacity(values.len());
                for value in values {
                    if matches!(value, FilterValue::List(_)) {
                        return Err(refused(
                            "A list holds text, numbers, booleans and dates relative to today, not a list",
                        ));
                    }
                    written.push(value.encode()?);
                }
                Ok(format!("[{}]", written.join(", ")))
            }
        }
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
