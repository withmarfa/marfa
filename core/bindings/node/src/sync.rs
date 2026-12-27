use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::{MarfaCore, Stop, count, error_object, failure, flag_of, record, rethrown, tables};

/// The tiers a slice holds: one, or `all` for both.
#[napi(string_enum = "snake_case")]
pub enum SliceTier {
    Library,
    Feed,
    All,
}

#[napi(object)]
pub struct HydrateReport {
    pub types: Vec<String>,
    pub tier: SliceTier,
    pub edge_types: Vec<String>,
    pub items: i64,
    pub edges: i64,
    /// The listing pages this call read, those of a walk it then started again from the first page included.
    pub pages: i64,
    /// The listing pages the hydration read in all, those of the interrupted calls it resumed included.
    pub pages_total: i64,
    /// Whether this call carried on from the page an interrupted hydration of the same slice had reached.
    pub resumed: bool,
    /// Why an interrupted hydration was filled again from the first page rather than resumed, such as `slice_changed` or `head_aged_out`.
    pub restarted: Option<String>,
    /// Whether the copy was filled again over the rows it held, which it answered marked stale meanwhile, rather than cleared first: so a refill fills it, and a hydration of a stale copy whose instance, reach and slice are those it was built under.
    pub in_place: bool,
    pub cursor: String,
    /// Types the app declared that the instance did not hold and now does.
    pub registered_types: Vec<String>,
    /// Declared types the instance did not hold and would not take.
    pub unregistered_types: Vec<UnregisteredType>,
    /// Declared `app.*` types the instance held in another definition and now holds as declared.
    pub replaced_types: Vec<String>,
    /// Declared `app.*` types the instance holds in another definition and would not replace; they stay as the server holds them.
    pub unreplaced_types: Vec<UnregisteredType>,
}

/// A declared type the instance refused to register or to replace, and why.
#[napi(object)]
pub struct UnregisteredType {
    pub id: String,
    /// The server's code for the refusal.
    pub code: String,
    pub message: String,
}

/// What a pin or an unpin answers.
#[napi(object)]
pub struct PinReport {
    /// Whether the row is pinned now.
    pub pinned: bool,
    /// Whether it was pinned before the call.
    pub was_pinned: bool,
}

#[napi(object)]
pub struct CatchUpReport {
    pub applied: i64,
    pub skipped: i64,
    /// Rows a read of `read_only` changed, which no event brought.
    pub read_only_held: i64,
    pub cursor: String,
    /// The catch-up changed the catalog the copy holds.
    /// A catch-up that fails says the same on its error, as `catalogChanged`.
    pub catalog_changed: bool,
    /// The fill of the tables the copy holds that were not whole.
    pub tables: tables::TableFill,
    /// The tables whose state or rows the catch-up changed, its fill and the events it applied included.
    pub changed_tables: Vec<tables::ChangedTable>,
}

impl From<marfa_core::CatchUpReport> for CatchUpReport {
    fn from(report: marfa_core::CatchUpReport) -> Self {
        CatchUpReport {
            applied: count(report.applied),
            skipped: count(report.skipped),
            read_only_held: count(report.read_only_held),
            cursor: report.cursor,
            catalog_changed: report.catalog_changed,
            tables: report.tables.into(),
            changed_tables: report.changed_tables.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<SliceTier> for marfa_core::SliceTier {
    fn from(tier: SliceTier) -> Self {
        match tier {
            SliceTier::Library => marfa_core::SliceTier::Library,
            SliceTier::Feed => marfa_core::SliceTier::Feed,
            SliceTier::All => marfa_core::SliceTier::All,
        }
    }
}

impl From<marfa_core::SliceTier> for SliceTier {
    fn from(tier: marfa_core::SliceTier) -> Self {
        match tier {
            marfa_core::SliceTier::Library => SliceTier::Library,
            marfa_core::SliceTier::Feed => SliceTier::Feed,
            marfa_core::SliceTier::All => SliceTier::All,
        }
    }
}

pub struct Hydrate {
    core: Arc<marfa_core::Core>,
    types: Vec<String>,
    tier: marfa_core::SliceTier,
    edge_types: Vec<String>,
    in_place_only: bool,
    stop: Arc<AtomicBool>,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for Hydrate {
    type Output = marfa_core::HydrateReport;
    type JsValue = HydrateReport;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        if self.in_place_only {
            self.core
                .hydrate_in_place_only(&self.types, self.tier, &self.edge_types, &self.stop)
        } else {
            self.core
                .hydrate_until(&self.types, self.tier, &self.edge_types, &self.stop)
        }
        .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, report: Self::Output) -> Result<Self::JsValue> {
        Ok(report.into())
    }
}

pub struct Refill {
    core: Arc<marfa_core::Core>,
    stop: Arc<AtomicBool>,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for Refill {
    type Output = marfa_core::HydrateReport;
    type JsValue = HydrateReport;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .refill(&self.stop)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, report: Self::Output) -> Result<Self::JsValue> {
        Ok(report.into())
    }
}

impl From<marfa_core::HydrateReport> for HydrateReport {
    fn from(report: marfa_core::HydrateReport) -> Self {
        HydrateReport {
            types: report.types,
            tier: report.tier.into(),
            edge_types: report.edge_types,
            items: count(report.items),
            edges: count(report.edges),
            pages: count(report.pages),
            pages_total: count(report.pages_total),
            resumed: report.resumed,
            restarted: report.restarted.map(|reason| reason.as_str().to_string()),
            in_place: report.in_place,
            cursor: report.cursor,
            registered_types: report.registered_types,
            unregistered_types: report
                .unregistered_types
                .into_iter()
                .map(|held| UnregisteredType {
                    id: held.id,
                    code: held.code,
                    message: held.message,
                })
                .collect(),
            replaced_types: report.replaced_types,
            unreplaced_types: report
                .unreplaced_types
                .into_iter()
                .map(|held| UnregisteredType {
                    id: held.id,
                    code: held.code,
                    message: held.message,
                })
                .collect(),
        }
    }
}

pub struct Pin {
    core: Arc<marfa_core::Core>,
    id: String,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for Pin {
    type Output = bool;
    type JsValue = PinReport;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .pin(&self.id)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, was_pinned: Self::Output) -> Result<Self::JsValue> {
        Ok(PinReport {
            pinned: true,
            was_pinned,
        })
    }
}

pub struct CatchUp {
    core: Arc<marfa_core::Core>,
    stop: Arc<AtomicBool>,
    failed: Option<marfa_core::CoreError>,
    catalog_changed: bool,
}

#[napi]
impl Task for CatchUp {
    type Output = marfa_core::CatchUpReport;
    type JsValue = CatchUpReport;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        let Some(failed) = self.failed.take() else {
            return Err(error);
        };
        let mut thrown = error_object(&env, &failed)?;
        thrown.set_named_property("catalogChanged", self.catalog_changed)?;
        Err(Error::from(thrown.into_unknown(&env)?))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core.catch_up_until(&self.stop).map_err(|failed| {
            self.catalog_changed = failed.catalog_changed;
            record(&mut self.failed, failed.error)
        })
    }

    fn resolve(&mut self, _: Env, report: Self::Output) -> Result<Self::JsValue> {
        Ok(report.into())
    }
}

#[napi]
impl MarfaCore {
    /// Replaces the local copy with the declared types at `tier`, one tier or `all` for both.
    /// `["*"]` alone is every type but the hidden ones (`system.*` and `app.*`); beside hidden types it adds them, and beside any other type it is refused `invalid`.
    #[napi]
    pub fn hydrate(
        &self,
        types: Vec<String>,
        tier: SliceTier,
        stop: Option<&Stop>,
    ) -> AsyncTask<Hydrate> {
        self.hydrate_with(types, tier, Vec::new(), stop, None)
    }

    /// A hydration that also holds every edge of `edgeTypes` the key reads,
    /// whichever ends the copy holds. `types` reads as in `hydrate`, so
    /// `["*"]` alone is every type but the hidden ones.
    ///
    /// With `inPlaceOnly`, it fills only a stale copy, and only in place.
    ///
    /// Where the instance, the key's reach or the slice has changed, the server
    /// was restored to an earlier point, or the copy is not stale, it is
    /// refused `copy_expired` before it changes anything, and the copy, its
    /// queue and its files stay as they were.
    ///
    /// The refusal's reason is `instance_changed`, `reach_changed`,
    /// `slice_changed`, `head_past_log` or `not_stale`.
    ///
    /// Where the server refuses the credential or the reach, the stale copy
    /// still ends, keeping its queue, which can also carry `reach_changed`.
    ///
    /// Read `status().hydration` before offering to keep the copy stale, since
    /// a refused fill leaves a stale copy `stale` and an ended copy is
    /// `expired`.
    #[napi]
    pub fn hydrate_with(
        &self,
        types: Vec<String>,
        tier: SliceTier,
        edge_types: Vec<String>,
        stop: Option<&Stop>,
        in_place_only: Option<bool>,
    ) -> AsyncTask<Hydrate> {
        AsyncTask::new(Hydrate {
            core: Arc::clone(&self.inner),
            failed: None,
            types,
            tier: tier.into(),
            edge_types,
            in_place_only: in_place_only.unwrap_or(false),
            stop: flag_of(stop),
        })
    }

    /// Fills the copy again in place over the slice it holds, as an app's "Download Again" does, keeping its queue, its files and its pins.
    ///
    /// It reads what it is judged by from the server first, so a server that cannot be reached or refuses it leaves a current copy as it was. From then on the copy answers marked stale until a fill completes, through a stop or a lost connection, and the next `refill` or `hydrate` carries on. A server that refuses the credential or the reach meanwhile expires the copy.
    ///
    /// It never clears the copy: where only that would do, it is refused `copy_expired` with the reason `instance_changed`, `reach_changed` or `head_past_log`.
    /// A copy that has no whole slice to fill again is refused as `catchUp` is: hydrate it.
    #[napi]
    pub fn refill(&self, stop: Option<&Stop>) -> AsyncTask<Refill> {
        AsyncTask::new(Refill {
            core: Arc::clone(&self.inner),
            failed: None,
            stop: flag_of(stop),
        })
    }

    /// Holds one row by id whatever the slice says of it, read now.
    #[napi]
    pub fn pin(&self, id: String) -> AsyncTask<Pin> {
        AsyncTask::new(Pin {
            core: Arc::clone(&self.inner),
            failed: None,
            id,
        })
    }

    /// Stops holding a row by id; one the slice does not take goes, unless writes to it still wait.
    #[napi]
    pub fn unpin(&self, env: Env, id: String) -> Result<PinReport> {
        Ok(PinReport {
            pinned: false,
            was_pinned: self.inner.unpin(&id).map_err(|error| failure(env, error))?,
        })
    }

    /// Applies every event since the stored cursor.
    #[napi]
    pub fn catch_up(&self, stop: Option<&Stop>) -> AsyncTask<CatchUp> {
        AsyncTask::new(CatchUp {
            core: Arc::clone(&self.inner),
            failed: None,
            catalog_changed: false,
            stop: flag_of(stop),
        })
    }
}
