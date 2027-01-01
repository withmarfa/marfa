use rusqlite::{Connection, TransactionBehavior};

use super::schema::{self, Differences};
use crate::failure::Failure;
use crate::settings::sealed::Sealer;

#[derive(Debug)]
pub struct Migration {
    pub version: u32,
    pub sql: &'static str,
    /// A query that returns true when an unfinished file already has this migration's changes.
    pub done: Option<&'static str>,
    // Run after `sql`, in its transaction, for what SQL cannot compute.
    pub fill: Option<fn(&Connection, &Sealer) -> rusqlite::Result<()>>,
    // An upgrade that applies it ends with a `VACUUM`, so no free page keeps what it replaced.
    pub vacuum: bool,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("migrations/0001_baseline.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 2,
        sql: include_str!("migrations/0002_consent_login_after.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('oauth_consents') \
             WHERE name = 'login_after')",
        ),
        fill: None,
        vacuum: false,
    },
    // Removing a key twice changes nothing, so no `done` check.
    Migration {
        version: 3,
        sql: include_str!("migrations/0003_remove_compatible_with.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 4,
        sql: include_str!("migrations/0004_plugins.sql"),
        done: Some("SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'plugins')"),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 5,
        sql: include_str!("migrations/0005_app_vendors.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('api_keys') \
             WHERE name = 'made_by_client')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 6,
        sql: include_str!("migrations/0006_connector_hosts.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('api_keys') \
             WHERE name = 'made_by_host')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 7,
        sql: include_str!("migrations/0007_connector_settings.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'plugin_connector_settings')",
        ),
        fill: None,
        vacuum: false,
    },
    // Every statement names IF NOT EXISTS, so running it twice changes nothing.
    Migration {
        version: 8,
        sql: include_str!("migrations/0008_connector_mappings.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 9,
        sql: include_str!("migrations/0009_cloud_link.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 10,
        sql: include_str!("migrations/0010_connector_sign_ins.sql"),
        done: Some("SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'connector_sign_ins')"),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 11,
        sql: include_str!("migrations/0011_connector_control.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('plugin_connectors') \
             WHERE name = 'paused')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 12,
        sql: include_str!("migrations/0012_cloud_link_origin_port.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('cloud_link') \
             WHERE name IN ('origin_port', 'origin_socket'))",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 13,
        sql: include_str!("migrations/0013_connector_former_targets.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 14,
        sql: include_str!("migrations/0014_device_code_checked.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('oauth_device_codes') \
             WHERE name = 'checked_by')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 15,
        sql: include_str!("migrations/0015_webhook_backlog.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('webhooks') \
             WHERE name = 'failing_since')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 16,
        sql: include_str!("migrations/0016_table_row_keys.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 17,
        sql: include_str!("migrations/0017_item_state_writer.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('items') \
             WHERE name = 'state_writer_kind')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 18,
        sql: include_str!("migrations/0018_blob_holders.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 19,
        sql: include_str!("migrations/0019_webhook_version.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('webhooks') \
             WHERE name = 'version')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 20,
        sql: include_str!("migrations/0020_connector_sandbox.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('plugin_connectors') \
             WHERE name = 'sandbox_start_sequence')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 21,
        sql: include_str!("migrations/0021_cloud_link_origin_socket.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('cloud_link') WHERE name = 'origin_socket')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 22,
        sql: include_str!("migrations/0022_backup_lost.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('backup_state') WHERE name = 'lost')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 23,
        sql: include_str!("migrations/0023_archived_copies.sql"),
        done: Some("SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'archived_manifests')"),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 24,
        sql: include_str!("migrations/0024_connector_sign_in_refused.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'connector_sign_in_refusals')",
        ),
        fill: None,
        vacuum: false,
    },
    // Every statement names IF NOT EXISTS, so running it twice changes nothing.
    Migration {
        version: 25,
        sql: include_str!("migrations/0025_table_rows_recording.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    // Every statement names IF NOT EXISTS, and the fill replaces what it already wrote.
    Migration {
        version: 26,
        sql: include_str!("migrations/0026_placement_names.sql"),
        done: None,
        fill: Some(crate::app::edges::fill_placement_names),
        vacuum: false,
    },
    Migration {
        version: 27,
        sql: include_str!("migrations/0027_app_vendor_identity.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('app_vendors') \
             WHERE name = 'software_id')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 28,
        sql: include_str!("migrations/0028_row_versions.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('table_rows') WHERE name = 'version')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 29,
        sql: include_str!("migrations/0029_connector_interval.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('plugin_connectors') \
             WHERE name = 'run_every_minutes')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 30,
        sql: include_str!("migrations/0030_item_fingerprints.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('items') WHERE name = 'fingerprint')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 31,
        sql: include_str!("migrations/0031_snapshot_fingerprints.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('item_versions') \
             WHERE name = 'fingerprint')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 32,
        sql: include_str!("migrations/0032_edge_fingerprints.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('edges') WHERE name = 'fingerprint')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 33,
        sql: include_str!("migrations/0033_row_fingerprints.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('table_rows') \
             WHERE name = 'fingerprint')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 34,
        sql: include_str!("migrations/0034_asked_copies.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 35,
        sql: include_str!("migrations/0035_transfers.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 36,
        sql: include_str!("migrations/0036_webhook_chains.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('webhooks') WHERE name = 'chain_id')",
        ),
        fill: Some(crate::app::webhooks::fill_held),
        vacuum: false,
    },
    Migration {
        version: 37,
        sql: include_str!("migrations/0037_transfers_rowid.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'transfers' \
             AND sql NOT LIKE '%WITHOUT ROWID%')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 38,
        sql: include_str!("migrations/0038_inbound_held.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('inbound_deliveries') \
             WHERE name = 'signature')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 39,
        sql: include_str!("migrations/0039_item_source_writers.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('items') \
             WHERE name = 'only_source_wrote')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 40,
        sql: include_str!("migrations/0040_item_read_only_reason.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('items') \
             WHERE name = 'read_only_reason')",
        ),
        fill: None,
        vacuum: false,
    },
    // Clearing the flag twice changes nothing, so no `done` check.
    Migration {
        version: 41,
        sql: include_str!("migrations/0041_item_source_state_writers.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 42,
        sql: include_str!("migrations/0042_webhook_secrets_sealed.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('webhooks') \
             WHERE name = 'secret_tail')",
        ),
        fill: Some(crate::app::webhooks::fill_sealed),
        vacuum: true,
    },
    // Every statement names IF NOT EXISTS or OR IGNORE, so running it twice changes nothing.
    Migration {
        version: 43,
        sql: include_str!("migrations/0043_item_addresses.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    // Every statement names IF NOT EXISTS, so running it twice changes nothing.
    Migration {
        version: 44,
        sql: include_str!("migrations/0044_blob_damaged_kept.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 45,
        sql: include_str!("migrations/0045_webhook_delivery_fingerprints.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('webhook_deliveries') \
             WHERE name = 'event_fingerprint')",
        ),
        fill: Some(crate::app::webhooks::fill_fingerprints),
        vacuum: false,
    },
    Migration {
        version: 46,
        sql: include_str!("migrations/0046_item_retained_from.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('items') \
             WHERE name = 'retained_from')",
        ),
        fill: None,
        vacuum: false,
    },
    // Its one statement names IF NOT EXISTS, so running it twice changes nothing.
    Migration {
        version: 47,
        sql: include_str!("migrations/0047_cleared_settings.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 48,
        sql: include_str!("migrations/0048_job_scopes_and_key_handles.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('bulk_jobs') WHERE name = 'held_scopes')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 49,
        sql: include_str!("migrations/0049_edge_type_plugins.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('edge_types') WHERE name = 'plugin_name')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 50,
        sql: include_str!("migrations/0050_one_registration_per_source.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('plugin_connectors') \
             WHERE name = 'expected_from')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 51,
        sql: include_str!("migrations/0051_purged_links.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('connector_agreements') \
             WHERE name = 'link')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 52,
        sql: include_str!("migrations/0052_type_moves.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    // Renaming a key twice changes nothing, so no `done` check.
    Migration {
        version: 53,
        sql: include_str!("migrations/0053_file_fetch_settings.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 54,
        sql: include_str!("migrations/0054_connector_state_restored.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('connector_states') \
             WHERE name = 'restored_event_id')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 55,
        sql: include_str!("migrations/0055_transfer_progress.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 56,
        sql: include_str!("migrations/0056_unread_copies.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('blob_copies') \
             WHERE name = 'unread_at')",
        ),
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 57,
        sql: include_str!("migrations/0057_backup_connector_changes.sql"),
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 58,
        sql: include_str!("migrations/0058_archived_before_trash.sql"),
        done: Some(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('items') \
             WHERE name = 'archived_before_trash')",
        ),
        fill: None,
        vacuum: false,
    },
];

const WAY_FORWARD: &str = "Export with the build that wrote the file, start on a fresh file and \
                           restore the archive there. A restore reads archive versions from 1 \
                           through its own. It refuses an archive at a later version, and one \
                           whose manifest.json names no format or another format, as every \
                           release before 0.0.72 wrote, and says which build or format it \
                           found. Within a version, a restore skips a field or a kind of line \
                           it does not know, and names each kind it skips.";

#[derive(Debug, PartialEq, Eq)]
pub enum Standing {
    Current,
    Unfinished,
    Behind(u32),
}

#[cfg(test)]
pub fn make_all(conn: &Connection) -> rusqlite::Result<()> {
    MIGRATIONS
        .iter()
        .try_for_each(|migration| conn.execute_batch(migration.sql))
}

pub(super) fn latest(migrations: &[Migration]) -> u32 {
    migrations.last().map_or(0, |migration| migration.version)
}

fn failed(label: &str, error: rusqlite::Error) -> Failure {
    match error.sqlite_error_code() {
        Some(rusqlite::ErrorCode::NotADatabase) => {
            Failure::start(format!("{label} is not a database"))
        }
        _ => Failure::start(format!("{label} could not be read: {error}")),
    }
}

fn not_this_builds(label: &str, found: &str) -> Failure {
    Failure::database(format!(
        "{label} is not this build's: {found}. {WAY_FORWARD}"
    ))
}

pub fn judge(
    conn: &Connection,
    migrations: &[Migration],
    label: &str,
) -> Result<Standing, Failure> {
    let read = |error| failed(label, error);
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(read)?;
    let newest = latest(migrations);
    if version > newest {
        return Err(Failure::database(format!(
            "{label} is at schema version {version}, which a newer build wrote; this build \
             reads schema version {newest}."
        )));
    }
    if version > 0 && version < newest {
        let count = migrations
            .iter()
            .take_while(|migration| migration.version <= version)
            .count();
        let earlier = migrations.get(..count).unwrap_or_default();
        if earlier.last().map(|migration| migration.version) != Some(version) {
            return Err(not_this_builds(
                label,
                &format!("this build has no schema version {version}"),
            ));
        }
        let declared = schema::declared(earlier).map_err(read)?;
        let differences = schema::compare(conn, &declared).map_err(read)?;
        if !differences.found.is_empty() || !differences.missing_tables.is_empty() {
            let mut found = differences.found;
            found.extend(
                differences
                    .missing_tables
                    .iter()
                    .map(|missing| format!("the file lacks the {missing} table")),
            );
            return Err(not_this_builds(label, &found.join("; ")));
        }
        return Ok(Standing::Behind(version));
    }
    let declared = schema::declared(migrations).map_err(read)?;
    let differences = schema::compare(conn, &declared).map_err(read)?;
    judge_differences(conn, differences, version == newest, label)
}

pub fn holds_rows(conn: &Connection) -> rusqlite::Result<bool> {
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' \
             AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for table in tables {
        if !schema::is_shadow(conn, &table)? && schema::holds_rows(conn, &table)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn judge_differences(
    conn: &Connection,
    differences: Differences,
    stamped: bool,
    label: &str,
) -> Result<Standing, Failure> {
    let Differences {
        missing_tables,
        found,
        present_tables,
    } = differences;
    if !found.is_empty() {
        return Err(not_this_builds(label, &found.join("; ")));
    }
    if missing_tables.is_empty() {
        return Ok(if stamped {
            Standing::Current
        } else {
            Standing::Unfinished
        });
    }
    let failed = |error| failed(label, error);
    for table in &present_tables {
        if schema::is_shadow(conn, table).map_err(failed)? {
            continue;
        }
        if schema::holds_rows(conn, table).map_err(failed)? {
            let lacks = missing_tables
                .iter()
                .map(|missing| format!("the file lacks the {missing} table"))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(not_this_builds(label, &lacks));
        }
    }
    Ok(Standing::Unfinished)
}

#[derive(Debug)]
pub enum Unapplied {
    Failed(rusqlite::Error),
    /// Nothing was committed: each child table, its parent and its rows with no parent row.
    Dangling(Vec<(String, String, i64)>),
    KeysUnchanged {
        on: bool,
    },
    /// The migrations committed, and foreign keys did not come back on.
    Committed(Box<Unapplied>),
    /// `COMMIT` failed, which does not prove the log did not take the transaction.
    CommitFailed(rusqlite::Error),
}

impl From<rusqlite::Error> for Unapplied {
    fn from(error: rusqlite::Error) -> Unapplied {
        Unapplied::Failed(error)
    }
}

impl Unapplied {
    fn why(&self) -> String {
        match self {
            Unapplied::Failed(error) => error.to_string(),
            Unapplied::Dangling(tables) => format!(
                "it would leave rows that refer to rows that are not there ({})",
                tables
                    .iter()
                    .map(|(table, parent, rows)| format!("{rows} in {table}, to {parent}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
            Unapplied::KeysUnchanged { on } => format!(
                "SQLite did not turn its foreign key checks {}",
                if *on { "on" } else { "off" }
            ),
            Unapplied::Committed(cause) => cause.why(),
            Unapplied::CommitFailed(error) => error.to_string(),
        }
    }

    pub fn failure(&self, label: &str, from: Option<u32>, migrations: &[Migration]) -> Failure {
        let to = latest(migrations);
        let why = self.why();
        let message = match (self, from) {
            (Unapplied::Committed(_), Some(from)) => format!(
                "{label} was upgraded from schema version {from} to {to}, but then {why}. \
                 Start the server again."
            ),
            (Unapplied::Committed(_), None) => format!(
                "{label} was made at schema version {to}, but then {why}. Start the server again."
            ),
            (Unapplied::CommitFailed(_), Some(from)) => format!(
                "{label} may have been upgraded from schema version {from} to {to}: the upgrade \
                 did not commit cleanly ({why}), and SQLite may still have written it. Start the \
                 server again, which reads the version the file holds."
            ),
            (Unapplied::CommitFailed(_), None) => format!(
                "{label} may have been made at schema version {to}: its tables did not commit \
                 cleanly ({why}). Start the server again."
            ),
            (_, Some(from)) => format!(
                "{label} was not upgraded from schema version {from} to {to}, because {why}. \
                 Nothing was changed."
            ),
            (_, None) => format!("{label} could not be made at schema version {to}: {why}"),
        };
        // Starting again meets the same rows.
        if matches!(self, Unapplied::Dangling(_)) {
            Failure::database(message)
        } else {
            Failure::start(message)
        }
    }
}

pub fn vacuums(migrations: &[Migration], from: u32) -> bool {
    migrations
        .iter()
        .any(|migration| migration.version > from && migration.vacuum)
}

pub fn upgrade(
    conn: &mut Connection,
    migrations: &[Migration],
    from: u32,
    sealer: &Sealer,
) -> Result<(), Unapplied> {
    let steps = migrations
        .iter()
        .filter(|migration| migration.version > from);
    let vacuum = vacuums(migrations, from);
    apply(conn, steps, latest(migrations), false, vacuum, sealer)
}

pub fn complete(
    conn: &mut Connection,
    migrations: &[Migration],
    sealer: &Sealer,
) -> Result<(), Unapplied> {
    apply(
        conn,
        migrations.iter(),
        latest(migrations),
        true,
        false,
        sealer,
    )
}

/// Foreign keys are off outside the transaction, so dropping a rebuilt table neither cascades
/// nor fails.
fn apply<'a>(
    conn: &mut Connection,
    steps: impl Iterator<Item = &'a Migration>,
    version: u32,
    skip_done: bool,
    vacuum: bool,
    sealer: &Sealer,
) -> Result<(), Unapplied> {
    set_foreign_keys(conn, false)?;
    let applied = in_one_transaction(conn, steps, version, skip_done, vacuum, sealer);
    let restored = set_foreign_keys(conn, true);
    applied?;
    restored.map_err(|cause| Unapplied::Committed(Box::new(cause)))
}

fn in_one_transaction<'a>(
    conn: &mut Connection,
    steps: impl Iterator<Item = &'a Migration>,
    version: u32,
    skip_done: bool,
    vacuum: bool,
    sealer: &Sealer,
) -> Result<(), Unapplied> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for migration in steps {
        if let (true, Some(done)) = (skip_done, migration.done)
            && tx.query_row(done, [], |row| row.get::<_, bool>(0))?
        {
            continue;
        }
        tx.execute_batch(migration.sql)?;
        if let Some(fill) = migration.fill {
            fill(&tx, sealer)?;
        }
    }
    let dangling: Vec<(String, String, i64)> = tx
        .prepare(
            "SELECT \"table\", parent, count(*) FROM pragma_foreign_key_check \
             GROUP BY \"table\", parent ORDER BY \"table\", parent",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if !dangling.is_empty() {
        return Err(Unapplied::Dangling(dangling));
    }
    if vacuum {
        crate::app::instance::owe_vacuum(&tx)?;
    }
    tx.pragma_update(None, "user_version", version)?;
    tx.commit().map_err(Unapplied::CommitFailed)
}

/// SQLite ignores the setting inside a transaction without a word, so it is read back.
fn set_foreign_keys(conn: &Connection, on: bool) -> Result<(), Unapplied> {
    conn.pragma_update(None, "foreign_keys", on)?;
    let now: bool = conn.pragma_query_value(None, "foreign_keys", |row| row.get(0))?;
    if now == on {
        Ok(())
    } else {
        Err(Unapplied::KeysUnchanged { on })
    }
}
