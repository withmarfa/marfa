use marfa_rules::catalog::STATUS_GROUPS;
use marfa_rules::filter::{self, Today};
use marfa_rules::group::{self, Bucket, Grouping, Tally};
use marfa_rules::{pointer, whole_day};
use rusqlite::types::Value;
use serde_json::{Value as Json, json};

use super::compile::{Sql, expression, judge_terms, selection_shown};
use super::reach::Reach;
use super::views::{ask_of, held, order_of, unlistable};
use crate::app::App;
use crate::app::access::{Caller, Level};
use crate::app::answers::ANSWER_BYTES;
use crate::app::catalog::Catalog;
use crate::app::items::{self, Reader, reading};
use crate::app::refusal::{Refusal, Result};

pub const MAX_ITEMS: i64 = 100_000;
pub const MAX_GROUPS: usize = 1_000;

fn bound(path: &str, message: &str) -> Refusal {
    Refusal::invalid_at(path, message).with_detail("field", pointer::dotted(path))
}

fn property_key(name: &str) -> Sql {
    let path = Value::Text(format!("$.{}", Json::String(name.to_string())));
    let text = "CASE json_type(i.properties, ?) WHEN 'true' THEN 'true' WHEN 'false' THEN 'false' \
                WHEN 'integer' THEN json_quote(json_extract(i.properties, ?)) \
                WHEN 'real' THEN json_quote(json_extract(i.properties, ?)) \
                WHEN 'text' THEN json_quote(json_extract(i.properties, ?)) ELSE 'null' END";
    let mut sql = Sql::new(text);
    sql.values = vec![path; 4];
    sql
}

fn title_key(catalog: &Catalog) -> Sql {
    let rules = &catalog.rules;
    let mut sql = Sql::new("CASE i.type");
    for (type_id, _) in rules.declared() {
        let field = rules.title_property(type_id);
        if field != "title" {
            sql.push(" WHEN ");
            sql.bind(type_id.to_string());
            sql.push(" THEN ");
            sql.append(&property_key(field));
        }
    }
    sql.push(" ELSE ");
    sql.append(&property_key("title"));
    sql.push(" END");
    sql
}

fn when(sql: &mut Sql, term: &str, then: &str, reach: &Reach, catalog: &Catalog) -> Result<()> {
    let parsed =
        filter::parse_fixed(term).map_err(|_| Refusal::internal("a group term did not parse"))?;
    sql.push(" WHEN ");
    expression(sql, &parsed, reach, catalog)?;
    sql.push(" THEN ");
    sql.bind(then.to_string());
    Ok(())
}

fn key_of(grouping: &Grouping<'_>, reach: &Reach, catalog: &Catalog) -> Result<(Sql, Sql)> {
    let none = Sql::default();
    let Some(by) = grouping.by else {
        return Ok((Sql::new("'null'"), none));
    };
    if grouping.bucket == Some(Bucket::Presence) {
        let mut sql = Sql::new("CASE");
        when(&mut sql, &format!("{by} exists"), "true", reach, catalog)?;
        sql.push(" ELSE 'false' END");
        return Ok((sql, none));
    }
    if let Some(edge) = grouping.edge() {
        let mut join = Sql::default();
        let far = if edge.backref {
            join.push(" LEFT JOIN (edges e JOIN items s ON s.id = e.from_id AND ");
            reach.clause(&mut join, "s", false);
            join.push(") ON e.to_id = i.id AND e.edge_type = ");
            "e.from_id"
        } else {
            join.push(" LEFT JOIN edges e ON e.from_id = i.id AND e.edge_type = ");
            "e.to_id"
        };
        join.bind(edge.edge_type.to_string());
        return Ok((Sql::new(&format!("json_quote({far})")), join));
    }
    Ok(match by {
        "tags" => (
            Sql::new("json_quote(t.tag)"),
            Sql::new(" LEFT JOIN item_tags t ON t.item_seq = i.seq"),
        ),
        "status_group" => {
            let mut sql = Sql::new("CASE");
            for status in STATUS_GROUPS {
                let word = Json::String(status.to_string()).to_string();
                when(
                    &mut sql,
                    &format!("status_group eq {word}"),
                    &word,
                    reach,
                    catalog,
                )?;
            }
            sql.push(" ELSE 'null' END");
            (sql, none)
        }
        "title" => (title_key(catalog), none),
        "created_at" | "updated_at" | "occurred_at" | "type" | "state" | "tier" | "source" => {
            (Sql::new(&format!("json_quote(i.{by})")), none)
        }
        field => match group::property_name(field) {
            Ok(name) => (property_key(name), none),
            Err(_) => return Err(Refusal::internal("a read group names no field")),
        },
    })
}

fn groups(read: &Reader<'_, '_>, id: &str, today: &Today) -> Result<String> {
    let reach = Reach::of_own(read)?;
    let (_, settings) = held(read, id)?;
    let ask = ask_of(id, &settings, today)?;
    judge_terms(read, &ask)?;
    order_of(id, &settings, &read.catalog)?;
    let setting = settings.get("group");
    let grouping = Grouping::read(setting).map_err(|_| unlistable(id))?;
    if let Some(edge) = grouping.edge() {
        read.caller.require_edge(edge.edge_type, Level::Read)?;
    }
    let selected = selection_shown(
        &reach,
        |type_id| !items::is_hidden(type_id),
        &ask,
        &read.catalog,
        false,
    )?;

    let reads_properties = grouping.reads_properties();
    let mut counted = Sql::new("SELECT count(*), coalesce(sum(unreadable), 0) FROM (SELECT ");
    counted.push(if reads_properties {
        "json_type(i.properties) IS NOT 'object'"
    } else {
        "0"
    });
    counted.push(" AS unreadable FROM items i WHERE ");
    counted.append(&selected);
    counted.push(" LIMIT ");
    counted.bind(MAX_ITEMS + 1);
    counted.push(")");
    let (listed, unreadable): (i64, i64) = read.tx.query_row(
        &counted.text,
        rusqlite::params_from_iter(&counted.values),
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if listed > MAX_ITEMS {
        return Err(bound(
            "/group",
            &format!(
                "View {id} lists more than {MAX_ITEMS} items, too many to group. Narrow the view's query."
            ),
        ));
    }
    if unreadable > 0 {
        return Err(Refusal::internal("stored properties do not read"));
    }

    let (key, join) = key_of(&grouping, &reach, &read.catalog)?;
    let date = grouping.date_bucket();
    let own_zone = date
        .and_then(|_| group::property_name(grouping.by?).ok())
        .and_then(|name| whole_day::zone_sql("i.properties", name));
    let mut sql = Sql::new("SELECT ");
    sql.append(&key);
    sql.push(", ");
    sql.push(own_zone.as_deref().unwrap_or("NULL"));
    sql.push(" FROM items i");
    sql.append(&join);
    sql.push(" WHERE ");
    sql.append(&selected);
    let mut tally = Tally::new(setting);
    let mut statement = read.tx.prepare(&sql.text)?;
    let mut rows = statement.query(rusqlite::params_from_iter(&sql.values))?;
    let mut keys_bytes = 0;
    while let Some(row) = rows.next()? {
        let mut text: String = row.get(0)?;
        let mut key: Json = serde_json::from_str(&text)
            .map_err(|_| Refusal::internal("a group key is not JSON"))?;
        if let Some(bucket) = date {
            let own: Option<String> = row.get(1)?;
            let zone = whole_day::read_in(own.as_deref(), today.zone());
            key = group::date_key(&key, bucket, &zone);
            text = key.to_string();
        }
        let held = tally.len();
        tally
            .add(key, 1)
            .ok_or_else(|| Refusal::internal("a group count passed its range"))?;
        if tally.len() > held {
            keys_bytes += text.len();
        }
        if keys_bytes > ANSWER_BYTES {
            return Err(bound(
                "/group/by",
                &format!(
                    "The names of view {id}'s groups come to more than 4 MiB, too much to answer. \
                     Filter the view, or group it by another property."
                ),
            )
            .with_detail("limit_bytes", ANSWER_BYTES));
        }
        if tally.len() > MAX_GROUPS {
            return Err(bound(
                "/group/by",
                &format!("View {id} has more than {MAX_GROUPS} groups, too many to answer."),
            ));
        }
    }
    let arranged = tally.arranged(setting, grouping.by);
    let groups: Vec<Json> = arranged
        .into_iter()
        .map(|(key, count)| json!({ "key": key, "count": count }))
        .collect();
    Ok(json!({ "groups": groups }).to_string())
}

pub async fn view_groups(app: &App, caller: &Caller, id: String, today: Today) -> Result<String> {
    reading(app, caller, move |read| groups(read, &id, &today)).await
}
