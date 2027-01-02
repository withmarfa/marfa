use std::collections::HashSet;

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::Result;
use crate::error::CoreError;
use crate::filter;
use crate::model::{Item, ItemState, ListFilters, Sort, SortDirection, SortField, TagCount};
use crate::store::{self, Unreadable};
use marfa_rules::RuleError;
use marfa_rules::catalog::Catalog;
use marfa_rules::query as rules;
use marfa_rules::query::escape_like;

/// A row of a type that is not hidden (`items/hidden-types`).
pub(crate) const VISIBLE: &str = "items.type NOT GLOB 'system.*' AND items.type NOT GLOB 'app.*'";

/// A local create has no listing mark until the server answers.
pub(crate) const LISTED: &str = "NOT EXISTS (SELECT 1 FROM meta WHERE value = 'false'
       AND key IN ('item_listed/' || items.id, 'item_unlisted_before/' || items.id))";

pub(crate) fn list(
    conn: &Connection,
    catalog: &Catalog,
    filters: &ListFilters,
    sort: Option<Sort>,
) -> Result<Vec<Item>> {
    list_with(conn, catalog, filters, sort, &mut Unreadable::Refuse)
}

pub(crate) fn list_with(
    conn: &Connection,
    catalog: &Catalog,
    filters: &ListFilters,
    sort: Option<Sort>,
    unreadable: &mut Unreadable,
) -> Result<Vec<Item>> {
    let selection = selection(conn, catalog, filters, sort)?;
    let mut items = selection.items(conn, unreadable)?;
    store::restored::at_version_shown(conn, &mut items)?;
    Ok(items)
}

pub(crate) fn list_ids(
    conn: &Connection,
    catalog: &Catalog,
    filters: &ListFilters,
    sort: Option<Sort>,
) -> Result<Vec<String>> {
    let selection = selection(conn, catalog, filters, sort)?;
    selection.ids(conn)
}

const MOST_AMONG: usize = 1_000;

pub(crate) fn list_ids_among(
    conn: &Connection,
    catalog: &Catalog,
    ids: &[String],
    filters: &ListFilters,
    sort: Option<Sort>,
) -> Result<(Vec<String>, bool)> {
    if ids.len() > MOST_AMONG {
        return Err(RuleError::validation(format!("Maximum {MOST_AMONG} ids per call")).into());
    }
    if filters.limit.is_some() || filters.offset.is_some() {
        let named: HashSet<&String> = ids.iter().collect();
        let mut listed = list_ids(conn, catalog, filters, sort)?;
        listed.retain(|id| named.contains(id));
        return Ok((listed, true));
    }
    let anywhere = ListFilters {
        beneath: None,
        ..filters.clone()
    };
    let mut selection = selection(conn, catalog, &anywhere, sort)?;
    if let Some(root) = &filters.beneath {
        selection.where_sql.push_str(" AND ");
        selection.where_sql.push_str(&filter::is_beneath_sql());
        selection.values.push(Value::String(root.clone()));
    }
    let ids = json!(ids).to_string();
    let everything = filter::moves_unnamed(conn, filters, &ids)?;
    Ok((selection.ids_among(conn, ids)?, everything))
}

fn selection(
    conn: &Connection,
    catalog: &Catalog,
    filters: &ListFilters,
    sort: Option<Sort>,
) -> Result<Selection> {
    let mut clauses: Vec<String> = Vec::new();
    let mut values: Vec<Value> = Vec::new();
    let sort = ordered(filters, sort)?;
    let zone = crate::zone::named(filters.time_zone.as_deref())?;

    clauses.push(LISTED.into());
    // A list of the bin alone is the bin, which holds hidden items as the server's does
    // (`device/read-hidden-bin`).
    let bin = filters.bin_alone();
    narrow_by_types(
        catalog,
        filters.types.as_deref(),
        bin,
        &mut clauses,
        &mut values,
    )?;
    narrow_by_states(
        filters.states.as_deref(),
        filters.all_states,
        &mut clauses,
        &mut values,
    )?;
    if let Some(tier) = filters.tier {
        clauses.push("tier = ?".into());
        values.push(Value::String(tier.as_str().into()));
    }
    narrow_by_source(filters.source.as_deref(), &mut clauses, &mut values)?;
    narrow_by_tags(&filters.tags, &mut clauses, &mut values)?;
    narrow_by_own_time(
        filters.occurred_after.as_deref(),
        filters.occurred_before.as_deref(),
        &mut clauses,
        &mut values,
    )?;
    narrow_by_change_time(
        filters.updated_after.as_deref(),
        filters.updated_before.as_deref(),
        &mut clauses,
        &mut values,
    )?;
    filter::narrow(
        filters.filter.as_deref(),
        filters.beneath.as_deref(),
        zone.as_ref(),
        &store::whole_edge_types(conn)?,
        catalog,
        &mut clauses,
        &mut values,
    )?;
    selection_where(&clauses, &values, sort, filters.limit, filters.offset)
}

// SQLite orders text by bytes, as the server's tag list does.
pub(crate) fn tag_counts(conn: &Connection) -> Result<Vec<TagCount>> {
    let sql = format!(
        "SELECT tags.tag, COUNT(*) AS carried FROM tags
           JOIN items ON items.id = tags.item_id
          WHERE items.state = 'active' AND {VISIBLE} AND {LISTED}
          GROUP BY tags.tag
          ORDER BY carried DESC, tags.tag ASC"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    let rows = statement.query_map([], |row| {
        Ok(TagCount {
            tag: row.get(0)?,
            count: row.get::<_, i64>(1)? as u64,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The order a list is answered in. A named `updated_after` orders by
/// `updated_at` and then id, ascending, the only order a caller can resume
/// from, so a list naming another is refused, as the server refuses it.
fn ordered(filters: &ListFilters, sort: Option<Sort>) -> Result<Sort> {
    match (sort, filters.updated_after.is_some()) {
        (None, _) => Ok(Sort::unnamed(filters)),
        (Some(sort), true) if sort != Sort::RESUMED => Err(CoreError::Validation {
            server: None,
            code: "validation_error".into(),
            message: "updated_after orders by updated_at, ascending; leave out sort and direction"
                .into(),
            details: None,
        }),
        (Some(sort), _) => Ok(sort),
    }
}

/// The items stamped with exactly this source (`search-and-filters/source-narrows`); a blank one is refused.
pub(crate) fn narrow_by_source(
    source: Option<&str>,
    clauses: &mut Vec<String>,
    values: &mut Vec<Value>,
) -> Result<()> {
    if let Some(source) = source {
        rules::refuse_blank_source(source)?;
        clauses.push("items.source = ?".into());
        values.push(Value::String(source.into()));
    }
    Ok(())
}

/// The lower end is inclusive, so a caller resuming from the latest `updated_at` it holds misses no row that shares the instant; the upper end is exclusive.
pub(crate) fn narrow_by_change_time(
    after: Option<&str>,
    before: Option<&str>,
    clauses: &mut Vec<String>,
    values: &mut Vec<Value>,
) -> Result<()> {
    if let Some(after) = after {
        clauses.push("items.updated_at >= ?".into());
        values.push(Value::String(marfa_rules::time::normalize_bound(
            after,
            "updated_after",
        )?));
    }
    if let Some(before) = before {
        clauses.push("items.updated_at < ?".into());
        values.push(Value::String(marfa_rules::time::normalize_bound(
            before,
            "updated_before",
        )?));
    }
    Ok(())
}

/// Both ends exclusive, as on the server: the row sitting on a bound is left
/// out. One end alone narrows by that end.
pub(crate) fn narrow_by_own_time(
    after: Option<&str>,
    before: Option<&str>,
    clauses: &mut Vec<String>,
    values: &mut Vec<Value>,
) -> Result<()> {
    if let Some(after) = after {
        clauses.push("items.occurred_at > ?".into());
        values.push(Value::String(marfa_rules::time::normalize_bound(
            after,
            "occurred_after",
        )?));
    }
    if let Some(before) = before {
        clauses.push("items.occurred_at < ?".into());
        values.push(Value::String(marfa_rules::time::normalize_bound(
            before,
            "occurred_before",
        )?));
    }
    Ok(())
}

pub(crate) fn list_where(
    conn: &Connection,
    clauses: &[String],
    values: &[Value],
    sort: Sort,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<Item>> {
    list_where_with(
        conn,
        clauses,
        values,
        sort,
        limit,
        offset,
        &mut Unreadable::Refuse,
    )
}

pub(crate) fn ids_where(
    conn: &Connection,
    clauses: &[String],
    values: &[Value],
) -> Result<Vec<String>> {
    selection_where(clauses, values, Sort::default(), None, None)?.ids(conn)
}

pub(crate) fn list_where_with(
    conn: &Connection,
    clauses: &[String],
    values: &[Value],
    sort: Sort,
    limit: Option<u32>,
    offset: Option<u32>,
    unreadable: &mut Unreadable,
) -> Result<Vec<Item>> {
    let selection = selection_where(clauses, values, sort, limit, offset)?;
    selection.items(conn, unreadable)
}

fn selection_where(
    clauses: &[String],
    values: &[Value],
    sort: Sort,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Selection> {
    let where_sql = if clauses.is_empty() {
        "1 = 1".to_string()
    } else {
        clauses.join(" AND ")
    };
    // The name is spliced into the SQL path, so it is held to the grammar
    // here whoever built the sort.
    if let SortField::Property(name) = &sort.field {
        SortField::property(name)?;
    }
    let order_sql = match &sort.field {
        // Rows with no scalar there go last in either direction, and ties
        // fall to the id ascending in both, as on the server
        // (`search-and-filters/sort-property-*`). A number is compared as a
        // real, as the server compares it, and SQLite puts numbers before
        // text, a boolean being 0 or 1.
        SortField::Property(name) => format!(
            "ORDER BY {expression} {} NULLS LAST, id ASC",
            direction_sql(sort.direction),
            expression =
                rules::property_sort_expression("items.properties", &format!("'$.{name}'")),
        ),
        // As on the server (`search-and-filters/bin-order`).
        SortField::TrashedAt => format!(
            "ORDER BY COALESCE(trashed_at, updated_at) {}, id {}",
            direction_sql(sort.direction),
            direction_sql(sort.direction)
        ),
        field => format!(
            "ORDER BY {field} {}, id {}",
            direction_sql(sort.direction),
            direction_sql(sort.direction)
        ),
    };
    let limit_sql = match (limit, offset) {
        (None, None) => String::new(),
        (limit, offset) => format!(
            "LIMIT {} OFFSET {}",
            limit.map(i64::from).unwrap_or(-1),
            offset.unwrap_or(0)
        ),
    };
    Ok(Selection {
        where_sql,
        order_sql,
        limit_sql,
        values: values.to_vec(),
    })
}

// Not `items.id IN (...)`: SQLite 3.55.0 then walks an index on the state, the whole list.
const AMONG: &str = "(SELECT DISTINCT value AS named_id FROM json_each(?))
    CROSS JOIN items ON items.id = named_id";

struct Selection {
    where_sql: String,
    order_sql: String,
    limit_sql: String,
    values: Vec<Value>,
}

impl Selection {
    fn items(&self, conn: &Connection, unreadable: &mut Unreadable) -> Result<Vec<Item>> {
        store::items_where(
            conn,
            &self.where_sql,
            &self.order_sql,
            &self.limit_sql,
            &self.values,
            unreadable,
        )
    }

    fn ids(&self, conn: &Connection) -> Result<Vec<String>> {
        store::ids_where(
            conn,
            "items",
            &self.where_sql,
            &self.order_sql,
            &self.limit_sql,
            &self.values,
        )
    }

    fn ids_among(&self, conn: &Connection, ids: String) -> Result<Vec<String>> {
        let mut values = vec![Value::String(ids)];
        values.extend_from_slice(&self.values);
        store::ids_where(
            conn,
            AMONG,
            &self.where_sql,
            &self.order_sql,
            &self.limit_sql,
            &values,
        )
    }
}

fn direction_sql(direction: SortDirection) -> &'static str {
    match direction {
        SortDirection::Ascending => "ASC",
        SortDirection::Descending => "DESC",
    }
}

/// A `type` list as the server reads one (`search-and-filters/type-list`): a row matches when any entry selects it. Entries are trimmed, blanks dropped and repeats removed before the list is counted. `*` is refused, as on the server. Unless `hidden`, a hidden row needs an entry naming its type or a hidden ancestor exactly.
pub(crate) fn narrow_by_types(
    catalog: &Catalog,
    types: Option<&[String]>,
    hidden: bool,
    clauses: &mut Vec<String>,
    values: &mut Vec<Value>,
) -> Result<()> {
    let Some(types) = types else {
        if !hidden {
            clauses.push(VISIBLE.into());
        }
        return Ok(());
    };
    let mut alternatives = Vec::new();
    for declared in rules::type_entries(types)? {
        rules::list_entry(declared)?;
        let mut selected = Vec::new();
        narrow_by_type(catalog, Some(declared), &mut selected, values)?;
        if !hidden && !marfa_rules::folder::opens_hidden(declared) {
            selected.push(format!("({VISIBLE})"));
        }
        alternatives.push(format!("({})", selected.join(" AND ")));
        rules::refuse_unknown_type(catalog, Some(declared))?;
    }
    clauses.push(format!("({})", alternatives.join(" OR ")));
    Ok(())
}

/// A `state` list as the server reads one (`search-and-filters/state-list`). An empty list is refused (`state-empty`), and so is one beside `all_states` (`state-any-alone`).
pub(crate) fn narrow_by_states(
    states: Option<&[ItemState]>,
    all_states: bool,
    clauses: &mut Vec<String>,
    values: &mut Vec<Value>,
) -> Result<()> {
    rules::refuse_states(states.map(<[ItemState]>::len), all_states)?;
    match states {
        None if all_states => {}
        None => clauses.push("items.state = 'active'".into()),
        Some(states) => {
            let mut named: Vec<&str> = states.iter().map(|state| state.as_str()).collect();
            named.sort_unstable();
            named.dedup();
            clauses.push(format!(
                "items.state IN ({})",
                vec!["?"; named.len()].join(", ")
            ));
            values.extend(named.into_iter().map(|state| Value::String(state.into())));
        }
    }
    Ok(())
}

/// Shared by the list and the search, so the two cannot answer it differently. A name outside the server's type grammar is refused as the server refuses it.
pub(crate) fn narrow_by_type(
    catalog: &Catalog,
    declared: Option<&str>,
    clauses: &mut Vec<String>,
    values: &mut Vec<Value>,
) -> Result<()> {
    let Some(declared) = rules::declared_type(declared)? else {
        return Ok(());
    };
    let root = Catalog::root(declared);
    let mut alternatives = vec![
        "items.type = ?".to_string(),
        "items.type LIKE ? ESCAPE '\\'".to_string(),
    ];
    values.push(Value::String(root.to_string()));
    values.push(Value::String(format!("{}.%", escape_like(root))));
    let extra = catalog.declared_descendants(root);
    if !extra.is_empty() {
        alternatives.push(format!(
            "items.type IN ({})",
            vec!["?"; extra.len()].join(", ")
        ));
        values.extend(extra.into_iter().map(Value::String));
    }
    clauses.push(format!("({})", alternatives.join(" OR ")));
    Ok(())
}

pub(crate) fn narrow_by_tags(
    tags: &[String],
    clauses: &mut Vec<String>,
    values: &mut Vec<Value>,
) -> Result<()> {
    for tag in marfa_rules::search::filter_tags(tags.iter().map(String::as_str))
        .map_err(marfa_rules::RuleError::from)?
    {
        clauses.push(
            "EXISTS (SELECT 1 FROM tags WHERE tags.item_id = items.id AND tags.tag = ?)".into(),
        );
        values.push(Value::String(tag));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ItemState, SortDirection, SortField, Tier};
    use crate::store::testing::*;
    use marfa_rules::catalog::Indexing;

    fn seeded() -> Connection {
        let conn = conn();
        store::replace_types(
            &conn,
            &[
                wire_type("core.note", None, Some("title")),
                wire_type("core.file", None, Some("title")),
                wire_type("acme.memo", Some("core.note"), None),
            ],
        )
        .unwrap();
        for (id, type_, state, when, tags) in [
            (
                "a",
                "core.note",
                "active",
                "2026-01-01T00:00:00.000Z",
                vec!["x", "y"],
            ),
            (
                "b",
                "core.note.todo",
                "archived",
                "2026-01-02T00:00:00.000Z",
                vec!["x"],
            ),
            (
                "c",
                "acme.memo",
                "active",
                "2026-01-03T00:00:00.000Z",
                vec![],
            ),
            (
                "d",
                "core.file",
                "active",
                "2026-01-04T00:00:00.000Z",
                vec!["y"],
            ),
            (
                "e",
                "core.note",
                "trashed",
                "2026-01-05T00:00:00.000Z",
                vec!["x", "y"],
            ),
        ] {
            let item = wire_item(id, type_, state, when, json!({ "title": id }));
            let tags: Vec<String> = tags.into_iter().map(str::to_string).collect();
            store::upsert_item(&conn, &item, Some(&tags), &Indexing::default()).unwrap();
        }
        let mut feed = wire_item(
            "f",
            "core.note",
            "active",
            "2026-01-06T00:00:00.000Z",
            json!({}),
        );
        feed.tier = Some("feed".into());
        store::upsert_item(&conn, &feed, None, &Indexing::default()).unwrap();
        conn
    }

    fn ids(conn: &Connection, filters: ListFilters, sort: Sort) -> Vec<String> {
        let catalog = crate::catalog::load(conn).unwrap();
        list(conn, &catalog, &filters, Some(sort))
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect()
    }

    #[test]
    fn timestamp_bounds_normalize_before_comparing() {
        let conn = seeded();
        let item = wire_item(
            "half",
            "core.note",
            "active",
            "2026-01-01T00:00:00.500Z",
            json!({}),
        );
        store::upsert_item(&conn, &item, None, &Indexing::default()).unwrap();
        let rows = ids(
            &conn,
            ListFilters {
                occurred_after: Some("2026-01-01T00:00:00Z".into()),
                occurred_before: Some("2026-01-01T00:00:01Z".into()),
                ..Default::default()
            },
            Sort::default(),
        );
        assert_eq!(rows, ["half"]);
    }

    #[test]
    fn a_type_selects_its_subtree_by_name_and_by_declared_parent() {
        let conn = seeded();
        let filters = ListFilters {
            types: Some(vec!["core.note".into()]),
            ..Default::default()
        };
        assert_eq!(ids(&conn, filters, Sort::default()), vec!["f", "c", "a"]);
        let filters = ListFilters {
            types: Some(vec!["core.note.*".into()]),
            all_states: true,
            ..Default::default()
        };
        assert_eq!(
            ids(&conn, filters, Sort::default()),
            vec!["f", "e", "c", "b", "a"]
        );
        let filters = ListFilters {
            types: Some(vec!["core.fil.*".into()]),
            ..Default::default()
        };
        assert!(ids(&conn, filters, Sort::default()).is_empty());
        assert_eq!(ids(&conn, ListFilters::default(), Sort::default()).len(), 4);
    }

    #[test]
    fn a_hidden_row_is_listed_only_where_its_exact_hidden_type_is_named() {
        let conn = seeded();
        store::replace_types(
            &conn,
            &[
                wire_type("core.note", None, Some("title")),
                wire_type("core.file", None, Some("title")),
                wire_type("acme.memo", Some("core.note"), None),
                wire_type("app.acme.setting", None, Some("title")),
                wire_type("app.other.setting", Some("core.note"), Some("title")),
            ],
        )
        .unwrap();
        for (id, type_, state) in [
            ("s", "app.acme.setting", "active"),
            ("o", "app.other.setting", "active"),
            ("t", "app.acme.setting", "trashed"),
        ] {
            let item = wire_item(id, type_, state, "2026-01-07T00:00:00.000Z", json!({}));
            store::upsert_item(&conn, &item, None, &Indexing::default()).unwrap();
        }
        let named = |types: &[&str]| ListFilters {
            types: Some(types.iter().map(|entry| entry.to_string()).collect()),
            ..Default::default()
        };
        assert_eq!(
            ids(&conn, named(&["app.acme.setting"]), Sort::default()),
            vec!["s"],
            "the witness: an exact hidden name lists its row"
        );
        assert_eq!(
            ids(&conn, ListFilters::default(), Sort::default()),
            vec!["f", "d", "c", "a"]
        );
        assert_eq!(
            ids(
                &conn,
                named(&["core.note", "app.acme.setting"]),
                Sort::default()
            ),
            vec!["s", "f", "c", "a"],
            "a visible type opened its hidden subtype, or one hidden name another"
        );
        for wildcard in ["app.*", "app.acme.*"] {
            assert!(
                ids(&conn, named(&[wildcard]), Sort::default()).is_empty(),
                "{wildcard} opened a hidden type"
            );
        }
        let binned = |types: Option<Vec<String>>| ListFilters {
            types,
            states: Some(vec![ItemState::Trashed]),
            ..Default::default()
        };
        assert_eq!(
            ids(&conn, binned(None), Sort::default()),
            vec!["t", "e"],
            "the bin left out a hidden item"
        );
        let repeated = ListFilters {
            states: Some(vec![ItemState::Trashed, ItemState::Trashed]),
            ..Default::default()
        };
        assert_eq!(
            ids(&conn, repeated, Sort::default()),
            vec!["t", "e"],
            "a repeated bin state left out a hidden item"
        );
        assert_eq!(
            ids(&conn, binned(Some(vec!["app.*".into()])), Sort::default()),
            vec!["t"]
        );
        let both = ListFilters {
            states: Some(vec![ItemState::Trashed, ItemState::Active]),
            ..Default::default()
        };
        assert!(!ids(&conn, both, Sort::default()).contains(&"t".to_string()));
    }

    #[test]
    fn a_concrete_type_the_catalog_does_not_hold_is_refused_and_a_wildcard_is_not() {
        let conn = seeded();
        let catalog = crate::catalog::load(&conn).unwrap();
        let named = |name: &str| ListFilters {
            types: Some(vec![name.into()]),
            ..Default::default()
        };
        // The witnesses: a held type answers, and a wildcard that names
        // nothing answers an empty page.
        assert!(list(&conn, &catalog, &named("core.note"), None).is_ok());
        assert!(
            list(&conn, &catalog, &named("core.taks.*"), None)
                .unwrap()
                .is_empty()
        );
        assert!(list(&conn, &catalog, &named("core.taks"), None).is_err());
        assert_eq!(
            list(&conn, &catalog, &named("core.taks"), None).unwrap_err(),
            crate::error::CoreError::UnknownType {
                server: None,
                message: "Unknown type: core.taks".into()
            }
        );
        assert!(matches!(
            list(&conn, &catalog, &named("core.Taks"), None).unwrap_err(),
            crate::error::CoreError::Validation { .. }
        ));
    }

    #[test]
    fn an_empty_type_is_refused_as_the_server_refuses_it() {
        let conn = seeded();
        let catalog = crate::catalog::load(&conn).unwrap();
        let filters = ListFilters {
            types: Some(vec![String::new()]),
            ..Default::default()
        };
        let refused = list(&conn, &catalog, &filters, None).unwrap_err();
        assert!(matches!(
            refused,
            crate::error::CoreError::Validation { ref code, .. } if code == "validation_error"
        ));
    }

    #[test]
    fn state_defaults_to_the_active_state() {
        let conn = seeded();
        assert_eq!(
            ids(&conn, ListFilters::default(), Sort::default()),
            vec!["f", "d", "c", "a"]
        );
        let named = ListFilters {
            states: Some(vec![ItemState::Archived]),
            ..Default::default()
        };
        assert_eq!(ids(&conn, named, Sort::default()), vec!["b"]);
        let named = ListFilters {
            states: Some(vec![ItemState::Trashed]),
            ..Default::default()
        };
        assert_eq!(ids(&conn, named, Sort::default()), vec!["e"]);
        let everything = ListFilters {
            all_states: true,
            ..Default::default()
        };
        assert_eq!(ids(&conn, everything, Sort::default()).len(), 6);
    }

    #[test]
    fn a_type_list_answers_what_any_entry_selects() {
        let conn = seeded();
        let both = ListFilters {
            types: Some(vec!["acme.memo".into(), "core.file".into()]),
            ..Default::default()
        };
        assert_eq!(ids(&conn, both, Sort::default()), vec!["d", "c"]);
    }

    #[test]
    fn the_global_wildcard_is_refused_alone_or_in_a_list() {
        let conn = seeded();
        let catalog = crate::catalog::load(&conn).unwrap();
        for types in [vec!["*"], vec!["core.file", "*"], vec![" * ", "acme.memo"]] {
            let filters = ListFilters {
                types: Some(types.iter().map(|entry| entry.to_string()).collect()),
                ..Default::default()
            };
            assert!(
                matches!(
                    list(&conn, &catalog, &filters, None),
                    Err(CoreError::Validation { ref code, .. }) if code == "validation_error"
                ),
                "{types:?}"
            );
        }
    }

    #[test]
    fn a_type_list_drops_blank_entries_and_repeats_before_it_is_counted() {
        let conn = seeded();
        let catalog = crate::catalog::load(&conn).unwrap();
        let named = |types: Vec<&str>| ListFilters {
            types: Some(types.into_iter().map(String::from).collect()),
            ..Default::default()
        };
        assert_eq!(
            ids(&conn, named(vec!["core.file", ""]), Sort::default()),
            vec!["d"]
        );
        assert_eq!(
            ids(&conn, named(vec!["core.file"; 11]), Sort::default()),
            vec!["d"]
        );
        // The witness: eleven different entries are refused, so the repeats
        // above were counted once.
        let eleven: Vec<String> = (0..11).map(|i| format!("acme{i}.*")).collect();
        let refused = ListFilters {
            types: Some(eleven),
            ..Default::default()
        };
        assert!(matches!(
            list(&conn, &catalog, &refused, None),
            Err(CoreError::Validation { ref code, .. }) if code == "validation_error"
        ));
        assert!(list(&conn, &catalog, &named(vec!["", " "]), None).is_err());
    }

    #[test]
    fn a_state_list_answers_rows_in_any_state_it_names() {
        let conn = seeded();
        let filed_and_binned = ListFilters {
            states: Some(vec![ItemState::Trashed, ItemState::Archived]),
            ..Default::default()
        };
        assert_eq!(
            ids(&conn, filed_and_binned, Sort::default()),
            vec!["e", "b"]
        );
    }

    #[test]
    fn a_list_naming_nothing_or_too_much_is_refused() {
        let conn = seeded();
        let catalog = crate::catalog::load(&conn).unwrap();
        let eleven: Vec<String> = (0..11).map(|i| format!("acme{i}.*")).collect();
        let ten = ListFilters {
            types: Some(eleven[..10].to_vec()),
            ..Default::default()
        };
        assert!(list(&conn, &catalog, &ten, None).unwrap().is_empty());
        for refused in [
            ListFilters {
                types: Some(vec![]),
                ..Default::default()
            },
            ListFilters {
                states: Some(vec![]),
                ..Default::default()
            },
            ListFilters {
                types: Some(eleven),
                ..Default::default()
            },
            ListFilters {
                states: Some(vec![ItemState::Active]),
                all_states: true,
                ..Default::default()
            },
        ] {
            assert!(
                matches!(
                    list(&conn, &catalog, &refused, None),
                    Err(crate::error::CoreError::Validation { ref code, .. }) if code == "validation_error"
                ),
                "{refused:?} was answered"
            );
        }
        let unknown = ListFilters {
            types: Some(vec!["core.note".into(), "core.nosuch".into()]),
            ..Default::default()
        };
        assert!(matches!(
            list(&conn, &catalog, &unknown, None),
            Err(crate::error::CoreError::UnknownType { .. })
        ));
    }

    #[test]
    fn tags_tier_and_time_bounds_narrow_together() {
        let conn = seeded();
        let filters = ListFilters {
            tags: vec!["x".into(), "y".into()],
            ..Default::default()
        };
        assert_eq!(ids(&conn, filters, Sort::default()), vec!["a"]);
        let filters = ListFilters {
            tier: Some(Tier::Feed),
            ..Default::default()
        };
        assert_eq!(ids(&conn, filters, Sort::default()), vec!["f"]);
        let filters = ListFilters {
            occurred_after: Some("2026-01-02T00:00:00Z".into()),
            occurred_before: Some("2026-01-04T00:00:00Z".into()),
            ..Default::default()
        };
        assert_eq!(ids(&conn, filters, Sort::default()), vec!["c"]);
    }

    #[test]
    fn sort_limit_and_offset() {
        let conn = seeded();
        let ascending = Sort {
            field: SortField::OccurredAt,
            direction: SortDirection::Ascending,
        };
        let filters = ListFilters {
            limit: Some(2),
            offset: Some(1),
            ..Default::default()
        };
        assert_eq!(ids(&conn, filters, ascending.clone()), vec!["c", "d"]);
        let filters = ListFilters {
            offset: Some(3),
            ..Default::default()
        };
        assert_eq!(ids(&conn, filters, ascending), vec!["f"]);
    }

    fn listed(conn: &Connection, filters: ListFilters, sort: Option<Sort>) -> Result<Vec<String>> {
        let catalog = crate::catalog::load(conn).unwrap();
        Ok(list(conn, &catalog, &filters, sort)?
            .into_iter()
            .map(|item| item.id)
            .collect())
    }

    #[test]
    fn a_property_sorts_in_the_order_the_server_gives_it() {
        let corpus: serde_json::Value =
            serde_json::from_str(include_str!("../../marfa-rules/src/filter/parity.json")).unwrap();
        let conn = corpus_copy(&corpus, &corpus["ordered"]["items"]);
        for case in corpus["ordered"]["sorts"].as_array().unwrap() {
            let name = case["by"].as_str().unwrap();
            for (direction, ids) in [
                (SortDirection::Ascending, &case["ascending"]),
                (SortDirection::Descending, &case["descending"]),
            ] {
                let sort = Sort {
                    field: SortField::Property(name.into()),
                    direction,
                };
                assert_eq!(
                    json!(listed(&conn, ListFilters::default(), Some(sort)).unwrap()),
                    *ids,
                    "{name} {direction:?}"
                );
            }
        }
    }

    #[test]
    fn a_source_selects_only_the_items_stamped_with_it() {
        let conn = seeded();
        let mut other = wire_item(
            "g",
            "core.note",
            "active",
            "2026-01-07T00:00:00.000Z",
            json!({}),
        );
        other.source = "notes".into();
        store::upsert_item(&conn, &other, None, &Indexing::default()).unwrap();
        let only = |source: &str| {
            let filters = ListFilters {
                source: Some(source.into()),
                ..Default::default()
            };
            listed(&conn, filters, None).unwrap()
        };
        assert_eq!(only("notes"), ["g"]);
        assert_eq!(only("test"), ["f", "d", "c", "a"]);
    }

    #[test]
    fn updated_after_keeps_its_bound_and_updated_before_leaves_its_own_out() {
        let conn = seeded();
        let range = |after: Option<&str>, before: Option<&str>| {
            let filters = ListFilters {
                all_states: true,
                updated_after: after.map(Into::into),
                updated_before: before.map(Into::into),
                ..Default::default()
            };
            listed(&conn, filters, None).unwrap()
        };
        assert_eq!(range(Some("2026-01-04T00:00:00Z"), None), ["d", "e", "f"]);
        assert_eq!(range(None, Some("2026-01-03T00:00:00Z")), ["b", "a"]);
        assert_eq!(
            range(Some("2026-01-02T00:00:00Z"), Some("2026-01-04T00:00:00Z")),
            ["b", "c"]
        );
    }

    #[test]
    fn updated_after_refuses_another_order_but_takes_its_own() {
        let conn = seeded();
        let filters = || ListFilters {
            updated_after: Some("2026-01-01T00:00:00Z".into()),
            ..Default::default()
        };
        let refused = listed(&conn, filters(), Some(Sort::default())).unwrap_err();
        assert!(matches!(
            refused,
            CoreError::Validation { ref code, .. } if code == "validation_error"
        ));
        let own = Sort {
            field: SortField::UpdatedAt,
            direction: SortDirection::Ascending,
        };
        assert_eq!(
            listed(&conn, filters(), Some(own)).unwrap(),
            ["a", "c", "d", "f"]
        );
        for (field, direction, taken) in [
            (Some(SortField::UpdatedAt), None, true),
            (None, Some(SortDirection::Ascending), true),
            (Some(SortField::CreatedAt), None, false),
            (None, Some(SortDirection::Descending), false),
        ] {
            let sort = Sort::named(field.clone(), direction, &filters());
            assert_eq!(
                listed(&conn, filters(), sort).is_ok(),
                taken,
                "{field:?} {direction:?}"
            );
        }
        assert_eq!(Sort::named(None, None, &filters()), None);
        assert_eq!(
            Sort::named(Some(SortField::UpdatedAt), None, &ListFilters::default()),
            Some(Sort {
                field: SortField::UpdatedAt,
                direction: SortDirection::Descending,
            })
        );
    }

    #[test]
    fn a_range_of_own_time_works_from_one_end_and_leaves_both_bounds_out() {
        let conn = seeded();
        let range = |after: Option<&str>, before: Option<&str>| {
            let filters = ListFilters {
                occurred_after: after.map(Into::into),
                occurred_before: before.map(Into::into),
                ..Default::default()
            };
            listed(&conn, filters, None).unwrap()
        };
        assert_eq!(range(Some("2026-01-03T00:00:00Z"), None), ["f", "d"]);
        assert_eq!(range(None, Some("2026-01-03T00:00:00Z")), ["a"]);
    }

    fn with_property(conn: &Connection, id: &str, properties: serde_json::Value) {
        let item = wire_item(
            id,
            "core.note",
            "active",
            "2026-02-01T00:00:00.000Z",
            properties,
        );
        store::upsert_item(conn, &item, None, &Indexing::default()).unwrap();
    }

    fn by_property(conn: &Connection, direction: SortDirection) -> Vec<String> {
        let filters = ListFilters {
            tier: Some(Tier::Library),
            occurred_after: Some("2026-01-31T00:00:00Z".into()),
            ..Default::default()
        };
        let sort = Sort {
            field: SortField::property("n").unwrap(),
            direction,
        };
        listed(conn, filters, Some(sort)).unwrap()
    }

    #[test]
    fn a_property_sort_puts_numbers_then_text_then_the_rest_with_ties_by_id() {
        let conn = seeded();
        for (id, properties) in [
            ("n10", json!({ "n": 10 })),
            ("n2b", json!({ "n": 2 })),
            ("n2a", json!({ "n": 2.0 })),
            ("yes", json!({ "n": true })),
            ("no", json!({ "n": false })),
            ("tb", json!({ "n": "b" })),
            ("ta", json!({ "n": "a" })),
            ("none", json!({})),
            ("null", json!({ "n": null })),
            ("list", json!({ "n": [1] })),
        ] {
            with_property(&conn, id, properties);
        }
        assert_eq!(
            by_property(&conn, SortDirection::Ascending),
            [
                "no", "yes", "n2a", "n2b", "n10", "ta", "tb", "list", "none", "null"
            ]
        );
        assert_eq!(
            by_property(&conn, SortDirection::Descending),
            [
                "tb", "ta", "n10", "n2a", "n2b", "yes", "no", "list", "none", "null"
            ]
        );
    }

    #[test]
    fn a_property_name_outside_the_servers_grammar_is_refused_before_it_reaches_the_sql() {
        let conn = seeded();
        assert!(SortField::property("a-b").is_err());
        let sort = Sort {
            field: SortField::Property("n') OR 1=1 --".into()),
            direction: SortDirection::Ascending,
        };
        assert!(matches!(
            listed(&conn, ListFilters::default(), Some(sort)).unwrap_err(),
            CoreError::Validation { .. }
        ));
    }

    #[test]
    fn a_list_leaves_out_an_item_the_server_did_not_list_and_a_get_still_reads_it() {
        let conn = seeded();
        let all = ListFilters {
            all_states: true,
            ..Default::default()
        };
        let before = ids(&conn, all.clone(), Sort::default());
        assert!(before.contains(&"a".to_string()));
        crate::reach::set_listed(&conn, "a", true).unwrap();
        assert_eq!(ids(&conn, all.clone(), Sort::default()), before);
        crate::reach::set_listed(&conn, "a", false).unwrap();
        let after = ids(&conn, all, Sort::default());
        assert!(!after.contains(&"a".to_string()));
        assert_eq!(after.len(), before.len() - 1);
        assert!(store::item_by_id(&conn, "a").unwrap().is_some());
    }

    #[test]
    fn a_refill_keeps_an_items_last_unlisted_answer_until_the_server_answers_again() {
        let conn = seeded();
        let all = ListFilters {
            all_states: true,
            ..Default::default()
        };
        let listed = |conn: &Connection| ids(conn, all.clone(), Sort::default());
        let before = listed(&conn);
        crate::reach::set_listed(&conn, "a", false).unwrap();
        crate::reach::set_listed(&conn, "b", true).unwrap();
        store::start_refill(&conn).unwrap();
        let during = listed(&conn);
        assert!(!during.contains(&"a".to_string()));
        assert!(during.contains(&"b".to_string()));
        assert_eq!(during.len(), before.len() - 1);
        crate::reach::set_listed(&conn, "a", true).unwrap();
        assert_eq!(listed(&conn), before);
    }

    fn plan(
        conn: &Connection,
        filters: &ListFilters,
        field: SortField,
        direction: SortDirection,
    ) -> String {
        let catalog = crate::catalog::load(conn).unwrap();
        let chosen = selection(conn, &catalog, filters, Some(Sort { field, direction })).unwrap();
        let sql = format!(
            "EXPLAIN QUERY PLAN SELECT id FROM items WHERE {} {} {}",
            chosen.where_sql, chosen.order_sql, chosen.limit_sql
        );
        let values: Vec<_> = chosen.values.iter().map(store::sql_value).collect();
        let mut statement = conn.prepare(&sql).unwrap();
        statement
            .query_map(rusqlite::params_from_iter(values), |row| {
                row.get::<_, String>(3)
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
            .join("; ")
    }

    #[test]
    fn a_list_by_a_time_is_read_in_index_order() {
        let conn = seeded();
        let typed = ListFilters {
            types: Some(vec!["core.note".into()]),
            ..Default::default()
        };
        let mut planned = Vec::new();
        for direction in [SortDirection::Ascending, SortDirection::Descending] {
            for field in [
                SortField::UpdatedAt,
                SortField::OccurredAt,
                SortField::LastActivityAt,
            ] {
                planned.push(plan(&conn, &ListFilters::default(), field, direction));
            }
            planned.push(plan(&conn, &typed, SortField::LastActivityAt, direction));
        }
        for steps in &planned {
            assert!(steps.contains("USING INDEX items_state_"), "{steps}");
            assert!(!steps.contains("TEMP B-TREE"), "{steps}");
        }
        // The witness: without its index the same list is sorted apart.
        conn.execute_batch("DROP INDEX items_state_last_activity")
            .unwrap();
        let unindexed = plan(
            &conn,
            &ListFilters::default(),
            SortField::LastActivityAt,
            SortDirection::Descending,
        );
        assert!(
            unindexed.contains("USE TEMP B-TREE FOR ORDER BY"),
            "{unindexed}"
        );
    }
}
