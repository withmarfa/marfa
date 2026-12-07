use crate::Result;
use crate::error::CoreError;
use crate::model::{Draft, EdgeDraft, WriteKind};
use crate::store;
use marfa_rules::catalog::Catalog;

pub(crate) fn lay_queue_over(
    conn: &rusqlite::Connection,
    catalog: &Catalog,
    whole: &[String],
    credential: Option<&str>,
) -> Result<()> {
    let waiting = store::current_waiting_writes(conn, &store::waiting_writes(conn)?)?;
    let mut items: Vec<&str> = Vec::new();
    let mut edges: Vec<&str> = Vec::new();
    for row in &waiting {
        match row.kind {
            WriteKind::CreateItem => {
                let draft = Draft::from_payload(&store::payload_of(conn, &row.id)?)?;
                let Some(id) = row.item_id.clone() else {
                    return Err(CoreError::Store(format!(
                        "the queued create {} names no item, so its row cannot be held",
                        row.id
                    )));
                };
                if !store::item_held(conn, &id)? {
                    let mut wire = draft.wire(&id);
                    if draft.tier.is_none()
                        && let Some(source_id) = &draft.source_id
                    {
                        let held =
                            match store::source_of(conn, draft.source.as_deref(), credential)? {
                                Some(source) => store::item_under_key(conn, &source, source_id)?,
                                None => None,
                            };
                        if let Some(held) = held {
                            wire.tier = held.tier.map(|tier| tier.as_str().into());
                        } else if let Some(tier) = store::chosen_tier(conn, &row.id)? {
                            wire.tier = Some(tier.as_str().into());
                        }
                    }
                    if draft.occurred_at.is_none() {
                        wire.occurred_at.clone_from(&row.queued_at);
                        wire.created_at.clone_from(&row.queued_at);
                        wire.updated_at.clone_from(&row.queued_at);
                        wire.last_activity_at.clone_from(&row.queued_at);
                    }
                    store::upsert_item(conn, &wire, Some(&[]), &catalog.indexing(&draft.r#type))?;
                    for edge in draft.projected_edges(&id, &row.queued_at) {
                        store::upsert_edge(conn, &edge)?;
                    }
                }
            }
            WriteKind::CreateEdge => {
                let (id, draft) = EdgeDraft::from_payload(&store::payload_of(conn, &row.id)?)?;
                if store::edge_ends(conn, &id)?.is_none()
                    && store::takes_edge(conn, &draft.from_id, &draft.edge_type, whole)?
                {
                    let mut wire = draft.wire(&id);
                    wire.created_at.clone_from(&row.queued_at);
                    wire.updated_at.clone_from(&row.queued_at);
                    store::upsert_edge(conn, &wire)?;
                }
            }
            _ => {}
        }
        if let Some(id) = row.edge_id.as_deref() {
            if !edges.contains(&id) {
                edges.push(id);
            }
        } else if let Some(id) = row.item_id.as_deref()
            && !items.contains(&id)
        {
            items.push(id);
        }
    }
    for id in items {
        store::lay_waiting_writes_over(conn, id, &|laid| catalog.indexing(laid))?;
    }
    for id in edges {
        store::lay_waiting_edge_writes_over(conn, id)?;
    }
    Ok(())
}
