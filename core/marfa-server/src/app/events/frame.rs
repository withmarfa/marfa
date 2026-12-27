use marfa_rules::catalog::Catalog as Rules;
use serde_json::{Map, Value};

use crate::app::access::{Caller, Holding, Permission};
use crate::app::connectors::ReadOnly;
use crate::app::item_links::Links;
use crate::app::refusal::{Refusal, Result};

#[derive(Clone, Debug, Default)]
pub struct Filter {
    pub types: Vec<String>,
    pub edges: bool,
    pub copy: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Item,
    Edge,
    Rows,
    Attention,
    CloudLink,
}

#[derive(Clone, Copy)]
pub struct Head<'a> {
    pub id: i64,
    pub event_type: &'a str,
    pub type_id: &'a str,
    pub source: &'a str,
}

pub(super) enum Verdict {
    Send(String),
    Withhold,
    Unreadable,
}

pub enum Judged {
    Shown(Map<String, Value>),
    Withheld,
    Unreadable,
}

pub struct Judge<'a> {
    pub caller: &'a Caller,
    pub levers: &'a Holding,
    pub rules: &'a Rules,
    pub read_only: &'a ReadOnly,
    pub links: &'a Links,
    pub filter: &'a Filter,
    pub own: bool,
}

impl Judge<'_> {
    /// Decides from the columns alone, so a payload a stream does not send is not read.
    pub fn wants(&self, entry: &Head<'_>) -> Option<Kind> {
        if entry.event_type == crate::app::attention::RAISED {
            let unfiltered = !self.filter.copy && self.filter.types.is_empty();
            return (unfiltered && self.caller.reads_attention()).then_some(Kind::Attention);
        }
        if entry.event_type == crate::app::cloud::CHANGED {
            let unfiltered = !self.filter.copy && self.filter.types.is_empty();
            return (unfiltered && self.caller.holds(Permission::ConfigManage))
                .then_some(Kind::CloudLink);
        }
        let kind = if entry.event_type.starts_with("edge.") {
            if !self.filter.edges {
                return None;
            }
            Kind::Edge
        } else if entry.event_type == crate::app::tables::ROWS_CHANGED {
            if !self.selects(entry) {
                return None;
            }
            Kind::Rows
        } else {
            if !self.selects(entry) {
                return None;
            }
            Kind::Item
        };
        (self.reads(entry) && (self.filter.copy || self.listed(entry))).then_some(kind)
    }

    fn reads(&self, entry: &Head<'_>) -> bool {
        if self.own {
            self.caller.may_read_item(entry.type_id, entry.source)
        } else {
            self.caller.may_read_type(entry.type_id)
        }
    }

    fn selects(&self, entry: &Head<'_>) -> bool {
        self.filter.types.is_empty()
            || self
                .filter
                .types
                .iter()
                .any(|declared| self.rules.matches(declared, entry.type_id))
    }

    fn listed(&self, entry: &Head<'_>) -> bool {
        self.levers.lists(self.rules, entry.type_id, entry.source)
    }

    pub(super) fn render(
        &self,
        entry: &Head<'_>,
        kind: Kind,
        payload: String,
        fingerprint: impl FnOnce() -> Result<String>,
    ) -> Result<Verdict> {
        let bytes = payload.len();
        let judged = self.judged(entry, kind, &payload)?;
        // A payload can be large, and the frame is built beside what was read of it.
        drop(payload);
        Ok(match judged {
            Judged::Shown(mut data) => {
                data.insert("event_fingerprint".into(), fingerprint()?.into());
                match event_text(entry, &Value::Object(data), bytes) {
                    Some(text) => Verdict::Send(text),
                    None => Verdict::Unreadable,
                }
            }
            Judged::Withheld => Verdict::Withhold,
            Judged::Unreadable => Verdict::Unreadable,
        })
    }

    pub fn judged(&self, entry: &Head<'_>, kind: Kind, payload: &str) -> Result<Judged> {
        let Ok(Value::Object(mut body)) = serde_json::from_str(payload) else {
            return Ok(Judged::Unreadable);
        };
        if matches!(kind, Kind::Attention | Kind::CloudLink) {
            let mut data = Map::new();
            data.insert("event_type".into(), entry.event_type.into());
            data.extend(body);
            return Ok(Judged::Shown(data));
        }
        if kind == Kind::Rows {
            return Ok(
                match crate::app::tables::judged_event(self.caller, self.own, body) {
                    Some(body) => {
                        let mut data = Map::new();
                        data.insert("event_type".into(), entry.event_type.into());
                        data.extend(body);
                        Judged::Shown(data)
                    }
                    None => Judged::Unreadable,
                },
            );
        }
        let shown = match kind {
            Kind::Item => self.item(entry, &mut body)?,
            Kind::Edge => self.edge(entry, &mut body),
            Kind::Rows | Kind::Attention | Kind::CloudLink => None,
        };
        Ok(match shown {
            Some(true) => {
                let mut data = Map::new();
                data.insert("event_type".into(), entry.event_type.into());
                data.extend(body);
                Judged::Shown(data)
            }
            Some(false) => Judged::Withheld,
            None => Judged::Unreadable,
        })
    }

    fn edge(&self, entry: &Head<'_>, body: &mut Map<String, Value>) -> Option<bool> {
        let Some(Value::Object(edge)) = body.get_mut("edge") else {
            return None;
        };
        edge.entry("fingerprint").or_insert(Value::Null);
        let edge_type = edge.get("edge_type")?.as_str()?.to_owned();
        body.get("from_type")?.as_str()?;
        let edge_type = edge_type.as_str();
        Some(if self.own {
            self.caller
                .may_read_edge_from(edge_type, entry.type_id, entry.source)
        } else {
            self.caller.may_read_edge(edge_type, entry.type_id)
        })
    }

    fn item(&self, entry: &Head<'_>, body: &mut Map<String, Value>) -> Result<Option<bool>> {
        let Some(Value::Object(item)) = body.get_mut("item") else {
            return Ok(None);
        };
        if !item.get("type").is_some_and(Value::is_string) {
            return Ok(None);
        }
        let with_type = item.remove("trashed_with_type");
        self.named_to_readers(item, "trashed_with", with_type);
        let reason = item
            .get("read_only_reason")
            .and_then(Value::as_str)
            .map(str::to_string);
        let read_only = match self
            .read_only
            .of(entry.source, entry.type_id, reason.as_deref())
        {
            Ok(read_only) => read_only,
            Err(refused) if refused.unread => return Ok(None),
            Err(refused) => return Err(refused),
        };
        item.entry("fingerprint").or_insert(Value::Null);
        *item = before_properties(std::mem::take(item), read_only, self.links);
        let with_type = body.remove("restored_with_type");
        self.named_to_readers(body, "restored_with", with_type);
        if let Some(Value::Object(metadata)) = body.get_mut("metadata")
            && let Some(Value::Object(extensions)) = metadata.get_mut("extensions")
        {
            extensions.retain(|namespace, _| self.caller.may_read_extension(namespace));
        }
        if self.filter.copy {
            body.insert("listed".into(), self.listed(entry).into());
        }
        Ok(Some(true))
    }

    /// A mark names another row, so only a credential that reads that row's type sees its id.
    fn named_to_readers(
        &self,
        object: &mut Map<String, Value>,
        mark: &str,
        with_type: Option<Value>,
    ) {
        let readable = with_type
            .as_ref()
            .and_then(Value::as_str)
            .is_some_and(|type_id| self.caller.may_read_type(type_id));
        if !readable {
            object.remove(mark);
        }
    }
}

fn before_properties(
    mut item: Map<String, Value>,
    read_only: bool,
    links: &Links,
) -> Map<String, Value> {
    let id = item
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let web_url = Value::String(links.web_url(&id));
    let app_url = Value::String(links.app_url(&id));
    let reason = item.remove("read_only_reason").unwrap_or(Value::Null);
    let mut out = Map::new();
    let mut stamped = false;
    for (key, value) in item {
        if key == "web_url" || key == "app_url" {
            continue;
        }
        if key == "properties" {
            out.insert("read_only".into(), read_only.into());
            out.insert("read_only_reason".into(), reason.clone());
            out.insert("web_url".into(), web_url.clone());
            out.insert("app_url".into(), app_url.clone());
            stamped = true;
        }
        out.insert(key, value);
    }
    if !stamped {
        out.insert("read_only".into(), read_only.into());
        out.insert("read_only_reason".into(), reason);
        out.insert("web_url".into(), web_url);
        out.insert("app_url".into(), app_url);
    }
    out
}

const FRAME_ADDS_BYTES: usize = 1024;

fn event_text(entry: &Head<'_>, data: &Value, bytes: usize) -> Option<String> {
    let mut text = Vec::with_capacity(bytes + FRAME_ADDS_BYTES);
    let head = format!("id: {}\nevent: {}\ndata: ", entry.id, entry.event_type);
    text.extend_from_slice(head.as_bytes());
    marfa_rules::number::write(data, &mut text).ok()?;
    text.extend_from_slice(b"\n\n");
    String::from_utf8(text).ok()
}

/// A frame that names where the stream stands and has no `id:`, so a client never resumes from it.
pub(super) fn marker(event_type: &str, fields: Vec<(&str, Value)>) -> Result<String> {
    let mut data = Map::new();
    data.insert("event_type".into(), event_type.into());
    for (name, value) in fields {
        data.insert(name.into(), value);
    }
    let json = marfa_rules::number::to_vec(&Value::Object(data))
        .map_err(|_| Refusal::internal("a stream frame did not print"))?;
    Ok(format!(
        "event: {event_type}\ndata: {}\n\n",
        String::from_utf8_lossy(&json)
    ))
}
