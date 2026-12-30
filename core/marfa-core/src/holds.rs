use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::Connection;
use serde_json::{Map, Value};

use crate::files::unpin_held;
use crate::model::Edge;
use crate::streams::Mover;
use crate::wire::{WireEdge, WireItemWithMetadata};
use crate::{
    Core, CoreError, FillReport, Handle, HeldTables, NEVER_STOPPED, QueuedWrite, Result, RowsAsked,
    TableHold, WriteKind, busy, drain, http, hydrate, reach, row_writes, store, tables,
};

impl Core {
    /// Answers whether it was pinned already. Refused where neither the server nor the copy holds `id`, and `NotFound` with `trashed` where the server holds it in the bin.
    pub fn pin(&self, id: &str) -> Result<bool> {
        self.lock.refuse_unless_writer()?;
        let http = self.http()?;
        let _late = self.late_edges()?;
        let (added, context, drawn) = {
            let conn = self.conn()?;
            store::refuse_unless_hydrated(&conn)?;
            let added = store::pin(&conn, id)?;
            let drawn = store::edges_from(&conn, id)?;
            (added, reach::Context::capture(&conn)?, drawn)
        };
        let mut trashed = false;
        let mut gone = None;
        let own_create = |conn: &Connection| -> Result<bool> {
            Ok(store::waiting_writes_for_item(conn, id)?
                .iter()
                .any(|row| row.kind == WriteKind::CreateItem)
                && store::item_held(conn, id)?)
        };
        let held = hydrate::read_with_edges_answered(&context.http(http), id).and_then(|read| {
            let (read, answer) = match read {
                crate::http::ByIdRead::Row(read) => (Some(read), None),
                crate::http::ByIdRead::Absent(answer) => (None, answer),
            };
            gone = answer;
            // A read by id answers a row in the bin as one that is gone, and
            // the slice may hold such a row.
            if read.is_none() && !own_create(&*self.conn()?)? {
                trashed = context.http(http).trashed_item(id)?.is_some();
            }
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            context.check(&tx)?;
            let held = match &read {
                Some((row, edges)) => {
                    hold_pinned(&tx, &crate::catalog::load(&tx)?, row, edges)?;
                    true
                }
                None if own_create(&tx)? => true,
                None => {
                    if !trashed {
                        store::evict_item(&tx, id, &store::whole_edge_types(&tx)?)?;
                    }
                    false
                }
            };
            tx.commit()?;
            Ok(held)
        });
        if !matches!(held, Ok(true)) && added {
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            if context.check(&tx).is_ok() {
                unpin_unfilled(&tx, id, &drawn)?;
                tx.commit()?;
            }
        }
        match held.map_err(|error| context.failed(self, error).unwrap_or_else(|error| error))? {
            true => Ok(!added),
            false if trashed => Err(CoreError::NotFound {
                server: gone,
                code: "trashed".into(),
                message: format!("{id} is in the bin; restore it to pin it"),
            }),
            false => Err(CoreError::NotFound {
                server: gone,
                code: "not_found".into(),
                message: format!("the server holds no item {id} to pin"),
            }),
        }
    }

    /// A row the server holds none of, or leaves out as the key may not read it, is `Ok(false)` and stays unpinned. A failure of one page is its ids' own and a later page is still read, unless it would end a pass (`pin_pass_ends`): the rest are answered with that error, unread. A row the copy holds is the caller's to filter out, since a read by id answers a row in the bin as gone.
    pub(crate) fn pin_many(&self, ids: &[String]) -> Vec<(String, Result<bool>)> {
        debug_assert!(
            self.conn().is_ok_and(|conn| {
                ids.iter()
                    .all(|id| !store::item_held(&conn, id).unwrap_or(false))
            }),
            "pin_many is for rows the copy does not hold"
        );
        let mut answered = Vec::with_capacity(ids.len());
        let mut ended: Option<CoreError> = None;
        for page in ids.chunks(http::BULK_GET_LIMIT) {
            let read = match &ended {
                Some(error) => Err(error.clone()),
                None => self.pin_page(page),
            };
            match read {
                Ok(held) => answered.extend(page.iter().cloned().zip(held.into_iter().map(Ok))),
                Err(error) => {
                    if ended.is_none() && pin_pass_ends(&error) {
                        ended = Some(error.clone());
                    }
                    answered.extend(page.iter().map(|id| (id.clone(), Err(error.clone()))));
                }
            }
        }
        answered
    }

    pub(crate) fn pin_page(&self, ids: &[String]) -> Result<Vec<bool>> {
        self.lock.refuse_unless_writer()?;
        let http = self.http()?;
        let _late = self.late_edges()?;
        let (added, context, drawn) = {
            let mut conn = self.conn()?;
            store::refuse_unless_hydrated(&conn)?;
            let tx = conn.transaction()?;
            let mut added = Vec::with_capacity(ids.len());
            let mut drawn = Vec::with_capacity(ids.len());
            for id in ids {
                added.push(store::pin(&tx, id)?);
                drawn.push(store::edges_from(&tx, id)?);
            }
            let context = reach::Context::capture(&tx)?;
            tx.commit()?;
            (added, context, drawn)
        };
        let read = (|| -> Result<Vec<bool>> {
            let http = context.http(http);
            let rows = http.items_by_id(ids)?;
            let mut whole = std::collections::HashMap::new();
            for row in rows {
                let mut edges = Vec::new();
                for (edge_type, block) in row.item.edges.iter().flatten() {
                    edges.extend(block.data.iter().cloned());
                    edges.extend(hydrate::fetch_overflow(
                        &http,
                        &NEVER_STOPPED,
                        &row.item.id,
                        edge_type,
                        block,
                    )?);
                }
                whole.insert(row.item.id.clone(), (row, edges));
            }
            let mut conn = self.conn()?;
            let tx = conn.transaction()?;
            context.check(&tx)?;
            let catalog = crate::catalog::load(&tx)?;
            let mut held = Vec::with_capacity(ids.len());
            for id in ids {
                held.push(match whole.get(id) {
                    Some((row, edges)) => {
                        hold_pinned(&tx, &catalog, row, edges)?;
                        true
                    }
                    None => false,
                });
            }
            tx.commit()?;
            Ok(held)
        })();
        let mut unpin_failed: Option<CoreError> = None;
        {
            let conn = self.conn()?;
            if context.check(&conn).is_ok() {
                for (at, id) in ids.iter().enumerate() {
                    if added[at]
                        && !matches!(&read, Ok(held) if held[at])
                        && let Err(error) = unpin_unfilled(&conn, id, &drawn[at])
                    {
                        unpin_failed.get_or_insert(error);
                    }
                }
            }
        }
        match read {
            Ok(held) => match unpin_failed {
                Some(error) => Err(error),
                None => Ok(held),
            },
            Err(error) => Err(context.failed(self, error).unwrap_or_else(|error| error)),
        }
    }

    /// A row the slice does not take leaves the copy, unless writes to it still wait. Answers whether it was pinned.
    pub fn unpin(&self, id: &str) -> Result<bool> {
        self.lock.refuse_unless_writer()?;
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let pinned = unpin_held(&tx, id)?;
        tx.commit()?;
        Ok(pinned)
    }

    /// Holds the table and fills it. Where another call holds the stream, or the copy is not hydrated, the fill is left owed and never waits.
    pub fn hold_table(&self, type_id: &str, table: &str) -> Result<TableHold> {
        self.hold_table_until(type_id, table, &NEVER_STOPPED)
    }

    pub fn hold_table_until(
        &self,
        type_id: &str,
        table: &str,
        stop: &AtomicBool,
    ) -> Result<TableHold> {
        self.lock.refuse_unless_writer()?;
        let was_held = busy::retrying(&self.conn, stop, || {
            tables::choose(&mut *self.conn()?, type_id, table)
        })?;
        let fill = match self.try_claim_stream(Mover::Fill) {
            Ok(_streaming) if store::hydration_complete(&*self.conn()?)? => {
                #[cfg(debug_assertions)]
                {
                    crate::fault::hold(|| "table-fill-claimed");
                    if crate::fault::fails(|| "table-fill-panics") {
                        panic!("the table fill was made to panic");
                    }
                }
                let context = reach::Context::capture(&*self.conn()?)?;
                Some(tables::fill(self, &context, stop)?)
            }
            _ => {
                self.tables_owed.store(true, Ordering::SeqCst);
                None
            }
        };
        Ok(TableHold {
            type_id: type_id.into(),
            table: table.into(),
            was_held,
            fill,
        })
    }

    /// Releases a choice, retaining tables held by other choices. Answers whether it was held.
    pub fn let_go_table(&self, type_id: &str, table: &str) -> Result<bool> {
        self.lock.refuse_unless_writer()?;
        busy::retrying(&self.conn, &NEVER_STOPPED, || {
            tables::let_go(&mut *self.conn()?, type_id, table)
        })
    }

    pub fn held_tables(&self) -> Result<HeldTables> {
        tables::held(&*self.conn()?)
    }

    /// Where another call holds the stream it answers `None` and leaves the tables owed.
    pub fn fill_tables(&self, stop: &AtomicBool) -> Result<Option<FillReport>> {
        self.lock.refuse_unless_writer()?;
        let Ok(_streaming) = self.try_claim_stream(Mover::Fill) else {
            self.tables_owed.store(true, Ordering::SeqCst);
            return Ok(None);
        };
        #[cfg(debug_assertions)]
        crate::fault::hold(|| "table-fill-claimed");
        let context = reach::Context::capture(&*self.conn()?)?;
        tables::fill(self, &context, stop).map(Some)
    }

    pub fn table_rows(&self, item: &str, table: &str, asked: &RowsAsked) -> Result<Value> {
        tables::rows(self, item, table, asked)
    }

    pub fn table_row(
        &self,
        item: &str,
        table: &str,
        row: &str,
        columns: Option<&[String]>,
    ) -> Result<Value> {
        tables::row(self, item, table, row, columns)
    }

    pub fn table_totals(&self, item: &str, table: &str, filter: Option<&str>) -> Result<Value> {
        tables::totals(self, item, table, filter)
    }

    pub fn table_groups(
        &self,
        item: &str,
        table: &str,
        body: &Map<String, Value>,
    ) -> Result<Value> {
        tables::groups(self, item, table, body)
    }

    pub fn write_rows(&self, item: &str, table: &str, operations: &[Value]) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        row_writes::write(&mut *self.conn()?, item, table, operations)
    }

    /// Changes no held row until its `rows.changed` arrives.
    pub fn undo_rows(&self, item: &str, table: &str, batch: &str) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        row_writes::undo(&mut *self.conn()?, item, table, batch)
    }

    pub(crate) fn lay_rows(&self) -> Result<()> {
        if self.lock.handle() == Handle::Reader {
            return Ok(());
        }
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        row_writes::flush(&tx)?;
        tx.commit()?;
        Ok(())
    }
}

// The events taken while the pin was read can have brought the item, and edges from it.
fn unpin_unfilled(conn: &Connection, id: &str, drawn: &[Edge]) -> Result<()> {
    unpin_held(conn, id)?;
    for edge in store::edges_from(conn, id)? {
        if !drawn.iter().any(|before| before.id == edge.id) {
            store::let_go_of_untaken_edge(conn, &edge.id)?;
        }
    }
    Ok(())
}

fn hold_pinned(
    conn: &Connection,
    catalog: &marfa_rules::catalog::Catalog,
    row: &WireItemWithMetadata,
    edges: &[WireEdge],
) -> Result<()> {
    hydrate::hold_row(conn, catalog, row, &[])?;
    for edge in edges {
        store::take_late_edge(conn, edge)?;
    }
    Ok(())
}

/// Whether a failed page of `pin_many` would fail every page after it. A
/// server's 5xx fails only its own page, so later pages are still read.
pub(crate) fn pin_pass_ends(error: &CoreError) -> bool {
    match error {
        CoreError::RenewalFailed(cause) | CoreError::RenewalUnsure { cause, .. } => {
            pin_pass_ends(cause)
        }
        CoreError::Server { status, .. } if (500..=599).contains(status) => false,
        _ => {
            drain::ends_the_drain(error)
                || matches!(error, CoreError::Canceled | CoreError::NoServer)
                || error.is_environmental()
        }
    }
}
