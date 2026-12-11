use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use arc_swap::ArcSwap;
use rusqlite::{OptionalExtension, Transaction};

use super::store;
use crate::app::access::{Axis, Level, Map, Mapped};
use crate::app::catalog::{Catalog, Snapshot};
use crate::app::clock::Stamp;
use crate::app::keys;
use crate::app::mapping;
use crate::app::refusal::{Refusal, Result};

const UNREAD_KEY: &str = "A connector's key has a stored value that does not read";

static REPORTED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn report_unread(key_id: &str) {
    let first = REPORTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key_id.to_string());
    if first {
        tracing::error!(
            key_id,
            "{UNREAD_KEY}, so it counts toward no type's creatable and reads of its sources' items are refused"
        );
    }
}

#[derive(Clone, Copy)]
enum End {
    Never,
    At(i64),
    Unread,
}

struct Holding {
    end: End,
    declared: HashSet<String>,
    writes: Writes,
}

#[derive(Clone)]
struct Writes {
    map: Map,
    mapped: Option<Mapped>,
}

impl Writes {
    fn type_(&self, type_id: &str) -> bool {
        Axis::Type.level(&self.map, type_id) == Level::Write
            || self
                .mapped
                .as_ref()
                .is_some_and(|mapped| mapped.writes(type_id))
    }
}

struct Registration {
    end: End,
    map: Map,
    declared: HashSet<String>,
}

pub struct Registry {
    generation: i64,
    holdings: HashMap<String, Vec<Holding>>,
    registrations: Vec<Registration>,
}

impl Registry {
    pub fn empty() -> Registry {
        Registry {
            generation: -1,
            holdings: HashMap::new(),
            registrations: Vec::new(),
        }
    }

    fn load(tx: &Transaction<'_>, generation: i64) -> Result<Registry> {
        let mut holdings: HashMap<String, Vec<Holding>> = HashMap::new();
        let mut registrations = Vec::new();
        for (key_id, declared) in store::declared_by_keys(tx)? {
            let key = match keys::unrevoked_by_id(tx, &key_id) {
                Ok(Some(key)) => key,
                Ok(None) => continue,
                Err(refused) if refused.unread => {
                    report_unread(&key_id);
                    for source in keys::reach_of_unrevoked(tx, &key_id)? {
                        holdings.entry(source).or_default().push(Holding {
                            end: End::Unread,
                            declared: HashSet::new(),
                            writes: Writes {
                                map: Map::default(),
                                mapped: None,
                            },
                        });
                    }
                    continue;
                }
                Err(refused) => return Err(refused),
            };
            let map = key.grants.map(Axis::Type);
            let writes = Writes {
                map: map.clone(),
                mapped: mapping::reach(tx, &key.source)?,
            };
            let own: HashSet<String> = declared
                .iter()
                .filter(|name| writes.type_(name))
                .cloned()
                .collect();
            let end = match key.expires_at.as_deref() {
                None => End::Never,
                Some(at) => match Stamp::parsed(at) {
                    Some(at) => End::At(at.ms()),
                    None => {
                        report_unread(&key_id);
                        End::Unread
                    }
                },
            };
            registrations.push(Registration {
                end,
                map: map.clone(),
                declared: declared.iter().cloned().collect(),
            });
            let declared: HashSet<String> = declared
                .into_iter()
                .filter(|name| Axis::Type.level(map, name) == Level::Write)
                .collect();
            let claimed_writes = Writes {
                map: map.clone(),
                mapped: None,
            };
            holdings
                .entry(key.source.clone())
                .or_default()
                .push(Holding {
                    end,
                    declared: own,
                    writes,
                });
            let claimed: HashSet<&String> = key
                .grants
                .sources
                .iter()
                .filter(|source| **source != key.source)
                .collect();
            for source in claimed {
                holdings.entry(source.clone()).or_default().push(Holding {
                    end,
                    declared: declared.clone(),
                    writes: claimed_writes.clone(),
                });
            }
        }
        Ok(Registry {
            generation,
            holdings,
            registrations,
        })
    }
}

fn generation(tx: &Transaction<'_>) -> Result<i64> {
    let held: Option<i64> = tx
        .query_row("SELECT value FROM read_only_generation", [], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(held.unwrap_or(0))
}

#[derive(Clone)]
pub struct ReadOnly {
    registry: Arc<Registry>,
    now: i64,
}

impl ReadOnly {
    /// A bare `*` names no type, so it carries none back; a key that does not read signs nothing in.
    pub fn creatable(&self, type_id: &str) -> bool {
        if marfa_rules::folder::is_hidden(type_id) {
            return false;
        }
        if Catalog::ships(type_id) {
            return true;
        }
        let mut held = false;
        for registration in &self.registry.registrations {
            let live = match registration.end {
                End::Never => true,
                End::At(until) => until > self.now,
                End::Unread => false,
            };
            if !live || Axis::Type.level(&registration.map, type_id) != Level::Write {
                continue;
            }
            if registration.declared.contains(type_id) {
                held = true;
            } else if registration.map.writes_by_name(type_id) {
                return true;
            }
        }
        !held
    }

    pub fn of(&self, source: &str, type_id: &str, read_only_reason: Option<&str>) -> Result<bool> {
        let Some(held) = self.registry.holdings.get(source) else {
            return Ok(false);
        };
        let mut live = Vec::new();
        for holding in held {
            match holding.end {
                End::Unread => {
                    return Err(Refusal::unread(
                        "a key that registered a connector has a stored value that does not read",
                    ));
                }
                End::At(until) if until <= self.now => {}
                End::Never | End::At(_) => live.push(holding),
            }
        }
        let typed = !live.is_empty()
            && live
                .iter()
                .all(|holding| holding.declared.contains(type_id));
        Ok(typed
            || (read_only_reason.is_some()
                && live.iter().any(|holding| holding.writes.type_(type_id))))
    }
}

/// A shared registry read from a newer snapshot is never replaced by an older one.
pub fn current(
    cache: &ArcSwap<Registry>,
    tx: &Transaction<'_>,
    now: &str,
    snapshot: Snapshot,
) -> Result<ReadOnly> {
    let held = cache.load_full();
    let wanted = generation(tx)?;
    let registry = if held.generation == wanted {
        held
    } else {
        let loaded = Arc::new(Registry::load(tx, wanted)?);
        if snapshot == Snapshot::Committed {
            cache.rcu(|shared| {
                if shared.generation < wanted {
                    loaded.clone()
                } else {
                    shared.clone()
                }
            });
        }
        loaded
    };
    Ok(ReadOnly {
        registry,
        now: Stamp::read(now)?.ms(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_767_225_600_000;

    type Held<'a> = (Option<i64>, &'a [&'a str]);

    fn registry(held: &[Held<'_>]) -> ReadOnly {
        let holdings = held
            .iter()
            .map(|(until, declared)| Holding {
                end: until.map_or(End::Never, End::At),
                declared: declared.iter().map(|name| name.to_string()).collect(),
                writes: writing(&["rss.entry", "rss.feed"]),
            })
            .collect();
        ReadOnly {
            registry: Arc::new(Registry {
                generation: 0,
                holdings: HashMap::from([("rss".to_string(), holdings)]),
                registrations: Vec::new(),
            }),
            now: NOW,
        }
    }

    fn writing(types: &[&str]) -> Writes {
        let entries = types
            .iter()
            .map(|name| (name.to_string(), serde_json::Value::from("write")))
            .collect();
        Writes {
            map: Map::from_stored(entries),
            mapped: None,
        }
    }

    #[test]
    fn a_source_nobody_registered_is_never_read_only() {
        assert!(!registry(&[]).of("other", "rss.entry", None).unwrap());
        assert!(!registry(&[]).of("rss", "rss.entry", None).unwrap());
        assert!(
            !registry(&[])
                .of("rss", "rss.entry", Some("Synced"))
                .unwrap()
        );
    }

    #[test]
    fn a_reason_counts_while_a_live_holding_may_write_the_type() {
        let held = registry(&[(None, &[])]);
        // Witness: without a reason the type rule alone answers, and it lists nothing.
        assert!(!held.of("rss", "rss.entry", None).unwrap());
        assert!(held.of("rss", "rss.entry", Some("Synced")).unwrap());
        assert!(!held.of("rss", "core.note", Some("Synced")).unwrap());
        let lapsed = registry(&[(Some(NOW - 1), &[])]);
        assert!(!lapsed.of("rss", "rss.entry", Some("Synced")).unwrap());
        let one_of_two = registry(&[(Some(NOW - 1), &[]), (None, &[])]);
        assert!(one_of_two.of("rss", "rss.entry", Some("Synced")).unwrap());
    }

    #[test]
    fn every_live_holding_must_list_the_type() {
        let both = registry(&[(None, &["rss.entry"]), (None, &["rss.entry", "x"])]);
        assert!(both.of("rss", "rss.entry", None).unwrap());
        let one = registry(&[(None, &["rss.entry"]), (None, &["other"])]);
        assert!(!one.of("rss", "rss.entry", None).unwrap());
    }

    #[test]
    fn an_expired_holding_no_longer_counts() {
        let lapsed = NOW - 86_400_000;
        let beside = registry(&[(Some(lapsed), &[]), (None, &["rss.entry"])]);
        assert!(beside.of("rss", "rss.entry", None).unwrap());
        let alone = registry(&[(Some(lapsed), &["rss.entry"])]);
        assert!(!alone.of("rss", "rss.entry", None).unwrap());
    }

    #[test]
    fn a_registration_whose_key_end_does_not_read_leaves_its_type_creatable() {
        let writing = |end| {
            let mut held = registry(&[]);
            Arc::get_mut(&mut held.registry)
                .unwrap()
                .registrations
                .push(Registration {
                    end,
                    map: Map::everything(),
                    declared: HashSet::from(["rss.entry".to_string()]),
                });
            held
        };
        assert!(!writing(End::Never).creatable("rss.entry"));
        assert!(writing(End::Unread).creatable("rss.entry"));
    }

    #[test]
    fn a_key_row_that_does_not_read_is_reported_once_and_leaves_its_type_creatable() {
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        db.execute_batch(
            "INSERT INTO api_keys (id, hash, label, source, permissions, type_permissions, \
             edge_permissions, extension_permissions, metadata_permissions, \
             profile_permissions, created_at) VALUES ('damaged', 'h', 'feeds', 'feeds', '[]', \
             '{\"user.entry\":\"write\"}', '{}', '{}', '{}', '{}', '2026-01-01T00:00:00.000Z');
             INSERT INTO connectors (id, key_id, source, name, read_only_types, registered_at, \
             updated_at) VALUES ('c', 'damaged', 'feeds', 'feeds', '[\"user.entry\"]', \
             '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z');",
        )
        .unwrap();
        let capture = crate::log::Capture::start();
        let mut creatable = || {
            let tx = db.transaction().unwrap();
            ReadOnly {
                registry: Arc::new(Registry::load(&tx, 1).unwrap()),
                now: NOW,
            }
            .creatable("user.entry")
        };
        // Witness: the row reads, and its registration holds the type.
        assert!(!creatable());
        db.execute("UPDATE api_keys SET expires_at = 'soon'", [])
            .unwrap();
        let mut creatable = || {
            let tx = db.transaction().unwrap();
            ReadOnly {
                registry: Arc::new(Registry::load(&tx, 2).unwrap()),
                now: NOW,
            }
            .creatable("user.entry")
        };
        assert!(creatable());
        assert!(creatable());
        let log = capture.log();
        assert_eq!(log.matches(UNREAD_KEY).count(), 1, "{log}");
        assert!(log.contains("damaged"), "{log}");
    }

    #[test]
    fn a_holding_whose_end_does_not_read_refuses_its_source_alone() {
        let mut beside = registry(&[(None, &["rss.entry"])]);
        Arc::get_mut(&mut beside.registry)
            .unwrap()
            .holdings
            .get_mut("rss")
            .unwrap()
            .push(Holding {
                end: End::Unread,
                declared: HashSet::new(),
                writes: writing(&[]),
            });
        assert!(beside.of("rss", "rss.entry", None).is_err());
        assert!(!beside.of("other", "rss.entry", None).unwrap());
    }
}
