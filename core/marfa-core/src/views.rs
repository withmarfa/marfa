use std::collections::HashMap;

use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Map, Value};

use crate::catalog::CatalogExt;
use crate::folder::Settings;
use crate::model::{Completeness, Item, ItemState, Rows, SearchHit, Shown, SliceTier, Sort};
use crate::store::Unreadable;
use crate::zone::device_zone;
use crate::{Core, CoreError, Result, search, store};
use marfa_rules::catalog::{Catalog, STATUS_GROUPS};
use marfa_rules::filter::parse_fixed;
use marfa_rules::group::{self, Bucket, EdgeField, Grouping, Tally};
use marfa_rules::recurrence::Zone;
use marfa_rules::whole_day;

pub const VIEW_TYPE: &str = "system.view";

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ViewRow {
    pub id: String,
    pub version: i64,
    pub state: ItemState,
    pub settings: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ViewGroup {
    pub key: Value,
    pub count: u64,
}

impl ViewRow {
    fn of(item: Item) -> Result<Self> {
        if item.r#type != VIEW_TYPE {
            return Err(CoreError::Invalid(format!(
                "{} is a {}, not a {VIEW_TYPE}",
                item.id, item.r#type
            )));
        }
        Ok(Self {
            id: item.id,
            version: item.version,
            state: item.state,
            settings: item.properties,
        })
    }
}

impl Core {
    pub fn view(&self, id: &str) -> Result<Option<ViewRow>> {
        self.get(id)?.map(ViewRow::of).transpose()
    }

    pub fn list_views(&self) -> Result<Rows<ViewRow>> {
        store::read_marked(&mut *self.conn()?, |conn, completeness| {
            let rows = crate::query::list_where(
                conn,
                &[
                    "items.type = 'system.view'".into(),
                    crate::query::LISTED.into(),
                ],
                &[],
                Sort::default(),
                None,
                None,
            )?
            .into_iter()
            .map(ViewRow::of)
            .collect::<Result<_>>()?;
            Ok(Rows { rows, completeness })
        })
    }

    pub fn list_in_view(
        &self,
        id: &str,
        limit: Option<u32>,
        offset: Option<u32>,
        time_zone: Option<&str>,
    ) -> Result<Rows<(Item, Shown)>> {
        self.list_in_view_with(id, limit, offset, time_zone, &mut Unreadable::Refuse)
    }

    pub fn list_in_view_kept(
        &self,
        id: &str,
        limit: Option<u32>,
        offset: Option<u32>,
        time_zone: Option<&str>,
    ) -> Result<Rows<(Item, Shown)>> {
        self.list_in_view_with(
            id,
            limit,
            offset,
            time_zone,
            &mut Unreadable::Keep(HashMap::new()),
        )
    }

    fn list_in_view_with(
        &self,
        id: &str,
        limit: Option<u32>,
        offset: Option<u32>,
        time_zone: Option<&str>,
        unreadable: &mut Unreadable,
    ) -> Result<Rows<(Item, Shown)>> {
        let zone = crate::zone::named(time_zone)?.unwrap_or_else(device_zone);
        store::read_marked(&mut *self.conn()?, |conn, completeness| {
            let scope = scope(conn, id, completeness, &zone)?;
            let order = sort_sql(&scope.view.settings, &scope.catalog)?;
            let limit = match (limit, offset) {
                (None, None) => String::new(),
                (limit, offset) => format!(
                    "LIMIT {} OFFSET {}",
                    limit.map(i64::from).unwrap_or(-1),
                    offset.unwrap_or(0)
                ),
            };
            let mut rows = store::items_where(
                conn,
                &scope.clauses.join(" AND "),
                &order,
                &limit,
                &scope.values,
                unreadable,
            )?;
            store::restored::at_version_shown(conn, &mut rows)?;
            Ok(Rows { rows, completeness }.map(|item| {
                let shown = scope.catalog.shown_unreadable(&item, unreadable);
                (item, shown)
            }))
        })
    }

    pub fn search_in_view(
        &self,
        text: &str,
        id: &str,
        limit: usize,
        time_zone: Option<&str>,
    ) -> Result<Rows<(SearchHit, Shown)>> {
        self.search_in_view_with(text, id, limit, time_zone, &mut Unreadable::Refuse)
    }

    pub fn search_in_view_kept(
        &self,
        text: &str,
        id: &str,
        limit: usize,
        time_zone: Option<&str>,
    ) -> Result<Rows<(SearchHit, Shown)>> {
        self.search_in_view_with(
            text,
            id,
            limit,
            time_zone,
            &mut Unreadable::Keep(HashMap::new()),
        )
    }

    fn search_in_view_with(
        &self,
        text: &str,
        id: &str,
        limit: usize,
        time_zone: Option<&str>,
        unreadable: &mut Unreadable,
    ) -> Result<Rows<(SearchHit, Shown)>> {
        let zone = crate::zone::named(time_zone)?.unwrap_or_else(device_zone);
        store::read_marked(&mut *self.conn()?, |conn, completeness| {
            let scope = scope(conn, id, completeness, &zone)?;
            let rows =
                search::search_where(conn, text, &scope.clauses, scope.values, limit, unreadable)?;
            Ok(Rows { rows, completeness }.map(|hit| {
                let shown = scope.catalog.shown_unreadable(&hit.item, unreadable);
                (hit, shown)
            }))
        })
    }

    /// A missing zone uses the device's current local zone. An explicit IANA
    /// name lets an app keep the same buckets while presenting another zone.
    pub fn view_groups(&self, id: &str, time_zone: Option<&str>) -> Result<Rows<ViewGroup>> {
        let zone = crate::zone::named(time_zone)?.unwrap_or_else(device_zone);
        store::read_marked(&mut *self.conn()?, |conn, completeness| {
            let scope = scope(conn, id, completeness, &zone)?;
            let group = scope.view.settings.get("group");
            let grouping = Grouping::read(group).map_err(|message| invalid(&message))?;
            let by = grouping.by;
            let mut key_values = Vec::new();
            let (key_sql, join) = match by {
                None => ("'null'".into(), String::new()),
                Some(field) if grouping.bucket == Some(Bucket::Presence) => (
                    presence_sql(conn, field, &scope.catalog, &mut key_values)?,
                    String::new(),
                ),
                Some("status_group") => (
                    status_group_sql(&scope.catalog, &mut key_values)?,
                    String::new(),
                ),
                Some("tags") => (
                    "json_quote(view_tags.tag)".into(),
                    "LEFT JOIN tags view_tags ON view_tags.item_id = items.id".into(),
                ),
                Some(field) if let Some(edge) = grouping.edge() => {
                    require_whole(conn, field, edge.edge_type)?;
                    let (own, other) = if edge.backref {
                        ("to_id", "from_id")
                    } else {
                        ("from_id", "to_id")
                    };
                    (
                        format!("json_quote(view_edges.{other})"),
                        format!(
                            "LEFT JOIN (SELECT DISTINCT from_id,to_id FROM edges WHERE edge_type = {}) view_edges ON view_edges.{own} = items.id",
                            quoted(edge.edge_type)
                        ),
                    )
                }
                Some(field) => (field_sql(field, &scope.catalog, true)?, String::new()),
            };
            let date_bucket = grouping.date_bucket();
            let own_zone = date_bucket
                .and_then(|_| group::property_name(by?).ok())
                .and_then(|name| whole_day::zone_sql("items.properties", name));
            // 0 where the properties do not read, else the zone of a whole day or 1.
            let read = if grouping.reads_properties() {
                format!(
                    "CASE WHEN json_valid(items.properties) THEN CASE json_type(items.properties) WHEN 'object' THEN IFNULL({}, 1) ELSE 0 END ELSE 0 END",
                    own_zone.as_deref().unwrap_or("NULL")
                )
            } else {
                "1".into()
            };
            let sql = format!(
                "SELECT {key_sql}, {read}, items.id FROM items {join} WHERE {}",
                scope.clauses.join(" AND ")
            );
            let mut statement = conn.prepare(&sql)?;
            let params = key_values
                .iter()
                .chain(&scope.values)
                .map(store::sql_value)
                .collect::<Vec<_>>();
            let mut rows = statement.query(rusqlite::params_from_iter(params.iter()))?;
            let mut tally = Tally::new(group);
            while let Some(row) = rows.next()? {
                let read = row.get_ref(1)?;
                if read == ValueRef::Integer(0) {
                    let item_id: String = row.get(2)?;
                    return Err(invalid(&format!(
                        "this copy cannot group the view: item {item_id} has unreadable properties"
                    )));
                }
                let raw: String = row.get(0)?;
                let mut key: Value = serde_json::from_str(&raw).map_err(|error| {
                    CoreError::Store(format!("cannot read view group: {error}"))
                })?;
                if let Some(bucket) = date_bucket {
                    key = group::date_key(&key, bucket, read.as_str().ok(), &zone);
                }
                tally
                    .add(key, 1)
                    .ok_or_else(|| invalid("view group count exceeds its range"))?;
            }
            let rows = tally
                .arranged(group, by)
                .into_iter()
                .map(|(key, count)| ViewGroup { key, count })
                .collect();
            Ok(Rows { rows, completeness })
        })
    }
}

struct Scope {
    view: ViewRow,
    catalog: Catalog,
    clauses: Vec<String>,
    values: Vec<Value>,
}

pub(crate) fn not_held(id: &str) -> CoreError {
    CoreError::not_held(format!(
        "view {id} is not held in this working copy: pin it or hydrate with {VIEW_TYPE}"
    ))
}

fn scope(conn: &Connection, id: &str, completeness: Completeness, zone: &Zone) -> Result<Scope> {
    if completeness != Completeness::Complete {
        return Err(CoreError::HydrationIncomplete);
    }
    let item = store::item_by_id(conn, id)?.ok_or_else(|| not_held(id))?;
    let view = ViewRow::of(item)?;
    if view.state != ItemState::Active {
        return Err(invalid("a revoked view cannot be evaluated"));
    }
    let mut settings = Settings::default();
    if let Some(query) = view.settings.get("query") {
        settings.query = serde_json::from_value(query.clone())
            .map_err(|error| invalid(&format!("the view's query is not supported: {error}")))?;
    }
    settings.query.tier.get_or_insert(SliceTier::All);
    if let Some(states) = &settings.query.state
        && (states.is_empty()
            || states
                .iter()
                .any(|s| !matches!(s.as_str(), "active" | "archived")))
    {
        return Err(invalid("a view query names active or archived states"));
    }
    let catalog = crate::catalog::load(conn)?;
    settings
        .refuse_unless_answerable(conn, &catalog)
        .map_err(view_error)?;
    let (mut clauses, mut values) = (vec![crate::query::LISTED.to_string()], Vec::new());
    settings
        .narrow(
            Some(zone),
            &catalog,
            &store::whole_edge_types(conn)?,
            &mut clauses,
            &mut values,
        )
        .map_err(view_error)?;
    Ok(Scope {
        view,
        catalog,
        clauses,
        values,
    })
}

fn require_whole(conn: &Connection, field: &str, edge_type: &str) -> Result<()> {
    if store::whole_edge_types(conn)?
        .iter()
        .any(|held| held == edge_type)
    {
        return Ok(());
    }
    Err(not_held_whole(field, edge_type))
}

fn not_held_whole(field: &str, edge_type: &str) -> CoreError {
    invalid(&format!(
        "this copy cannot group by {field}: edge type {edge_type:?} is not held whole"
    ))
}

fn presence_sql(
    conn: &Connection,
    field: &str,
    catalog: &Catalog,
    values: &mut Vec<Value>,
) -> Result<String> {
    let held = store::whole_edge_types(conn)?;
    if let Some(EdgeField { edge_type, .. }) = group::edge_field(field)
        && !held.iter().any(|whole| whole == edge_type)
    {
        return Err(not_held_whole(field, edge_type));
    }
    let expression = parse_fixed(&format!("{field} exists"))?;
    let predicate = crate::filter::expression_clause(&expression, values, &held, catalog)?;
    Ok(format!(
        "CASE WHEN {predicate} THEN 'true' ELSE 'false' END"
    ))
}

fn status_group_sql(catalog: &Catalog, values: &mut Vec<Value>) -> Result<String> {
    let mut cases = String::new();
    for group in STATUS_GROUPS {
        let expression = parse_fixed(&format!("status_group eq {}", Value::String(group.into())))?;
        let predicate = crate::filter::expression_clause(&expression, values, &[], catalog)?;
        cases.push_str(&format!(
            " WHEN {predicate} THEN {}",
            quoted(&Value::String(group.into()).to_string())
        ));
    }
    Ok(format!("CASE{cases} ELSE 'null' END"))
}

fn view_error(error: CoreError) -> CoreError {
    match error {
        CoreError::Invalid(message) => invalid(&message.replace("folder", "view")),
        other => other,
    }
}
fn invalid(message: &str) -> CoreError {
    CoreError::Invalid(message.into())
}
fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn property_sql(name: &str, json: bool) -> String {
    let path = quoted(&format!("$.{}", Value::String(name.into())));
    let extract = format!("json_extract(items.properties,{path})");
    let scalar = if json {
        format!(
            "CASE json_type(items.properties,{path}) WHEN 'true' THEN 'true' WHEN 'false' THEN 'false' ELSE json_quote({extract}) END"
        )
    } else {
        format!(
            "CASE json_type(items.properties,{path}) WHEN 'integer' THEN CAST({extract} AS REAL) WHEN 'real' THEN CAST({extract} AS REAL) WHEN 'text' THEN {} ELSE {extract} END",
            marfa_rules::schema::text_key_sql(&extract)
        )
    };
    format!(
        "CASE WHEN json_valid(items.properties) THEN CASE WHEN json_type(items.properties,{path}) IN ('integer','real','text','true','false') THEN {scalar} ELSE {} END ELSE {} END",
        if json { "'null'" } else { "NULL" },
        if json { "'null'" } else { "NULL" }
    )
}

fn field_sql(field: &str, catalog: &Catalog, json: bool) -> Result<String> {
    if field.starts_with("properties.") {
        return Ok(property_sql(
            group::property_name(field).map_err(|message| invalid(&message))?,
            json,
        ));
    }
    let column = match field {
        "created_at" | "updated_at" | "occurred_at" | "last_activity_at" | "type" | "state"
        | "tier" | "source" => format!("items.{field}"),
        "title" => {
            let mut cases = Vec::new();
            for (id, _) in catalog.declared() {
                let name = catalog.title_property(id);
                if name != "title" {
                    cases.push(format!(
                        "WHEN {} THEN {}",
                        quoted(id),
                        property_sql(name, json)
                    ));
                }
            }
            return Ok(if cases.is_empty() {
                property_sql("title", json)
            } else {
                format!(
                    "CASE items.type {} ELSE {} END",
                    cases.join(" "),
                    property_sql("title", json)
                )
            });
        }
        "tags" => "(SELECT min(tag) FROM tags WHERE tags.item_id = items.id)".into(),
        _ => return Err(invalid(&format!("unsupported view field {field:?}"))),
    };
    Ok(if json {
        format!("json_quote({column})")
    } else {
        column
    })
}

fn sort_sql(settings: &Map<String, Value>, catalog: &Catalog) -> Result<String> {
    let Some(keys) = settings.get("sort") else {
        return Ok("ORDER BY items.occurred_at DESC, items.id DESC".into());
    };
    let keys = keys
        .as_array()
        .ok_or_else(|| invalid("a view sort must be a list"))?;
    if keys.len() > 10 {
        return Err(invalid("a view accepts at most 10 sort keys"));
    }
    if keys.is_empty() {
        return Ok("ORDER BY items.occurred_at DESC, items.id DESC".into());
    }
    let mut order = Vec::new();
    let mut timestamp_tie = None;
    for key in keys {
        let by = key
            .get("by")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("a sort key requires by"))?;
        let direction = match key.get("direction").and_then(Value::as_str) {
            Some("asc") => "ASC",
            Some("desc") => "DESC",
            _ => return Err(invalid("a sort direction is asc or desc")),
        };
        let expression = field_sql(by, catalog, false)?;
        order.push(format!("{expression} {direction} NULLS LAST"));
        if keys.len() == 1
            && matches!(
                by,
                "occurred_at" | "created_at" | "updated_at" | "last_activity_at"
            )
        {
            timestamp_tie = Some(direction);
        }
    }
    order.push(format!("items.id {}", timestamp_tie.unwrap_or("ASC")));
    Ok(format!("ORDER BY {}", order.join(", ")))
}

#[cfg(test)]
mod tests {
    use crate::store::testing::{wire_item, wire_type};
    use crate::{Core, store};
    use serde_json::{Value, json};

    fn copy() -> Core {
        let core = Core::open_in_memory(None).unwrap();
        {
            let conn = core.conn().unwrap();
            store::replace_types(
                &conn,
                &[
                    wire_type("core.note", None, Some("title")),
                    wire_type("system.view", None, None),
                ],
            )
            .unwrap();
            store::meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
            store::meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
            store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
            store::meta_set(
                &conn,
                store::META_SLICE_TYPES,
                r#"["core.note","system.view"]"#,
            )
            .unwrap();
            store::meta_set(&conn, store::META_SLICE_TIER, "all").unwrap();
        }
        core
    }

    fn put(core: &Core, id: &str, properties: Value, tags: &[&str]) {
        let conn = core.conn().unwrap();
        let row = wire_item(
            id,
            "core.note",
            "active",
            "2026-01-01T00:00:00Z",
            properties,
        );
        store::put_server_item(
            &conn,
            &row,
            Some(&tags.iter().map(|s| s.to_string()).collect::<Vec<_>>()),
            &crate::catalog::load(&conn).unwrap(),
        )
        .unwrap();
    }

    fn view(core: &Core, settings: Value) {
        let conn = core.conn().unwrap();
        let row = wire_item(
            "view",
            "system.view",
            "active",
            "2026-01-01T00:00:00Z",
            json!({"title":"Notes","query":{"types":["core.note"]}})
                .as_object()
                .unwrap()
                .iter()
                .chain(settings.as_object().unwrap())
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<serde_json::Map<_, _>>()
                .into(),
        );
        store::put_server_item(
            &conn,
            &row,
            Some(&[]),
            &crate::catalog::load(&conn).unwrap(),
        )
        .unwrap();
    }

    fn ids(core: &Core) -> Vec<String> {
        core.list_in_view("view", None, None, None)
            .unwrap()
            .rows
            .into_iter()
            .map(|(item, _)| item.id)
            .collect()
    }

    #[test]
    fn property_sort_uses_server_scalar_order_and_keeps_nulls_last() {
        let core = copy();
        for (id, value) in [
            ("a", json!(false)),
            ("b", json!(0)),
            ("c", json!(2)),
            ("d", json!("2")),
            ("e", json!("")),
            ("f", json!(null)),
            ("g", json!([])),
            ("h", json!({})),
        ] {
            put(&core, id, json!({"rank":value}), &[]);
        }
        put(&core, "i", json!({}), &[]);
        view(
            &core,
            json!({"sort":[{"by":"properties.rank","direction":"asc"}]}),
        );
        assert_eq!(ids(&core), ["a", "b", "c", "e", "d", "f", "g", "h", "i"]);
        view(
            &core,
            json!({"sort":[{"by":"properties.rank","direction":"desc"}]}),
        );
        assert_eq!(ids(&core), ["d", "e", "c", "a", "b", "f", "g", "h", "i"]);
    }

    #[test]
    fn tag_groups_count_each_item_once() {
        let core = copy();
        put(&core, "a", json!({"amount":5}), &["x", "y"]);
        put(&core, "b", json!({"amount":"9"}), &["x"]);
        put(&core, "c", json!({}), &[]);
        view(&core, json!({"group":{"by":"tags","order":["y"]}}));
        let groups = core
            .view_groups("view", Some("Europe/London"))
            .unwrap()
            .rows;
        assert_eq!(
            groups.iter().map(|g| (&g.key, g.count)).collect::<Vec<_>>(),
            vec![(&json!("y"), 1), (&json!("x"), 2), (&Value::Null, 1)]
        );
    }

    #[test]
    fn several_sort_keys_unknown_fields_and_page_bounds_are_stable() {
        let core = copy();
        for (id, rank, title) in [("a", 1, "Z"), ("b", 1, "A"), ("c", 2, "B")] {
            put(&core, id, json!({"rank":rank,"title":title}), &[]);
        }
        view(
            &core,
            json!({"sort":[{"by":"properties.rank","direction":"asc"},{"by":"title","direction":"desc"}]}),
        );
        assert_eq!(ids(&core), ["a", "b", "c"]);
        assert_eq!(
            core.list_in_view("view", Some(1), Some(1), None)
                .unwrap()
                .rows[0]
                .0
                .id,
            "b"
        );
        assert!(
            core.list_in_view("view", Some(0), None, None)
                .unwrap()
                .rows
                .is_empty()
        );
        assert!(
            core.list_in_view("view", Some(u32::MAX), Some(u32::MAX), None)
                .unwrap()
                .rows
                .is_empty()
        );
        view(
            &core,
            json!({"sort":[{"by":"properties.unknown","direction":"desc"}],"group":{"by":"properties.unknown"}}),
        );
        assert_eq!(ids(&core), ["a", "b", "c"]);
        let groups = core.view_groups("view", None).unwrap().rows;
        assert_eq!((groups[0].key.clone(), groups[0].count), (Value::Null, 3));
    }

    #[test]
    fn a_view_sorts_by_the_last_activity_the_copy_holds() {
        let core = copy();
        put(&core, "a", json!({}), &[]);
        put(&core, "b", json!({}), &[]);
        let mut active = wire_item(
            "c",
            "core.note",
            "active",
            "2025-12-01T00:00:00Z",
            json!({}),
        );
        active.last_activity_at = "2026-02-01T00:00:00.000Z".into();
        {
            let conn = core.conn().unwrap();
            let catalog = crate::catalog::load(&conn).unwrap();
            store::put_server_item(&conn, &active, Some(&[]), &catalog).unwrap();
        }
        view(
            &core,
            json!({"sort":[{"by":"updated_at","direction":"asc"}]}),
        );
        assert_eq!(ids(&core), ["c", "a", "b"], "the witness: c changed first");
        view(
            &core,
            json!({"sort":[{"by":"last_activity_at","direction":"asc"}]}),
        );
        assert_eq!(ids(&core), ["a", "b", "c"]);
        view(
            &core,
            json!({"sort":[{"by":"last_activity_at","direction":"desc"}]}),
        );
        assert_eq!(ids(&core), ["c", "b", "a"]);
    }

    #[test]
    fn timestamp_ties_follow_the_server_direction() {
        let core = copy();
        put(&core, "a", json!({}), &[]);
        put(&core, "b", json!({}), &[]);
        for field in [
            "created_at",
            "updated_at",
            "occurred_at",
            "last_activity_at",
        ] {
            view(&core, json!({"sort":[{"by":field,"direction":"desc"}]}));
            assert_eq!(ids(&core), ["b", "a"]);
            view(&core, json!({"sort":[{"by":field,"direction":"asc"}]}));
            assert_eq!(ids(&core), ["a", "b"]);
        }
    }

    #[test]
    fn calendar_buckets_use_local_dates_across_both_dst_changes() {
        let core = copy();
        for (id, date) in [
            ("a", "2026-03-29T00:30:00Z"),
            ("b", "2026-03-29T23:30:00Z"),
            ("c", "2026-10-25T00:30:00Z"),
            ("d", "2026-10-25T01:30:00Z"),
        ] {
            put(&core, id, json!({"date":date}), &[]);
        }
        put(&core, "e", json!({"date":"not a date"}), &[]);
        for (bucket, expected) in [
            (
                "day",
                vec![
                    (json!("2026-03-29"), 1),
                    (json!("2026-03-30"), 1),
                    (json!("2026-10-25"), 2),
                    (Value::Null, 1),
                ],
            ),
            (
                "week",
                vec![
                    (json!("2026-03-23"), 1),
                    (json!("2026-03-30"), 1),
                    (json!("2026-10-19"), 2),
                    (Value::Null, 1),
                ],
            ),
            (
                "month",
                vec![
                    (json!("2026-03-01"), 2),
                    (json!("2026-10-01"), 2),
                    (Value::Null, 1),
                ],
            ),
            ("year", vec![(json!("2026-01-01"), 4), (Value::Null, 1)]),
        ] {
            view(
                &core,
                json!({"group":{"by":"properties.date","bucket":bucket}}),
            );
            assert_eq!(
                core.view_groups("view", Some("Europe/London"))
                    .unwrap()
                    .rows
                    .into_iter()
                    .map(|g| (g.key, g.count))
                    .collect::<Vec<_>>(),
                expected
            );
        }
        assert!(
            core.view_groups("view", Some("Unknown/Zone"))
                .unwrap_err()
                .to_string()
                .contains("time zone")
        );
    }

    fn groups(core: &Core, bucket: &str, zone: &str) -> Vec<(Value, u64)> {
        view(
            core,
            json!({"group":{"by":"properties.date","bucket":bucket}}),
        );
        core.view_groups("view", Some(zone))
            .unwrap()
            .rows
            .into_iter()
            .map(|g| (g.key, g.count))
            .collect()
    }

    #[test]
    fn a_bucket_key_past_9999_or_before_0000_keeps_its_sign_and_four_digits() {
        let core = copy();
        put(&core, "a", json!({"date":"9999-12-31T23:00:00Z"}), &[]);
        assert_eq!(
            groups(&core, "day", "Asia/Kolkata"),
            [(json!("+10000-01-01"), 1)]
        );
        assert_eq!(
            groups(&core, "year", "Asia/Kolkata"),
            [(json!("+10000-01-01"), 1)]
        );
        assert_eq!(groups(&core, "month", "UTC"), [(json!("9999-12-01"), 1)]);
        put(&core, "b", json!({"date":"0000-01-01T00:00:00Z"}), &[]);
        assert_eq!(
            groups(&core, "week", "America/New_York"),
            [(json!("-0001-12-27"), 1), (json!("9999-12-27"), 1)]
        );
        assert_eq!(
            groups(&core, "day", "America/New_York"),
            [(json!("-0001-12-31"), 1), (json!("9999-12-31"), 1)]
        );
    }

    #[test]
    fn a_view_without_a_zone_buckets_in_the_devices_zone() {
        let core = copy();
        put(&core, "a", json!({"date":"2026-07-01T20:00:00Z"}), &[]);
        view(
            &core,
            json!({"group":{"by":"properties.date","bucket":"day"}}),
        );
        // SAFETY: One process for each test, so nothing else reads the environment.
        unsafe { std::env::set_var("TZ", "Pacific/Auckland") };
        let rows = core.view_groups("view", None).unwrap().rows;
        assert_eq!(rows[0].key, json!("2026-07-02"));
        // SAFETY: One process for each test, so nothing else reads the environment.
        unsafe { std::env::set_var("TZ", "America/Los_Angeles") };
        let rows = core.view_groups("view", None).unwrap().rows;
        assert_eq!(rows[0].key, json!("2026-07-01"));
    }

    // Half an hour before midnight in London on the last day of 2026, when it is 2027 in Kathmandu.
    #[cfg(debug_assertions)]
    const NEW_YEARS_EVE: &str = "2026-12-31T23:30:00Z";

    #[cfg(debug_assertions)]
    fn at(time: &str) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let away = marfa_rules::time::epoch_ms(time).unwrap() - now.as_millis() as i64;
        // SAFETY: One process for each test, so nothing else reads the environment.
        unsafe { std::env::set_var("MARFA_TEST_FAULT", format!("clock-offset={away}")) };
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_relative_date_counts_from_today_in_the_named_zone_or_the_devices() {
        at(NEW_YEARS_EVE);
        let core = copy();
        for (id, date) in [
            ("eve", json!("2026-12-31")),
            ("new-year", json!("2027-01-01")),
            ("late", json!("2026-12-31T23:45:00Z")),
            ("early", json!("2026-12-31T10:00:00+05:45")),
            ("listed", json!(["2020-01-01", "2027-01-01"])),
            ("words", json!("soon")),
            ("none", json!(null)),
        ] {
            put(&core, id, json!({"date": date, "title": "note"}), &[]);
        }
        view(
            &core,
            json!({
                "query": {"types": ["core.note"], "filter": "properties.date eq today"},
                "sort": [{"by": "title", "direction": "asc"}],
            }),
        );
        let listed = |filter: &str, zone: Option<&str>| {
            let filters = crate::ListFilters {
                filter: Some(filter.into()),
                time_zone: zone.map(str::to_string),
                ..Default::default()
            };
            let mut ids = core.list_ids(&filters, None).unwrap().rows;
            ids.sort();
            ids
        };
        let london = Some("Europe/London");
        let kathmandu = Some("Asia/Kathmandu");
        for (zone, today) in [
            (london, vec!["early", "eve", "late"]),
            (kathmandu, vec!["late", "listed", "new-year"]),
        ] {
            assert_eq!(listed("properties.date eq today", zone), today);
            let mut viewed: Vec<String> = core
                .list_in_view("view", None, None, zone)
                .unwrap()
                .rows
                .into_iter()
                .map(|(item, _)| item.id)
                .collect();
            viewed.sort();
            assert_eq!(viewed, today);
            let mut found: Vec<String> = core
                .search_in_view("note", "view", 10, zone)
                .unwrap()
                .rows
                .into_iter()
                .map(|(hit, _)| hit.item.id)
                .collect();
            found.sort();
            assert_eq!(found, today);
            let filters = crate::SearchFilters {
                filter: Some("properties.date eq today".into()),
                time_zone: zone.map(str::to_string),
                ..Default::default()
            };
            assert_eq!(core.search("note", &filters, 10).unwrap().rows.len(), 3);
            let counted = core.view_groups("view", zone).unwrap().rows;
            assert_eq!(counted[0].count, 3);
        }
        assert_eq!(
            listed("properties.date neq today", london),
            ["listed", "new-year", "words"]
        );
        assert_eq!(
            listed("properties.date in [\"2027-01-01\", today]", london),
            ["early", "eve", "late", "listed", "new-year"]
        );
        // SAFETY: One process for each test, so nothing else reads the environment.
        unsafe { std::env::set_var("TZ", "Asia/Kathmandu") };
        assert_eq!(
            listed("properties.date eq today", None),
            ["late", "listed", "new-year"]
        );
        // SAFETY: One process for each test, so nothing else reads the environment.
        unsafe { std::env::set_var("TZ", "Europe/London") };
        assert_eq!(
            listed("properties.date eq today", None),
            ["early", "eve", "late"]
        );
        for refused in [
            core.list_ids(
                &crate::ListFilters {
                    time_zone: Some("Mars/Olympus".into()),
                    ..Default::default()
                },
                None,
            )
            .map(|_| ()),
            core.list_in_view("view", None, None, Some("Mars/Olympus"))
                .map(|_| ()),
            core.filter_changes_at("tags exists", Some("Mars/Olympus"))
                .map(|_| ()),
        ] {
            assert!(refused.unwrap_err().to_string().contains("Mars/Olympus"));
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_whole_day_item_is_on_its_own_day_for_every_reader() {
        at("2026-07-01T12:00:00Z");
        let core = copy();
        let midnight = "2026-06-30T23:00:00Z";
        for (id, properties) in [
            (
                "event",
                json!({"date": midnight, "starts_at": midnight, "all_day": true, "timezone": "Europe/London"}),
            ),
            (
                "task",
                json!({"date": midnight, "starts_at": midnight, "precision": "day", "timezone": "Europe/London"}),
            ),
            (
                "timed",
                json!({"date": midnight, "starts_at": midnight, "timezone": "Europe/London"}),
            ),
            (
                "dated",
                json!({"starts_at": "2026-07-01", "all_day": true, "timezone": "Asia/Tokyo"}),
            ),
        ] {
            put(&core, id, properties, &[]);
        }
        let listed = |filter: &str, zone: &str| {
            let filters = crate::ListFilters {
                filter: Some(filter.into()),
                time_zone: Some(zone.into()),
                ..Default::default()
            };
            let mut ids = core.list_ids(&filters, None).unwrap().rows;
            ids.sort();
            ids
        };
        let whole = ["dated", "event", "task"];
        let all = ["dated", "event", "task", "timed"];
        let grouped = |zone: &str, bucket: &str| -> Vec<(Value, u64)> {
            view(
                &core,
                json!({"group": {"by": "properties.starts_at", "bucket": bucket}}),
            );
            let rows = core.view_groups("view", Some(zone)).unwrap().rows;
            rows.into_iter().map(|g| (g.key, g.count)).collect()
        };
        for zone in ["UTC", "America/New_York"] {
            assert_eq!(
                listed("properties.starts_at eq today", zone),
                whole,
                "{zone}"
            );
            assert_eq!(
                listed("properties.starts_at lt today", zone),
                ["timed"],
                "{zone}"
            );
            assert_eq!(
                listed("properties.starts_at eq this_week", zone),
                all,
                "{zone}"
            );
            assert_eq!(
                grouped(zone, "day"),
                [(json!("2026-06-30"), 1), (json!("2026-07-01"), 3)],
                "{zone}"
            );
            assert_eq!(
                grouped(zone, "month"),
                [(json!("2026-06-01"), 1), (json!("2026-07-01"), 3)],
                "{zone}"
            );
            assert!(
                listed("properties.date eq today", zone).is_empty(),
                "{zone}"
            );
        }
        assert_eq!(listed("properties.starts_at eq today", "Asia/Tokyo"), all);
        assert_eq!(grouped("Asia/Tokyo", "day"), [(json!("2026-07-01"), 4)]);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_start_beside_a_due_day_and_a_time_in_no_zone_are_on_the_readers_day() {
        at("2026-07-01T12:00:00Z");
        let core = copy();
        let evening = "2026-06-30T20:00:00-04:00";
        for (id, properties) in [
            (
                "planned",
                json!({"starts_at": evening, "due_at": "2026-07-03", "precision": "day", "timezone": "UTC"}),
            ),
            (
                "written_in_new_york",
                json!({"starts_at": evening, "all_day": true}),
            ),
            (
                "written_in_utc",
                json!({"starts_at": "2026-07-01T00:00:00Z", "all_day": true}),
            ),
        ] {
            put(&core, id, properties, &[]);
        }
        view(
            &core,
            json!({"group": {"by": "properties.starts_at", "bucket": "day"}}),
        );
        for (zone, on_the_first) in [("America/New_York", 1), ("Asia/Tokyo", 3)] {
            let filters = crate::ListFilters {
                filter: Some("properties.starts_at eq today".into()),
                time_zone: Some(zone.into()),
                ..Default::default()
            };
            let ids = core.list_ids(&filters, None).unwrap().rows;
            assert_eq!(ids.len(), on_the_first, "{zone}: {ids:?}");
            assert!(ids.contains(&"written_in_utc".to_string()), "{zone}");
            let groups = core.view_groups("view", Some(zone)).unwrap().rows;
            let first = groups.iter().find(|g| g.key == json!("2026-07-01"));
            assert_eq!(first.unwrap().count, on_the_first as u64, "{zone}");
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn an_answer_changes_by_date_alone_at_the_next_day_of_its_zone() {
        at(NEW_YEARS_EVE);
        let core = copy();
        let changes =
            |filter: &str, zone: &str| core.filter_changes_at(filter, Some(zone)).unwrap();
        for (zone, next) in [
            ("Europe/London", "2027-01-01T00:00:00.000Z"),
            ("Asia/Kathmandu", "2027-01-01T18:15:00.000Z"),
            ("America/New_York", "2027-01-01T05:00:00.000Z"),
        ] {
            assert_eq!(
                changes("updated_at gt today-7", zone).as_deref(),
                Some(next)
            );
        }
        assert_eq!(
            changes("updated_at gt \"2026-12-24\"", "Europe/London"),
            None
        );

        view(
            &core,
            json!({"query": {"filter": "tags exists OR (properties.date lt this_month)"}}),
        );
        assert_eq!(
            core.view_changes_at("view", Some("Europe/London"))
                .unwrap()
                .as_deref(),
            Some("2027-01-01T00:00:00.000Z")
        );
        view(&core, json!({}));
        assert_eq!(core.view_changes_at("view", None).unwrap(), None);
        assert!(core.view_changes_at("another", None).is_err());

        for (now, next) in [
            ("2026-03-28T12:00:00Z", "2026-03-29T00:00:00.000Z"),
            ("2026-03-29T12:00:00Z", "2026-03-29T23:00:00.000Z"),
            ("2026-10-25T12:00:00Z", "2026-10-26T00:00:00.000Z"),
        ] {
            at(now);
            assert_eq!(
                changes("occurred_at eq today", "Europe/London").as_deref(),
                Some(next)
            );
        }
    }

    #[test]
    fn a_datetime_without_seconds_buckets_by_its_day_in_the_views_zone() {
        let core = copy();
        for (id, date) in [
            ("a", "2026-07-01T20:00Z"),
            ("b", "2026-07-01T23:30+01:00"),
            ("c", "2026-07-01T23:30-10:00"),
            ("d", "2026-07-01T20:00"),
        ] {
            put(&core, id, json!({"date":date}), &[]);
        }
        assert_eq!(
            groups(&core, "day", "UTC"),
            [
                (json!("2026-07-01"), 2),
                (json!("2026-07-02"), 1),
                (Value::Null, 1)
            ]
        );
        assert_eq!(
            groups(&core, "day", "Pacific/Auckland"),
            [(json!("2026-07-02"), 3), (Value::Null, 1)]
        );
    }

    #[test]
    fn a_date_alone_reads_only_as_year_month_day_with_four_digits() {
        let core = copy();
        for (id, date) in [
            ("a", "2026-01-05"),
            ("b", "2026-1-5"),
            ("c", "+2026-01-05"),
            ("d", " 2026-01-05"),
            ("e", "226-01-05"),
            ("f", "-0001-01-05"),
            ("g", "2026-02-30"),
        ] {
            put(&core, id, json!({"date":date}), &[]);
        }
        assert_eq!(
            groups(&core, "day", "Pacific/Auckland"),
            [(json!("2026-01-05"), 1), (Value::Null, 6)]
        );
    }

    #[test]
    fn edge_groups_require_whole_edges_and_count_unlinked_items() {
        let core = copy();
        put(&core, "a", json!({}), &[]);
        put(&core, "b", json!({}), &[]);
        put(&core, "c", json!({}), &[]);
        {
            let conn = core.conn().unwrap();
            store::meta_set(&conn, store::META_SLICE_EDGE_TYPES, r#"["parent-of"]"#).unwrap();
            for (id, source, target) in [("one", "a", "b"), ("two", "a", "c")] {
                store::upsert_edge(
                    &conn,
                    &crate::wire::WireEdge {
                        id: id.into(),
                        from_id: source.into(),
                        to_id: target.into(),
                        edge_type: "parent-of".into(),
                        properties: Default::default(),
                        version: 1,
                        created_at: "2026-01-01T00:00:00Z".into(),
                        updated_at: "2026-01-01T00:00:00Z".into(),
                    },
                )
                .unwrap();
            }
        }
        view(&core, json!({"group":{"by":"edge[parent-of]"}}));
        let groups = core.view_groups("view", None).unwrap().rows;
        assert_eq!(
            groups
                .iter()
                .map(|g| (g.key.clone(), g.count))
                .collect::<Vec<_>>(),
            [(json!("b"), 1), (json!("c"), 1), (Value::Null, 2)]
        );
        view(&core, json!({"group":{"by":"backref[parent-of]"}}));
        let groups = core.view_groups("view", None).unwrap().rows;
        assert_eq!(
            groups
                .iter()
                .map(|g| (g.key.clone(), g.count))
                .collect::<Vec<_>>(),
            [(json!("a"), 2), (Value::Null, 1)]
        );
        store::meta_set(&core.conn().unwrap(), store::META_SLICE_EDGE_TYPES, "[]").unwrap();
        assert!(
            core.view_groups("view", None)
                .unwrap_err()
                .to_string()
                .contains("not held whole")
        );
    }

    fn link(core: &Core, id: &str, source: &str, target: &str, edge_type: &str) {
        store::upsert_edge(
            &core.conn().unwrap(),
            &crate::wire::WireEdge {
                id: id.into(),
                from_id: source.into(),
                to_id: target.into(),
                edge_type: edge_type.into(),
                properties: Default::default(),
                version: 1,
                created_at: "2026-01-01T00:00:00Z".into(),
                updated_at: "2026-01-01T00:00:00Z".into(),
            },
        )
        .unwrap();
    }

    fn filtered(core: &Core, filter: &str) {
        view(
            core,
            json!({"query":{"types":["core.note"],"filter":filter}}),
        );
    }

    #[test]
    fn a_view_of_one_folders_items_follows_the_edge_and_leaves_the_rest() {
        let core = copy();
        for id in ["a", "b", "c", "d"] {
            put(&core, id, json!({}), &[]);
        }
        link(&core, "e1", "a", "folder-1", "in-folder");
        link(&core, "e2", "b", "folder-1", "in-folder");
        link(&core, "e3", "c", "folder-2", "in-folder");
        filtered(&core, r#"edge[in-folder] eq "folder-1""#);
        assert_eq!(ids(&core), ["b", "a"]);
        filtered(&core, "edge[in-folder] not_exists");
        assert_eq!(ids(&core), ["d"]);
    }

    #[test]
    fn a_view_by_source_lists_only_items_from_that_source() {
        let core = copy();
        put(&core, "a", json!({}), &[]);
        put(&core, "b", json!({}), &[]);
        core.conn()
            .unwrap()
            .execute("UPDATE items SET source = 'feed-reader' WHERE id = 'b'", [])
            .unwrap();
        filtered(&core, r#"source eq "feed-reader""#);
        assert_eq!(ids(&core), ["b"]);
        filtered(&core, r#"source neq "feed-reader""#);
        assert_eq!(ids(&core), ["a"]);
    }

    #[test]
    fn a_view_by_backref_is_answered_where_the_edge_type_is_held_whole_and_refused_otherwise() {
        let core = copy();
        for id in ["a", "b", "c"] {
            put(&core, id, json!({}), &[]);
        }
        link(&core, "e1", "a", "b", "parent-of");
        link(&core, "e2", "a", "c", "parent-of");
        filtered(&core, r#"backref[parent-of] eq "a""#);
        let refusal = core.list_in_view("view", None, None, None).unwrap_err();
        assert!(
            matches!(refusal, crate::CoreError::Invalid(_))
                && refusal.to_string().contains("backref"),
            "{refusal}"
        );
        store::meta_set(
            &core.conn().unwrap(),
            store::META_SLICE_EDGE_TYPES,
            r#"["parent-of"]"#,
        )
        .unwrap();
        assert_eq!(ids(&core), ["c", "b"]);
        filtered(&core, "backref[parent-of] not_exists");
        assert_eq!(ids(&core), ["a"]);
        filtered(&core, "backref[references] exists");
        assert!(
            core.view_groups("view", None)
                .unwrap_err()
                .to_string()
                .contains("backref")
        );
    }

    #[test]
    fn a_view_by_status_group_reads_the_types_words() {
        let core = copy();
        {
            let conn = core.conn().unwrap();
            let mut note = wire_type("core.note", None, Some("title"));
            note.rest.insert(
                "fields".into(),
                json!({ "status": { "type": "status", "status_values": [
                    { "value": "todo", "group": "not_started" },
                    { "value": "done", "group": "completed" }
                ] } }),
            );
            store::replace_types(&conn, &[note, wire_type("system.view", None, None)]).unwrap();
        }
        for (id, status) in [("a", "todo"), ("b", "done"), ("c", "pending")] {
            put(&core, id, json!({ "status": status }), &[]);
        }
        put(&core, "d", json!({}), &[]);
        filtered(&core, r#"status_group eq "completed""#);
        assert_eq!(ids(&core), ["b"]);
        filtered(&core, r#"status_group neq "completed""#);
        assert_eq!(ids(&core), ["a"]);
        filtered(&core, "status_group not_exists");
        assert_eq!(ids(&core), ["d", "c"]);
        filtered(&core, r#"status_group eq "done""#);
        assert!(
            core.list_in_view("view", None, None, None)
                .unwrap_err()
                .to_string()
                .contains("Unknown status group")
        );
    }

    fn group_keys(core: &Core) -> Vec<(Value, u64)> {
        core.view_groups("view", None)
            .unwrap()
            .rows
            .into_iter()
            .map(|group| (group.key, group.count))
            .collect()
    }

    #[test]
    fn status_groups_come_out_in_group_order_with_no_status_last() {
        let core = copy();
        {
            let conn = core.conn().unwrap();
            let mut note = wire_type("core.note", None, Some("title"));
            note.rest.insert(
                "fields".into(),
                json!({ "status": { "type": "status", "status_values": [
                    { "value": "todo", "group": "not_started" },
                    { "value": "doing", "group": "in_progress" },
                    { "value": "done", "group": "completed" },
                    { "value": "dropped", "group": "canceled" }
                ] } }),
            );
            store::replace_types(&conn, &[note, wire_type("system.view", None, None)]).unwrap();
        }
        for (id, status) in [
            ("a", "dropped"),
            ("b", "done"),
            ("c", "doing"),
            ("d", "todo"),
        ] {
            put(&core, id, json!({ "status": status }), &[]);
        }
        put(&core, "e", json!({ "status": "pending" }), &[]);
        view(&core, json!({ "group": { "by": "status_group" } }));
        assert_eq!(
            group_keys(&core),
            [
                (json!("not_started"), 1),
                (json!("in_progress"), 1),
                (json!("completed"), 1),
                (json!("canceled"), 1),
                (Value::Null, 1),
            ]
        );
        view(
            &core,
            json!({ "group": { "by": "status_group", "order": [null, "canceled"] } }),
        );
        assert_eq!(
            group_keys(&core)[..2],
            [(Value::Null, 1), (json!("canceled"), 1)]
        );
    }

    #[test]
    fn presence_counts_an_empty_list_and_an_empty_string_as_set_and_each_item_once() {
        let core = copy();
        put(&core, "a", json!({ "when": [] }), &["x", "y"]);
        put(&core, "b", json!({ "when": "" }), &[]);
        put(&core, "c", json!({ "when": null }), &["x"]);
        put(&core, "d", json!({}), &[]);
        for (by, expected) in [("properties.when", (2, 2)), ("tags", (2, 2))] {
            view(
                &core,
                json!({ "group": { "by": by, "bucket": "presence" } }),
            );
            assert_eq!(
                group_keys(&core),
                [(json!(false), expected.0), (json!(true), expected.1)],
                "{by}"
            );
        }
    }

    #[test]
    fn a_view_lists_a_visible_item_beneath_a_hidden_one_and_never_the_hidden_one() {
        const ROOT: &str = "01a00000-0000-7000-8000-0000000000a1";
        const MIDDLE: &str = "01a00000-0000-7000-8000-0000000000a2";
        const LEAF: &str = "01a00000-0000-7000-8000-0000000000a3";
        let core = copy();
        {
            let conn = core.conn().unwrap();
            store::replace_types(
                &conn,
                &[
                    wire_type("core.note", None, Some("title")),
                    wire_type("app.acme.setting", Some("core.note"), Some("title")),
                    wire_type("system.view", None, None),
                ],
            )
            .unwrap();
        }
        put(&core, ROOT, json!({}), &[]);
        put(&core, LEAF, json!({}), &[]);
        {
            let conn = core.conn().unwrap();
            let middle = wire_item(
                MIDDLE,
                "app.acme.setting",
                "active",
                "2026-01-01T00:00:00Z",
                json!({}),
            );
            store::put_server_item(
                &conn,
                &middle,
                Some(&[]),
                &crate::catalog::load(&conn).unwrap(),
            )
            .unwrap();
            store::meta_set(&conn, store::META_SLICE_EDGE_TYPES, r#"["parent-of"]"#).unwrap();
            for (id, from, to) in [("e1", ROOT, MIDDLE), ("e2", MIDDLE, LEAF)] {
                conn.execute(
                    "INSERT INTO edges (id, from_id, to_id, edge_type, properties, version, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'parent-of', '{}', 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                    [id, from, to],
                )
                .unwrap();
            }
        }
        view(
            &core,
            json!({ "query": { "types": ["core.note"], "beneath": ROOT } }),
        );
        let mut held = ids(&core);
        held.sort();
        assert_eq!(held, [ROOT, LEAF]);
    }

    #[test]
    fn grouping_honors_hidden_values() {
        let core = copy();
        put(&core, "a", json!({}), &["x"]);
        put(&core, "b", json!({}), &["y"]);
        view(&core, json!({"group":{"by":"tags"}}));
        assert_eq!(core.view_groups("view", None).unwrap().rows.len(), 2);
        view(&core, json!({"group":{"by":"tags","hidden":["x"]}}));
        let groups = core.view_groups("view", None).unwrap().rows;
        assert_eq!((groups.len(), groups[0].key.clone()), (1, json!("y")));
    }

    #[test]
    fn evaluation_refuses_partial_hydration_or_a_slice_missing_a_tier() {
        let core = copy();
        put(&core, "a", json!({"title":"pasta"}), &[]);
        view(&core, json!({}));
        assert_eq!(ids(&core), ["a"]);
        assert_eq!(
            core.search_in_view("pasta", "view", 10, None)
                .unwrap()
                .rows
                .len(),
            1
        );
        assert_eq!(
            core.list_views().unwrap().rows[0].settings["query"]["types"][0],
            "core.note"
        );
        store::meta_set(&core.conn().unwrap(), store::META_SLICE_TIER, "library").unwrap();
        assert!(
            core.list_in_view("view", None, None, None)
                .unwrap_err()
                .to_string()
                .contains("all tier")
        );
        assert!(
            core.search_in_view("pasta", "view", 10, None)
                .unwrap_err()
                .to_string()
                .contains("all tier")
        );
        assert!(
            core.view_groups("view", None)
                .unwrap_err()
                .to_string()
                .contains("all tier")
        );
        store::meta_set(&core.conn().unwrap(), store::META_SLICE_TIER, "all").unwrap();
        store::meta_set(
            &core.conn().unwrap(),
            store::META_HYDRATE_STATE,
            store::HYDRATE_IN_PROGRESS,
        )
        .unwrap();
        assert!(matches!(
            core.list_in_view("view", None, None, None),
            Err(crate::CoreError::HydrationIncomplete)
        ));
        assert!(matches!(
            core.view_groups("view", None),
            Err(crate::CoreError::HydrationIncomplete)
        ));
        assert!(matches!(
            core.search_in_view("pasta", "view", 10, None),
            Err(crate::CoreError::HydrationIncomplete)
        ));
        assert!(core.view("view").unwrap().is_some());
        assert_eq!(
            core.list_views().unwrap().completeness,
            crate::Completeness::Partial
        );

        {
            let conn = core.conn().unwrap();
            conn.execute(
                "DELETE FROM meta WHERE key IN (?1, ?2)",
                [store::META_HYDRATE_STATE, store::META_EVENT_CURSOR],
            )
            .unwrap();
            store::meta_set(&conn, store::META_REFILL, "{}").unwrap();
        }
        assert_eq!(
            core.list_views().unwrap().completeness,
            crate::Completeness::Stale
        );
        assert!(matches!(
            core.list_in_view("view", None, None, None),
            Err(crate::CoreError::HydrationIncomplete)
        ));
        assert!(matches!(
            core.view_groups("view", None),
            Err(crate::CoreError::HydrationIncomplete)
        ));
        assert!(matches!(
            core.search_in_view("pasta", "view", 10, None),
            Err(crate::CoreError::HydrationIncomplete)
        ));
    }
    #[test]
    fn tags_sort_by_the_first_lexical_tag_with_untagged_items_last() {
        let core = copy();
        put(&core, "a", json!({}), &["z", "c"]);
        put(&core, "b", json!({}), &["a", "y"]);
        put(&core, "c", json!({}), &["b"]);
        put(&core, "d", json!({}), &[]);
        view(&core, json!({"sort":[{"by":"tags","direction":"asc"}]}));
        assert_eq!(ids(&core), ["b", "c", "a", "d"]);
        view(&core, json!({"sort":[{"by":"tags","direction":"desc"}]}));
        assert_eq!(ids(&core), ["a", "c", "b", "d"]);
    }

    #[test]
    fn source_sorts_by_code_in_bytes_with_ascending_ids_breaking_ties() {
        let core = copy();
        for id in ["a", "b", "c", "d", "e"] {
            put(&core, id, json!({}), &[]);
        }
        for (id, source) in [
            ("a", "unknown"),
            ("b", "zeta"),
            ("c", "Zulu"),
            ("d", "\u{e9}clair"),
            ("e", "zeta"),
        ] {
            core.conn()
                .unwrap()
                .execute(
                    "UPDATE items SET source = ?1 WHERE id = ?2",
                    rusqlite::params![source, id],
                )
                .unwrap();
        }
        view(&core, json!({"sort":[{"by":"source","direction":"asc"}]}));
        assert_eq!(ids(&core), ["c", "a", "b", "e", "d"]);
        view(&core, json!({"sort":[{"by":"source","direction":"desc"}]}));
        assert_eq!(ids(&core), ["d", "b", "e", "a", "c"]);
    }

    #[test]
    fn numeric_group_keys_match_equal_integer_and_real_values_but_not_booleans() {
        let core = copy();
        put(&core, "a", json!({"rank":1}), &[]);
        put(&core, "b", json!({"rank":1.0}), &[]);
        put(&core, "c", json!({"rank":true}), &[]);
        view(
            &core,
            json!({"group":{"by":"properties.rank","order":[1.0]}}),
        );
        let groups = core.view_groups("view", None).unwrap().rows;
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].count, 2);
        assert_eq!(groups[1].key, json!(true));
        view(
            &core,
            json!({"group":{"by":"properties.rank","hidden":[1.0]}}),
        );
        let groups = core.view_groups("view", None).unwrap().rows;
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].key, json!(true));
    }

    #[test]
    fn numeric_sort_uses_the_servers_double_precision_for_large_stored_integers() {
        let core = copy();
        put(&core, "a", json!({"rank":9007199254740993u64}), &[]);
        put(&core, "b", json!({"rank":9007199254740992u64}), &[]);
        view(
            &core,
            json!({"sort":[{"by":"properties.rank","direction":"asc"}]}),
        );
        assert_eq!(ids(&core), ["a", "b"]);
    }
    #[test]
    fn an_ungrouped_view_returns_one_count_and_stored_layouts_are_ignored() {
        let core = copy();
        put(&core, "a", json!({"amount":2}), &[]);
        put(&core, "b", json!({"amount":"3"}), &[]);
        put(&core, "c", json!({}), &[]);
        view(
            &core,
            json!({"layouts":[{"id":"list","kind":"chart","group":{"by":"tags"},"sort":[{"by":"title","direction":"asc"}]}]}),
        );
        let groups = core.view_groups("view", None).unwrap().rows;
        assert_eq!(
            groups,
            vec![super::ViewGroup {
                key: Value::Null,
                count: 3
            }]
        );
        assert_eq!(ids(&core), ["c", "b", "a"]);
        core.conn()
            .unwrap()
            .execute("DELETE FROM items WHERE type = 'core.note'", [])
            .unwrap();
        assert!(core.view_groups("view", None).unwrap().rows.is_empty());
    }

    #[test]
    fn title_sort_and_groups_use_literal_inherited_display_hint_fields() {
        let core = copy();
        {
            let conn = core.conn().unwrap();
            let mut child = wire_type("user.memo", Some("core.note"), None);
            child.display_hints = None;
            store::replace_types(
                &conn,
                &[
                    wire_type("core.note", None, Some("display.name")),
                    child,
                    wire_type("system.view", None, None),
                ],
            )
            .unwrap();
            let catalog = crate::catalog::load(&conn).unwrap();
            for (id, name) in [("a", "Z"), ("b", "A")] {
                let row = wire_item(
                    id,
                    "user.memo",
                    "active",
                    "2026-01-01T00:00:00Z",
                    json!({"display.name":name,"title":"ignored"}),
                );
                store::put_server_item(&conn, &row, Some(&[]), &catalog).unwrap();
            }
        }
        view(
            &core,
            json!({"sort":[{"by":"title","direction":"asc"}],"group":{"by":"title"}}),
        );
        assert_eq!(ids(&core), ["b", "a"]);
        assert_eq!(
            core.view_groups("view", None)
                .unwrap()
                .rows
                .into_iter()
                .map(|g| g.key)
                .collect::<Vec<_>>(),
            [json!("A"), json!("Z")]
        );
    }
    #[test]
    fn unreadable_properties_refuse_dependent_groups_instead_of_counting_them_missing() {
        let core = copy();
        put(&core, "a", json!({"title":"A","rank":1}), &["x"]);
        for by in ["title", "properties.rank", "properties.unknown"] {
            view(&core, json!({"group":{"by":by}}));
            for raw in ["{broken", "[]", "null", "true"] {
                core.conn()
                    .unwrap()
                    .execute(
                        "UPDATE items SET properties = ? WHERE id = 'a'",
                        [r#"{"title":"A","rank":1}"#],
                    )
                    .unwrap();
                assert_eq!(core.view_groups("view", None).unwrap().rows[0].count, 1);
                core.conn()
                    .unwrap()
                    .execute("UPDATE items SET properties = ? WHERE id = 'a'", [raw])
                    .unwrap();
                assert!(core.view_groups("view", None).is_err(), "{by}: {raw}");
            }
        }
        view(&core, json!({"group":{"by":"tags"}}));
        assert_eq!(
            core.view_groups("view", None).unwrap().rows[0].key,
            json!("x")
        );
    }

    #[test]
    fn a_view_leaves_out_an_item_the_server_did_not_list_in_its_items_search_and_groups() {
        let core = copy();
        for id in ["shown", "hidden"] {
            put(&core, id, json!({"title": "zebra"}), &["x"]);
        }
        view(&core, json!({"group":{"by":"tags"}}));
        let sorted = |core: &Core| {
            let mut ids = ids(core);
            ids.sort();
            ids
        };
        let groups = |core: &Core| core.view_groups("view", None).unwrap().rows[0].count;
        let found = |core: &Core| -> Vec<String> {
            let mut ids: Vec<String> = core
                .search_in_view("zebra", "view", 10, None)
                .unwrap()
                .rows
                .into_iter()
                .map(|(hit, _)| hit.item.id)
                .collect();
            ids.sort();
            ids
        };
        let conn = core.conn().unwrap();
        crate::reach::set_listed(&conn, "hidden", true).unwrap();
        drop(conn);
        assert_eq!(sorted(&core), ["hidden", "shown"]);
        assert_eq!(found(&core), ["hidden", "shown"]);
        assert_eq!(groups(&core), 2);
        let conn = core.conn().unwrap();
        crate::reach::set_listed(&conn, "hidden", false).unwrap();
        drop(conn);
        assert_eq!(sorted(&core), ["shown"]);
        assert_eq!(found(&core), ["shown"]);
        assert_eq!(groups(&core), 1);
    }
}
