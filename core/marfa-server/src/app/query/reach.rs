use marfa_rules::catalog::Catalog as Rules;

use rusqlite::Transaction;

use super::compile::Sql;
use crate::app::access::Caller;
use crate::app::catalog::Catalog;
use crate::app::items::Reader;
use crate::app::refusal::Result;

/// A type in no list is left out, so a type written after this snapshot cannot pass.
#[derive(Clone, Debug)]
pub struct Reach {
    open: Vec<String>,
    held: Vec<String>,
    sources: Vec<String>,
    own: Vec<String>,
    own_source: String,
    shared: Vec<String>,
    filtered: Vec<String>,
    shared_sources: Vec<String>,
    connectors: Vec<String>,
    whole: bool,
}

const PRESENT_TYPES: &str = "WITH RECURSIVE present(name) AS (
        SELECT MIN(type) FROM items
        UNION ALL
        SELECT (SELECT MIN(type) FROM items WHERE type > present.name)
        FROM present WHERE present.name IS NOT NULL
    ) SELECT name FROM present WHERE name IS NOT NULL";

impl Reach {
    pub fn of(read: &Reader<'_, '_>) -> Result<Reach> {
        read.caller.require_reach()?;
        Reach::held(read)
    }

    pub fn held(read: &Reader<'_, '_>) -> Result<Reach> {
        Reach::within(read.tx, &read.caller, &read.catalog)
    }

    pub fn of_own(read: &Reader<'_, '_>) -> Result<Reach> {
        read.caller.require_reach()?;
        Reach::within_own(read.tx, &read.caller, &read.catalog)
    }

    pub fn within_own(tx: &Transaction<'_>, caller: &Caller, catalog: &Catalog) -> Result<Reach> {
        Reach::build(tx, caller, catalog, true)
    }

    pub fn within(tx: &Transaction<'_>, caller: &Caller, catalog: &Catalog) -> Result<Reach> {
        Reach::build(tx, caller, catalog, false)
    }

    fn build(tx: &Transaction<'_>, caller: &Caller, catalog: &Catalog, own: bool) -> Result<Reach> {
        let present = present(tx)?;
        let own_source = caller
            .key()
            .map(|key| key.source.clone())
            .unwrap_or_default();
        let owners = own.then(|| caller.owners_shared()).flatten();
        let mut reach = Reach {
            open: Vec::new(),
            held: Vec::new(),
            sources: Vec::new(),
            own: Vec::new(),
            own_source,
            shared: Vec::new(),
            filtered: Vec::new(),
            shared_sources: Vec::new(),
            connectors: owners
                .map(|(_, held)| held.iter().cloned().collect())
                .unwrap_or_default(),
            whole: true,
        };
        for type_id in present {
            if !caller.may_read_type(&type_id) {
                reach.whole = false;
                if own
                    && caller.reads_mapped(&type_id)
                    && caller
                        .levers()?
                        .lists(&catalog.rules, &type_id, &reach.own_source)
                {
                    reach.own.push(type_id.clone());
                }
                if let Some((shared, held)) = owners
                    && shared.contains(&type_id)
                {
                    match caller.levers()?.listed_sources(&catalog.rules, &type_id) {
                        None => reach.shared.push(type_id),
                        Some(listed) => {
                            reach.shared_sources = listed
                                .iter()
                                .filter(|source| !held.contains(*source))
                                .cloned()
                                .collect();
                            reach.filtered.push(type_id);
                        }
                    }
                }
                continue;
            }
            match caller.levers()?.listed_sources(&catalog.rules, &type_id) {
                None => reach.open.push(type_id),
                Some(sources) => {
                    reach.sources = sources.to_vec();
                    reach.held.push(type_id);
                    reach.whole = false;
                }
            }
        }
        Ok(reach)
    }

    pub fn types(&self) -> impl Iterator<Item = &str> {
        self.open
            .iter()
            .chain(&self.held)
            .chain(&self.own)
            .chain(&self.shared)
            .chain(&self.filtered)
            .map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.open.is_empty() && self.held.is_empty() && self.own.is_empty() && !self.owners_any()
    }

    fn owners_any(&self) -> bool {
        !self.shared.is_empty() || !self.filtered.is_empty()
    }

    pub fn is_whole(&self) -> bool {
        self.whole
    }

    pub fn narrowed(&self, keep: impl Fn(&str) -> bool) -> Reach {
        let kept = |types: &[String]| {
            types
                .iter()
                .filter(|type_id| keep(type_id))
                .cloned()
                .collect()
        };
        Reach {
            open: kept(&self.open),
            held: kept(&self.held),
            sources: self.sources.clone(),
            own: kept(&self.own),
            own_source: self.own_source.clone(),
            shared: kept(&self.shared),
            filtered: kept(&self.filtered),
            shared_sources: self.shared_sources.clone(),
            connectors: self.connectors.clone(),
            whole: false,
        }
    }

    pub fn only_type(&self) -> Option<&str> {
        match (
            self.open.as_slice(),
            self.held.is_empty() && self.own.is_empty() && !self.owners_any(),
        ) {
            ([only], true) => Some(only),
            _ => None,
        }
    }

    /// Whether a type here is held to a source. `OR` across the lists
    /// takes the type index out of order, so such a reach walks the order.
    pub fn narrows_by_source(&self) -> bool {
        !self.held.is_empty()
            || (!self.own.is_empty() && !self.open.is_empty())
            || self.owners_any()
    }

    fn own_alone(&self) -> bool {
        self.open.is_empty() && self.held.is_empty() && !self.own.is_empty() && !self.owners_any()
    }

    pub fn walked(&self, sql: &mut Sql, alias: &str) {
        if self.own_alone() {
            self.clause(sql, alias, false);
            return;
        }
        sql.push(&format!("{alias}.type IN ("));
        sql.list(&self.types().collect::<Vec<_>>());
        sql.push(")");
    }

    /// `unindexed` keeps the planner off the type index, for a query an order index serves better.
    pub fn clause(&self, sql: &mut Sql, alias: &str, unindexed: bool) {
        let mark = if unindexed { "+" } else { "" };
        if self.own_alone() {
            sql.push(&format!("({mark}{alias}.type IN ("));
            sql.list(&self.own);
            sql.push(&format!(") AND {mark}{alias}.source = "));
            sql.bind(self.own_source.clone());
            sql.push(")");
            return;
        }
        sql.push(&format!("({mark}{alias}.type IN ("));
        sql.list(&self.open);
        sql.push(")");
        if !self.held.is_empty() {
            sql.push(&format!(" OR ({mark}{alias}.type IN ("));
            sql.list(&self.held);
            sql.push(&format!(") AND +{alias}.source IN ("));
            sql.list(&self.sources);
            sql.push("))");
        }
        if !self.own.is_empty() {
            sql.push(&format!(" OR ({mark}{alias}.type IN ("));
            sql.list(&self.own);
            sql.push(&format!(") AND +{alias}.source = "));
            sql.bind(self.own_source.clone());
            sql.push(")");
        }
        for (types, listed, sources) in self.owner_arms() {
            sql.push(&format!(" OR ({mark}{alias}.type IN ("));
            sql.list(types);
            let held = if listed { "IN" } else { "NOT IN" };
            sql.push(&format!(") AND +{alias}.source {held} ("));
            sql.list(sources);
            sql.push("))");
        }
        sql.push(")");
    }

    // `true` takes the sources listed and `false` leaves them out.
    fn owner_arms(&self) -> impl Iterator<Item = (&[String], bool, &[String])> {
        [
            (self.shared.as_slice(), false, self.connectors.as_slice()),
            (
                self.filtered.as_slice(),
                true,
                self.shared_sources.as_slice(),
            ),
        ]
        .into_iter()
        .filter(|(types, _, _)| !types.is_empty())
    }

    pub(crate) fn source_clause(&self, sql: &mut Sql, alias: &str) {
        if self.own_alone() {
            sql.push(&format!(" AND +{alias}.source = "));
            sql.bind(self.own_source.clone());
            return;
        }
        let open = !self.open.is_empty();
        let held = !self.held.is_empty();
        let own = !self.own.is_empty() || self.owners_any();
        if held && !open && !own {
            sql.push(&format!(
                " AND +{alias}.source IN (SELECT value FROM json_each("
            ));
            sql.bind(serde_json::json!(self.sources).to_string());
            sql.push("))");
            return;
        }
        if open && !held && !own {
            return;
        }
        if !open && !held && !own {
            sql.push(" AND 0");
            return;
        }
        sql.push(" AND ");
        self.json_clause(sql, alias, true);
    }

    pub(crate) fn json_clause(&self, sql: &mut Sql, alias: &str, unindexed: bool) {
        let mark = if unindexed { "+" } else { "" };
        let type_in = |sql: &mut Sql, types: &[String]| {
            sql.push(&format!(
                "{mark}{alias}.type IN (SELECT value FROM json_each("
            ));
            sql.bind(serde_json::json!(types).to_string());
            sql.push("))");
        };
        if self.own_alone() {
            sql.push("(");
            type_in(sql, &self.own);
            sql.push(&format!(" AND {mark}{alias}.source = "));
            sql.bind(self.own_source.clone());
            sql.push(")");
            return;
        }
        sql.push("(");
        let mut any = false;
        if !self.open.is_empty() {
            type_in(sql, &self.open);
            any = true;
        }
        if !self.held.is_empty() {
            if any {
                sql.push(" OR ");
            }
            sql.push("(");
            type_in(sql, &self.held);
            sql.push(&format!(
                " AND +{alias}.source IN (SELECT value FROM json_each("
            ));
            sql.bind(serde_json::json!(self.sources).to_string());
            sql.push(")))");
            any = true;
        }
        if !self.own.is_empty() {
            if any {
                sql.push(" OR ");
            }
            sql.push("(");
            type_in(sql, &self.own);
            sql.push(&format!(" AND +{alias}.source = "));
            sql.bind(self.own_source.clone());
            sql.push(")");
            any = true;
        }
        for (types, listed, sources) in self.owner_arms() {
            if any {
                sql.push(" OR ");
            }
            sql.push("(");
            type_in(sql, types);
            let held = if listed { "IN" } else { "NOT IN" };
            sql.push(&format!(
                " AND +{alias}.source {held} (SELECT value FROM json_each("
            ));
            sql.bind(serde_json::json!(sources).to_string());
            sql.push(")))");
            any = true;
        }
        if !any {
            sql.push("0");
        }
        sql.push(")");
    }

    #[cfg(test)]
    pub fn testing(open: &[&str], held: &[&str], sources: &[&str]) -> Reach {
        let owned = |list: &[&str]| list.iter().map(ToString::to_string).collect();
        Reach {
            open: owned(open),
            held: owned(held),
            sources: owned(sources),
            own: Vec::new(),
            own_source: String::new(),
            shared: Vec::new(),
            filtered: Vec::new(),
            shared_sources: Vec::new(),
            connectors: Vec::new(),
            whole: false,
        }
    }

    #[cfg(test)]
    pub fn testing_own(own: &[&str], source: &str) -> Reach {
        Reach {
            open: Vec::new(),
            held: Vec::new(),
            sources: Vec::new(),
            own: own.iter().map(ToString::to_string).collect(),
            own_source: source.to_string(),
            shared: Vec::new(),
            filtered: Vec::new(),
            shared_sources: Vec::new(),
            connectors: Vec::new(),
            whole: false,
        }
    }
}

fn present(tx: &Transaction<'_>) -> Result<Vec<String>> {
    Ok(tx
        .prepare_cached(PRESENT_TYPES)?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub struct Readable {
    types: Vec<String>,
    own: Vec<String>,
    own_source: String,
    shared: Vec<String>,
    connectors: Vec<String>,
}

impl Readable {
    pub fn of(tx: &Transaction<'_>, caller: &Caller) -> Result<Option<Readable>> {
        let present = present(tx)?;
        let (types, unread): (Vec<String>, Vec<String>) = present
            .into_iter()
            .partition(|type_id| caller.may_read_type(type_id));
        if unread.is_empty() {
            return Ok(None);
        }
        let owners = caller.owners_shared();
        Ok(Some(Readable {
            types,
            own: unread
                .iter()
                .filter(|type_id| caller.reads_mapped(type_id))
                .cloned()
                .collect(),
            own_source: caller.own_source().to_string(),
            shared: unread
                .into_iter()
                .filter(|type_id| owners.is_some_and(|(shared, _)| shared.contains(type_id)))
                .collect(),
            connectors: owners
                .map(|(_, held)| held.iter().cloned().collect())
                .unwrap_or_default(),
        }))
    }

    #[cfg(test)]
    pub fn testing(types: Vec<String>) -> Readable {
        Readable {
            own: types.clone(),
            own_source: "connector".into(),
            shared: types.clone(),
            connectors: types.clone(),
            types,
        }
    }

    pub fn types(&self) -> &[String] {
        &self.types
    }

    pub fn clause(&self, sql: &mut Sql, alias: &str, types: &str) {
        let among = |sql: &mut Sql, values: &[String]| {
            sql.push("(SELECT value FROM json_each(");
            sql.bind(serde_json::json!(values).to_string());
            sql.push("))");
        };
        sql.push(&format!("({alias}.type IN (SELECT type FROM {types})"));
        if !self.own.is_empty() {
            sql.push(&format!(" OR ({alias}.type IN "));
            among(sql, &self.own);
            sql.push(&format!(" AND {alias}.source = "));
            sql.bind(self.own_source.clone());
            sql.push(")");
        }
        if !self.shared.is_empty() {
            sql.push(&format!(" OR ({alias}.type IN "));
            among(sql, &self.shared);
            sql.push(&format!(" AND {alias}.source NOT IN "));
            among(sql, &self.connectors);
            sql.push(")");
        }
        sql.push(")");
    }
}

pub fn keeps_type(rules: &Rules, named: &[String], hidden: bool, type_id: &str) -> bool {
    if named.is_empty() {
        return hidden || !crate::app::items::is_hidden(type_id);
    }
    named.iter().any(|entry| {
        if hidden {
            rules.matches(entry, type_id)
        } else {
            marfa_rules::folder::takes_type(rules, entry, type_id)
        }
    })
}
