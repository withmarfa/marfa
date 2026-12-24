use std::path::Path;

use super::bases::{self, Bases, Generation, How, Since};
use super::{
    BoundFiles, Catalog, EdgeTypes, Folder, Hold, Names, Result, bytes_of, carries_frontmatter,
    document, line_of, state,
};
use crate::model::Verdict;

const FILES_READ_AGAIN: &str = "folder_files_read_again";

impl Folder {
    pub(super) fn seed_unseeded(&self) -> Result<()> {
        self.seed_records()?;
        self.untake_misread()
    }

    // Once for a store, before the scan passes over files whose stats are unchanged and before a pull writes: a file an earlier build read as another document holds text its item lacks.
    fn untake_misread(&self) -> Result<()> {
        let bound = {
            let conn = self.core.conn()?;
            if crate::store::meta_get(&conn, FILES_READ_AGAIN)?.is_some() {
                return Ok(());
            }
            state::every_bound(&conn)?
        };
        let misread: Vec<state::Bound> = bound
            .into_iter()
            .filter(|bound| self.reads_otherwise(bound))
            .collect();
        let conn = self.core.conn()?;
        let tx = conn.unchecked_transaction()?;
        for bound in misread {
            state::bind(
                &tx,
                &state::Bound {
                    content_hash: state::UNTAKEN.into(),
                    written_hash: None,
                    ..bound
                },
            )?;
        }
        crate::store::meta_set(&tx, FILES_READ_AGAIN, "1")?;
        tx.commit()?;
        Ok(())
    }

    fn reads_otherwise(&self, bound: &state::Bound) -> bool {
        if bound.blob.is_some() || !carries_frontmatter(Path::new(&bound.path)) {
            return false;
        }
        let bytes = match self.read(self.root.join(&bound.path)) {
            Ok(bytes) => bytes,
            Err(error) => return error.kind() != std::io::ErrorKind::NotFound,
        };
        if state::hash(&bytes) != bound.content_hash {
            return false;
        }
        let Ok(text) = std::str::from_utf8(&bytes) else {
            return false;
        };
        let read = document::read(text);
        let held = matches!(bound.held, Some(Hold::Unreadable(_)));
        if read.unreadable.is_some() {
            return !held;
        }
        held || bound
            .presentation
            .as_ref()
            .is_some_and(|recorded| recorded.body() != read.body)
    }

    /// folder-documents/version-record-seeded: gives each binding the store upgraded without a record one, from the binding and the copy alone.
    fn seed_records(&self) -> Result<()> {
        let unseeded = state::records_unseeded(&*self.core.conn()?)?;
        if unseeded.is_empty() {
            return Ok(());
        }
        let (catalog, edge_types) = {
            let conn = self.core.conn()?;
            (crate::catalog::load(&conn)?, EdgeTypes::load(&conn)?)
        };
        for mut record in unseeded {
            let written = state::Bound {
                path: record.written_at().to_string(),
                ..record.bound.clone()
            };
            let bases = self.seeded(&written, &catalog, &edge_types)?;
            let conn = self.core.conn()?;
            if state::records_of(&conn, &record.bound.item_id)?.contains(&record) {
                record.bound.bases = bases;
                record.keep(&conn)?;
            }
            #[cfg(debug_assertions)]
            if crate::fault::fails(|| "folder-seeded-one") {
                return Err(crate::CoreError::StorageFull(
                    "database or disk is full".into(),
                ));
            }
        }
        Ok(())
    }

    fn seeded(
        &self,
        bound: &state::Bound,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
    ) -> Result<Bases> {
        let mut bases = Bases::fresh();
        let document = carries_frontmatter(Path::new(&bound.path));
        let (held, waits) = {
            let conn = self.core.conn()?;
            let held = crate::store::item_by_id(&conn, &bound.item_id)?;
            let waits = match &held {
                Some(held) => crate::store::item_waits(&conn, &held.id)?,
                None => false,
            };
            (held, waits)
        };
        if let Some(held) = &held
            && !waits
        {
            let print = bases::print_at(&*self.core.conn()?, &held.id, held.version)?;
            if let Some(line) =
                self.shown_as_held(bound, held, print.as_deref(), catalog, edge_types)?
            {
                bases.add_written(
                    Generation {
                        bytes: Some(bound.content_hash.clone()),
                        read_back: true,
                        ..Generation::written(held.version, print, line)
                    },
                    Since::Nothing,
                );
            }
        }
        let conn = self.core.conn()?;
        let mut live = false;
        let creates = crate::store::waiting_writes_for_item(&conn, &bound.item_id)?
            .into_iter()
            .filter(|row| row.kind == crate::model::WriteKind::CreateItem && row.verdict.is_none());
        for create in creates {
            live = true;
            bases.add_sent(
                Generation {
                    read_back: true,
                    ..Generation::sent(&create.id, 0, None, false)
                },
                None,
            );
        }
        for queued in &bound.writes.queued {
            let Some(row) = crate::store::queued_write(&conn, &queued.id)? else {
                continue;
            };
            if !matches!(row.verdict, None | Some(Verdict::Blocked)) {
                continue;
            }
            live = true;
            let on = bases.base_of(row.base_version);
            bases.add_sent(
                Generation {
                    read_back: true,
                    ..Generation::sent(
                        &queued.id,
                        row.base_version.unwrap_or(0),
                        queued.line,
                        false,
                    )
                },
                on,
            );
        }
        if !live
            && document
            && let (Some(line), Some(held)) = (bound.edit_line, &held)
            && let Some(print) = receipt_print(&conn, &held.id, held.version)?
            && held.fingerprint().as_deref() == Some(print.as_str())
        {
            bases.add_written(
                Generation {
                    how: How::Answered {
                        write: String::new(),
                        outside: false,
                    },
                    read_back: true,
                    ..Generation::written(held.version, Some(print), Some(line))
                },
                Since::Nothing,
            );
        }
        Ok(bases)
    }

    /// The line a file shows the copy's current item with, where its binding proves it does.
    fn shown_as_held(
        &self,
        bound: &state::Bound,
        held: &crate::model::Item,
        print: Option<&str>,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
    ) -> Result<Option<Option<i64>>> {
        if let Some(blob) = bytes_of(held, catalog) {
            return Ok((bound.blob.as_deref() == Some(blob)).then_some(None));
        }
        let names = Names::load(&*self.core.conn()?, catalog, &BoundFiles)?;
        if !carries_frontmatter(Path::new(&bound.path)) {
            let rendered = self.render(
                held,
                &bound.path,
                None,
                catalog,
                edge_types,
                (&names, None, &bound.lines),
            )?;
            return Ok(rendered
                .text
                .is_ok_and(|text| state::hash(text.as_bytes()) == bound.content_hash)
                .then_some(None));
        }
        let Some(shown) = &bound.presentation else {
            return Ok(None);
        };
        let line = line_of(shown.front());
        let rendered = self.render(
            held,
            &bound.path,
            line,
            catalog,
            edge_types,
            (&names, None, &bound.lines),
        )?;
        let agrees = rendered
            .text
            .as_ref()
            .is_ok_and(|text| shown.agrees(&document::read(text).presentation(), edge_types));
        let Some(line) = line else {
            return Ok(agrees.then_some(None));
        };
        let receipted = line == held.version
            && print.is_some()
            && receipt_print(&*self.core.conn()?, &held.id, held.version)?.as_deref() == print;
        Ok((agrees || receipted).then_some(Some(line)))
    }
}

fn receipt_print(
    conn: &rusqlite::Connection,
    item_id: &str,
    version: i64,
) -> Result<Option<String>> {
    crate::store::restored::receipt_fingerprint(conn, crate::model::Subject::Item, item_id, version)
}
