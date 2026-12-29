//! The listing grammar's `filter` as values: an app builds a filter, and
//! edits a saved one, without writing the server's grammar by hand.

use crate::MarfaError;
use crate::guard::guarded;

/// One level of a filter: its conditions and groups, and the one word that joins them.
/// The grammar joins every one with `AND` or every one with `OR`, never both.
/// A group holds conditions only: a group inside a group is refused when the filter is encoded.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FilterExpression {
    pub join: FilterJoin,
    pub conditions: Vec<FilterNode>,
}

/// A condition, or conditions in parentheses joined as the group says.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FilterNode {
    Condition { condition: FilterCondition },
    Group { group: FilterExpression },
}

/// `All` joins the conditions with `AND`, `Any` with `OR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FilterJoin {
    All,
    Any,
}

/// One condition. `value` is `nil` exactly where the operator takes none.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FilterCondition {
    pub field: FilterField,
    pub operator: FilterOperator,
    pub value: Option<FilterValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FilterField {
    System {
        name: SystemField,
    },
    /// `properties.<name>`.
    Property {
        name: String,
    },
    /// `properties.<field>.<member>`, compared with `eq` or `in`.
    Member {
        field: String,
        member: String,
    },
    Tags,
    StatusGroup,
    /// Whether the item is a part of another, compared with `eq`, `neq` or `in` and booleans.
    Part,
    Edge {
        edge_type: String,
        direction: EdgeDirection,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EdgeDirection {
    Outbound,
    Backref,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FilterOperator {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
    Contains,
    StartsWith,
    /// Takes a list of one to fifty values, and selects what an `OR` of `eq` on each selects, or of `contains` on `tags`.
    In,
    Exists,
    NotExists,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FilterValue {
    Text {
        value: String,
    },
    Number {
        value: f64,
    },
    Bool {
        value: bool,
    },
    /// A whole day, week, month or year counted from the reader's today, `offset` units on, from -9999 to 9999.
    Relative {
        unit: DateUnit,
        offset: i32,
    },
    /// The values of an `in` condition, none of them a list.
    List {
        values: Vec<FilterValue>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DateUnit {
    Day,
    /// Weeks begin on Monday.
    Week,
    Month,
    Year,
}

guarded! {
    /// The expression's text in the listing grammar, refused with the server's `validation_error` where the server would refuse it.
    pub fn encode_filter(expression: FilterExpression) -> Result<String, MarfaError> {
        Ok(marfa_core::FilterExpression::from(expression)
            .encode()
            .map_err(marfa_core::CoreError::from)?)
    }
}

guarded! {
    /// The expression a text in the listing grammar holds, refused with the server's `validation_error` and message where the server refuses it.
    pub fn decode_filter(text: String) -> Result<FilterExpression, MarfaError> {
        Ok(marfa_core::FilterExpression::decode(&text)
            .map_err(marfa_core::CoreError::from)?
            .into())
    }
}

guarded! {
    /// When a list or a search with this filter next answers differently by the date alone, as RFC 3339 in UTC: the next start of a day in `time_zone`, or in the device's zone where none is named.
    /// `nil` where the filter holds no date relative to today.
    pub fn filter_changes_at(filter: String, time_zone: Option<String>) -> Result<Option<String>, MarfaError> {
        Ok(marfa_core::filter_changes_at(&filter, time_zone.as_deref())?)
    }
}

/// The operators the grammar takes on a field.
// unguarded: lists operators from a table, with no error in its answer to carry a fault.
#[uniffi::export]
pub fn filter_operators(field: FilterField) -> Vec<FilterOperator> {
    marfa_core::FilterField::from(field)
        .operators()
        .into_iter()
        .map(FilterOperator::from)
        .collect()
}

macro_rules! same_enum {
    ($name:ident { $($variant:ident),* $(,)? }) => {
        impl From<$name> for marfa_core::$name {
            fn from(value: $name) -> Self {
                match value {
                    $($name::$variant => marfa_core::$name::$variant,)*
                }
            }
        }
        impl From<marfa_core::$name> for $name {
            fn from(value: marfa_core::$name) -> Self {
                match value {
                    $(marfa_core::$name::$variant => $name::$variant,)*
                }
            }
        }
    };
}

same_enum!(FilterJoin { All, Any });
same_enum!(EdgeDirection { Outbound, Backref });
same_enum!(SystemField {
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
});
same_enum!(FilterOperator {
    Eq,
    Neq,
    Gt,
    Gte,
    Lt,
    Lte,
    Contains,
    StartsWith,
    In,
    Exists,
    NotExists,
});

impl From<DateUnit> for marfa_core::DateBucket {
    fn from(value: DateUnit) -> Self {
        match value {
            DateUnit::Day => marfa_core::DateBucket::Day,
            DateUnit::Week => marfa_core::DateBucket::Week,
            DateUnit::Month => marfa_core::DateBucket::Month,
            DateUnit::Year => marfa_core::DateBucket::Year,
        }
    }
}

impl From<marfa_core::DateBucket> for DateUnit {
    fn from(value: marfa_core::DateBucket) -> Self {
        match value {
            marfa_core::DateBucket::Day => DateUnit::Day,
            marfa_core::DateBucket::Week => DateUnit::Week,
            marfa_core::DateBucket::Month => DateUnit::Month,
            marfa_core::DateBucket::Year => DateUnit::Year,
        }
    }
}

impl From<FilterExpression> for marfa_core::FilterExpression {
    fn from(value: FilterExpression) -> Self {
        marfa_core::FilterExpression {
            join: value.join.into(),
            conditions: value.conditions.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<marfa_core::FilterExpression> for FilterExpression {
    fn from(value: marfa_core::FilterExpression) -> Self {
        FilterExpression {
            join: value.join.into(),
            conditions: value.conditions.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<FilterNode> for marfa_core::FilterNode {
    fn from(value: FilterNode) -> Self {
        match value {
            FilterNode::Condition { condition } => {
                marfa_core::FilterNode::Condition(condition.into())
            }
            FilterNode::Group { group } => marfa_core::FilterNode::Group(group.into()),
        }
    }
}

impl From<marfa_core::FilterNode> for FilterNode {
    fn from(value: marfa_core::FilterNode) -> Self {
        match value {
            marfa_core::FilterNode::Condition(condition) => FilterNode::Condition {
                condition: condition.into(),
            },
            marfa_core::FilterNode::Group(group) => FilterNode::Group {
                group: group.into(),
            },
        }
    }
}

impl From<FilterCondition> for marfa_core::FilterCondition {
    fn from(value: FilterCondition) -> Self {
        marfa_core::FilterCondition {
            field: value.field.into(),
            operator: value.operator.into(),
            value: value.value.map(Into::into),
        }
    }
}

impl From<marfa_core::FilterCondition> for FilterCondition {
    fn from(value: marfa_core::FilterCondition) -> Self {
        FilterCondition {
            field: value.field.into(),
            operator: value.operator.into(),
            value: value.value.map(Into::into),
        }
    }
}

impl From<FilterField> for marfa_core::FilterField {
    fn from(value: FilterField) -> Self {
        use marfa_core::FilterField as F;
        match value {
            FilterField::System { name } => F::System { name: name.into() },
            FilterField::Property { name } => F::Property { name },
            FilterField::Member { field, member } => F::Member { field, member },
            FilterField::Tags => F::Tags,
            FilterField::StatusGroup => F::StatusGroup,
            FilterField::Part => F::Part,
            FilterField::Edge {
                edge_type,
                direction,
            } => F::Edge {
                edge_type,
                direction: direction.into(),
            },
        }
    }
}

impl From<marfa_core::FilterField> for FilterField {
    fn from(value: marfa_core::FilterField) -> Self {
        use marfa_core::FilterField as F;
        match value {
            F::System { name } => FilterField::System { name: name.into() },
            F::Property { name } => FilterField::Property { name },
            F::Member { field, member } => FilterField::Member { field, member },
            F::Tags => FilterField::Tags,
            F::StatusGroup => FilterField::StatusGroup,
            F::Part => FilterField::Part,
            F::Edge {
                edge_type,
                direction,
            } => FilterField::Edge {
                edge_type,
                direction: direction.into(),
            },
        }
    }
}

impl From<FilterValue> for marfa_core::FilterValue {
    fn from(value: FilterValue) -> Self {
        match value {
            FilterValue::Text { value } => marfa_core::FilterValue::Text(value),
            FilterValue::Number { value } => marfa_core::FilterValue::Number(value),
            FilterValue::Bool { value } => marfa_core::FilterValue::Bool(value),
            FilterValue::Relative { unit, offset } => {
                marfa_core::FilterValue::Relative(marfa_core::RelativeDate {
                    unit: unit.into(),
                    offset,
                })
            }
            FilterValue::List { values } => {
                marfa_core::FilterValue::List(values.into_iter().map(Into::into).collect())
            }
        }
    }
}

impl From<marfa_core::FilterValue> for FilterValue {
    fn from(value: marfa_core::FilterValue) -> Self {
        match value {
            marfa_core::FilterValue::Text(value) => FilterValue::Text { value },
            marfa_core::FilterValue::Number(value) => FilterValue::Number { value },
            marfa_core::FilterValue::Bool(value) => FilterValue::Bool { value },
            marfa_core::FilterValue::Relative(relative) => FilterValue::Relative {
                unit: relative.unit.into(),
                offset: relative.offset,
            },
            marfa_core::FilterValue::List(values) => FilterValue::List {
                values: values.into_iter().map(Into::into).collect(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn condition(
        field: FilterField,
        operator: FilterOperator,
        value: Option<FilterValue>,
    ) -> FilterNode {
        FilterNode::Condition {
            condition: FilterCondition {
                field,
                operator,
                value,
            },
        }
    }

    fn text(value: &str) -> FilterValue {
        FilterValue::Text {
            value: value.into(),
        }
    }

    #[test]
    fn encodes_and_decodes_groups_and_lists() {
        let expression = FilterExpression {
            join: FilterJoin::All,
            conditions: vec![
                FilterNode::Group {
                    group: FilterExpression {
                        join: FilterJoin::Any,
                        conditions: vec![
                            condition(
                                FilterField::Property {
                                    name: "status".into(),
                                },
                                FilterOperator::In,
                                Some(FilterValue::List {
                                    values: vec![text("open"), text("blocked")],
                                }),
                            ),
                            condition(
                                FilterField::Tags,
                                FilterOperator::Contains,
                                Some(text("urgent")),
                            ),
                        ],
                    },
                },
                condition(
                    FilterField::System {
                        name: SystemField::State,
                    },
                    FilterOperator::Eq,
                    Some(text("active")),
                ),
            ],
        };
        let encoded = encode_filter(expression.clone()).unwrap();
        assert_eq!(
            encoded,
            "(properties.status in [\"open\", \"blocked\"] OR tags contains \"urgent\") AND state eq \"active\""
        );
        assert_eq!(decode_filter(encoded).unwrap(), expression);
        assert!(
            filter_operators(FilterField::Property { name: "x".into() })
                .contains(&FilterOperator::In)
        );
    }

    #[test]
    fn refuses_a_group_inside_a_group() {
        let inner = FilterNode::Group {
            group: FilterExpression {
                join: FilterJoin::All,
                conditions: vec![condition(FilterField::Tags, FilterOperator::Exists, None)],
            },
        };
        let expression = FilterExpression {
            join: FilterJoin::All,
            conditions: vec![FilterNode::Group {
                group: FilterExpression {
                    join: FilterJoin::Any,
                    conditions: vec![inner],
                },
            }],
        };
        assert!(matches!(
            encode_filter(expression),
            Err(MarfaError::Validation { .. })
        ));
    }

    #[test]
    fn encodes_and_decodes_through_the_binding_types() {
        let expression = FilterExpression {
            join: FilterJoin::Any,
            conditions: vec![
                condition(
                    FilterField::Member {
                        field: "emails".into(),
                        member: "address".into(),
                    },
                    FilterOperator::Eq,
                    Some(FilterValue::Text {
                        value: "say \"hi\", \u{1F389}".into(),
                    }),
                ),
                condition(
                    FilterField::Edge {
                        edge_type: "in-folder".into(),
                        direction: EdgeDirection::Backref,
                    },
                    FilterOperator::NotExists,
                    None,
                ),
                condition(
                    FilterField::System {
                        name: SystemField::Version,
                    },
                    FilterOperator::Gte,
                    Some(FilterValue::Number { value: 2.5 }),
                ),
                condition(
                    FilterField::System {
                        name: SystemField::UpdatedAt,
                    },
                    FilterOperator::Gt,
                    Some(FilterValue::Relative {
                        unit: DateUnit::Week,
                        offset: -1,
                    }),
                ),
            ],
        };
        let text = encode_filter(expression.clone()).unwrap();
        assert_eq!(
            text,
            "properties.emails.address eq \"say \\\"hi\\\", \u{1F389}\" OR backref[in-folder] not_exists OR version gte 2.5 OR updated_at gt this_week-1"
        );
        assert_eq!(decode_filter(text).unwrap(), expression);
        assert_eq!(
            filter_operators(FilterField::Tags),
            [
                FilterOperator::Contains,
                FilterOperator::In,
                FilterOperator::Exists,
                FilterOperator::NotExists
            ]
        );
    }

    #[test]
    fn refuses_as_a_validation_error_with_the_servers_message() {
        match decode_filter("tags eq \"x\"".into()) {
            Err(MarfaError::Validation { code, message, .. }) => {
                assert_eq!(code, "validation_error");
                assert_eq!(
                    message,
                    "validation (validation_error): Operator \"eq\" is not valid for \"tags\". Use: contains, in, exists, not_exists"
                );
            }
            other => panic!("expected a validation refusal, got {other:?}"),
        }
    }
}
