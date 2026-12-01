//! Trashing several items at once, and purging one.

use std::sync::Arc;

use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::{MarfaCore, count, record, rethrown};

/// What trashing items would take, as the server read it.
#[napi(object)]
pub struct TrashPreview {
    /// Each named item once, in the order named.
    pub items: Vec<TrashPreviewItem>,
    /// The number of distinct readable items the trash would take.
    pub count: i64,
    /// Pass unchanged to `trashItems` to bind it to this preview.
    pub digest: String,
}

#[napi(object)]
pub struct TrashPreviewItem {
    pub id: String,
    #[napi(js_name = "type")]
    pub type_: String,
    pub version: i64,
    /// What the trash takes with this item, leaves first, at most 100.
    pub takes: Vec<TrashTaken>,
    pub count: i64,
    /// `takes` was cut at its limit.
    pub truncated: bool,
}

#[napi(object)]
pub struct TrashTaken {
    pub id: String,
    #[napi(js_name = "type")]
    pub type_: String,
    pub version: i64,
}

/// A trash the server accepted.
#[napi(object)]
pub struct TrashReport {
    /// The copy shows the trash: every item it holds that the trash took,
    /// listed or not, is in the bin, or as a later event left it.
    pub settled: bool,
    /// Why the copy has not caught up yet, where `settled` is false.
    pub behind: Option<String>,
}

impl From<marfa_core::TrashPreview> for TrashPreview {
    fn from(preview: marfa_core::TrashPreview) -> Self {
        TrashPreview {
            items: preview
                .items
                .into_iter()
                .map(|item| TrashPreviewItem {
                    id: item.id,
                    type_: item.r#type,
                    version: item.version,
                    takes: item
                        .takes
                        .into_iter()
                        .map(|taken| TrashTaken {
                            id: taken.id,
                            type_: taken.r#type,
                            version: taken.version,
                        })
                        .collect(),
                    count: count(item.count),
                    truncated: item.truncated,
                })
                .collect(),
            count: count(preview.count),
            digest: preview.digest,
        }
    }
}

impl From<TrashPreview> for marfa_core::TrashPreview {
    fn from(preview: TrashPreview) -> Self {
        let whole = |value: i64| u64::try_from(value).unwrap_or(0);
        marfa_core::TrashPreview {
            items: preview
                .items
                .into_iter()
                .map(|item| marfa_core::TrashPreviewItem {
                    id: item.id,
                    r#type: item.type_,
                    version: item.version,
                    takes: item
                        .takes
                        .into_iter()
                        .map(|taken| marfa_core::TrashTaken {
                            id: taken.id,
                            r#type: taken.type_,
                            version: taken.version,
                        })
                        .collect(),
                    count: whole(item.count),
                    truncated: item.truncated,
                })
                .collect(),
            count: whole(preview.count),
            digest: preview.digest,
        }
    }
}

pub struct PreviewTrash {
    core: Arc<marfa_core::Core>,
    ids: Vec<String>,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for PreviewTrash {
    type Output = marfa_core::TrashPreview;
    type JsValue = TrashPreview;

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .preview_trash(&self.ids)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, preview: Self::Output) -> Result<Self::JsValue> {
        Ok(preview.into())
    }

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }
}

pub struct TrashItems {
    core: Arc<marfa_core::Core>,
    preview: marfa_core::TrashPreview,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for TrashItems {
    type Output = marfa_core::TrashReport;
    type JsValue = TrashReport;

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .trash_items(&self.preview)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, report: Self::Output) -> Result<Self::JsValue> {
        Ok(TrashReport {
            settled: report.settled,
            behind: report.behind,
        })
    }

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }
}

pub struct PurgeItem {
    core: Arc<marfa_core::Core>,
    id: String,
    version: Option<i64>,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for PurgeItem {
    type Output = ();
    type JsValue = ();

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .purge_item(&self.id, self.version)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, _: Self::Output) -> Result<Self::JsValue> {
        Ok(())
    }

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }
}

#[napi]
impl MarfaCore {
    /// Takes 1 to 20 distinct ids and needs the server.
    #[napi]
    pub fn preview_trash(&self, ids: Vec<String>) -> AsyncTask<PreviewTrash> {
        AsyncTask::new(PreviewTrash {
            core: Arc::clone(&self.inner),
            ids,
            failed: None,
        })
    }

    /// Never queued: the digest binds the request to the previewed state. A
    /// write to an item it holds throws the code `item_being_removed` until
    /// it resolves.
    #[napi]
    pub fn trash_items(&self, preview: TrashPreview) -> AsyncTask<TrashItems> {
        AsyncTask::new(TrashItems {
            core: Arc::clone(&self.inner),
            preview: preview.into(),
            failed: None,
        })
    }

    /// Destroys an item in the bin on the server at once, never queued, at
    /// `version` or else the version the copy holds.
    #[napi]
    pub fn purge_item(&self, id: String, version: Option<i64>) -> AsyncTask<PurgeItem> {
        AsyncTask::new(PurgeItem {
            core: Arc::clone(&self.inner),
            id,
            version,
            failed: None,
        })
    }
}
