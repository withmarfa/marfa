//! What the server does. Nothing here names an HTTP type.

pub mod access;
pub mod addresses;
pub mod answers;
pub mod archive;
pub mod attention;
pub mod audit;
pub mod auth;
pub mod backups;
pub mod base;
pub mod blobs;
pub mod catalog;
pub mod clock;
pub mod cloud;
pub mod config;
pub mod connector_access_token;
pub mod connector_control;
pub mod connector_hosts;
pub mod connector_settings;
pub mod connector_sign_in;
pub mod connectors;
pub mod consequences;
pub mod edge_types;
pub mod edges;
pub mod enrichment;
pub mod events;
pub mod faults;
pub mod fingerprint;
mod fingerprint_fill;
pub mod folders;
pub mod health;
pub mod housekeeping;
pub mod idempotency;
pub mod inbound;
pub mod instance;
pub mod item_links;
pub mod items;
pub mod jobs;
pub mod keys;
pub mod limiter;
pub mod mapping;
pub mod mcp;
pub mod metrics;
pub mod oauth;
pub mod occurrences;
pub mod outbound;
pub mod overview;
pub mod plugins;
pub mod provenance;
pub mod query;
pub mod refusal;
mod reindex;
pub mod restore_running;
pub mod room;
pub mod sign_in_check;
pub mod sources;
pub mod stored;
pub mod tables;
pub mod transfers;
pub mod types;
pub mod unit;
pub mod updates;
pub mod vendor_data;
pub mod vendors;
pub mod views;
pub mod webhooks;
pub mod whole;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use tokio::sync::{Notify, watch};

use crate::db::migrate::MIGRATIONS;
use crate::db::{Db, Lock, Options, Write};
use crate::failure::Failure;
use crate::private_files::Kept;
use crate::settings::{Accepted, DatabasePath, Settings, Start};
use crate::telemetry::Telemetry;
use addresses::Addresses;
use auth::password::Passwords;
use blobs::Blobs;
use catalog::Catalog;
use clock::Clock;
use faults::Faults;
use health::Health;
use housekeeping::Housekeeping;
use keys::Usage;
use limiter::Limiter;
use query::Secret;

const READERS: usize = 4;

const BUILT_CONTRACT: u32 = {
    assert!(marfa_rules::contract::CONTRACT_VERSION.leading_zeros() >= 32);
    marfa_rules::contract::CONTRACT_VERSION as u32
};

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Failure> + Send + 'static,
) -> Result<T, Failure> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        Failure::start(format!("The data's files could not be checked: {error}"))
    })?
}

pub struct App {
    pub db: Db,
    pub clock: Arc<Clock>,
    pub faults: Arc<Faults>,
    pub settings: Settings,
    pub instance_id: String,
    pub health: Health,
    pub usage: Usage,
    pub limiter: Arc<Limiter>,
    pub refusal_records: auth::allowance::RefusalRecords,
    pub metrics: metrics::Permit,
    pub archiving: archive::Permit,
    pub passwords: Passwords,
    pub housekeeping: Housekeeping,
    pub backups: backups::Backups,
    pub webhooks: webhooks::Webhooks,
    pub jobs: jobs::Jobs,
    pub transfers: transfers::Transfers,
    pub blobs: Blobs,
    pub mcp: mcp::Mcp,
    pub devices: auth::device::Signer,
    pub challenges: auth::passkeys::Sealer,
    pub telemetry: Telemetry,
    pub started: Instant,
    pub cursor_secret: Secret,
    pub reindexing: Arc<Notify>,
    pub viewers: events::Viewers,
    pub attention: attention::Order,
    pub inbound: inbound::InFlight,
    pub bodies: room::Rooms,
    pub values: room::Rooms,
    pub answers: room::Rooms,
    pub write_answers: room::Rooms,
    pub streams: room::Rooms,
    pub access_tokens: connector_access_token::AccessTokens,
    pub updates: updates::Updates,
    pub cloud: cloud::Cloud,
    stop: watch::Sender<bool>,
    catalog: Arc<ArcSwap<Catalog>>,
    read_only: Arc<ArcSwap<connectors::Registry>>,
    bound: OnceLock<SocketAddr>,
    pub(crate) documents: oauth::clients::Documents,
}

pub struct Held {
    database: Lock,
    /// None where the blob folder is not there yet; the store makes and locks it when it opens.
    blobs: Option<blobs::Taken>,
}

/// Judges the server's files, takes their locks, and only then makes them private, so a second
/// server is refused before it changes anything of the first's. It blocks.
pub fn take_files(database: &DatabasePath, blobs: &Path) -> Result<(Kept, Held), Failure> {
    let judged = Kept::judged(database, blobs)?;
    let database = Lock::take(database)?;
    let taken = judged
        .blob_folder()
        .map(|opened| {
            let opened = opened.try_clone().map_err(|error| {
                Failure::start(format!(
                    "The blob folder {} could not be opened: {error}",
                    blobs.display()
                ))
            })?;
            blobs::take_blob_folder(opened, blobs)
        })
        .transpose()?;
    let held = Held {
        database,
        blobs: taken,
    };
    Ok((judged.keep()?, held))
}

impl App {
    pub async fn start(accepted: Accepted) -> Result<Arc<App>, Failure> {
        let fixed = accepted.fixed();
        let (database, blob_path) = (fixed.database.clone(), fixed.blob_path.clone());
        let (kept, held) = blocking(move || take_files(&database, &blob_path)).await?;
        App::start_kept(accepted, kept, held).await
    }

    /// Starts on the files [`take_files`] judged and locked, for a caller that must take them
    /// before it makes anything beside the database.
    pub async fn start_kept(
        accepted: Accepted,
        kept: Kept,
        held: Held,
    ) -> Result<Arc<App>, Failure> {
        let settings = accepted.open_secrets()?;
        let start = settings.start.clone();
        let faults = Arc::<Faults>::default();
        let options = Options {
            path: start.database.clone(),
            write_wait: start.tuning.write_wait,
            readers: READERS,
            migrations: MIGRATIONS,
            reserve: settings
                .live()
                .get(crate::settings::registry::DISK_RESERVE_BYTES),
            upgrade_marks: None,
            upgrade_report: start.tuning.upgrade_report,
            sealer: settings.shared_sealer(),
        };
        let opening = faults.clone();
        let Held {
            database: database_lock,
            blobs: blob_lock,
        } = held;
        let release = release_of(&start).to_string();
        let db = tokio::task::spawn_blocking(move || {
            let options = Options {
                upgrade_marks: updates::upgrade_marks(&options.path, &release),
                ..options
            };
            Db::open(&options, database_lock, opening)
        })
        .await
        .map_err(|error| Failure::start(format!("The database did not open: {error}")))??;
        let unreadable = |error| Failure::start(format!("The database could not be read: {error}"));
        let rows = db.read(stored::rows).await.map_err(unreadable)?;
        settings.apply_stored(&rows);
        stored::report_unknown(&rows);
        let instance_id = instance::identity(&db).await.map_err(unreadable)?;
        let cursor_secret = instance::cursor_secret(&db).await.map_err(unreadable)?;
        let mcp = mcp::Mcp::new(&start.auth_secret)
            .map_err(|refused| Failure::start(refused.to_string()))?;
        let devices = auth::device::Signer::derive(&start.auth_secret)
            .map_err(|refused| Failure::start(refused.to_string()))?;
        let challenges = auth::passkeys::Sealer::derive(&start.auth_secret)
            .map_err(|refused| Failure::start(refused.to_string()))?;
        #[cfg(feature = "test-hooks")]
        let clock = Arc::new(Clock::new(start.clock_offset_ms));
        #[cfg(not(feature = "test-hooks"))]
        let clock = Arc::new(Clock::default());
        clock.resume_from(db.read(clock::kept).await.map_err(unreadable)?);
        db.keep_clock(clock.clone());
        let at = clock.stamp();
        let blobs = Blobs::open(
            &db,
            (&start.blob_path, blob_lock),
            blobs::Beside {
                wanted: blobs::Wanted::of(&settings.live()),
                instance: &instance_id,
                kept: crate::settings::together::kept_folders(&start),
            },
            &start.auth_secret,
            faults.clone(),
            at.clone(),
        )
        .await?;
        if blobs.folder_opened() {
            blobs
                .files()
                .run(move |disk| Ok(disk.with_dir(|dir| kept.blobs_opened(dir))))
                .await
                .map_err(|error| {
                    Failure::start(format!("The blob folder could not be opened: {error}"))
                })?
                .transpose()?;
        }
        db.write(Write::own(), move |tx| {
            catalog::reconcile(tx, &at)?;
            items::follow_address_rules(tx)
        })
        .await
        .map_err(|refused| Failure::start(refused.to_string()))?;
        let catalog = Arc::new(ArcSwap::from_pointee(Catalog::empty()));
        let shared = catalog.clone();
        let loaded = db
            .read(move |tx| catalog::current(&shared, tx, catalog::Snapshot::Committed))
            .await
            .map_err(unreadable)?;
        for id in &loaded.unreadable {
            tracing::error!(type_id = %id, "A stored type does not read, and is kept as it is");
        }
        let cloud = cloud::Cloud::new(clock.instant());
        let app = Arc::new(App {
            db,
            clock,
            cloud,
            faults,
            settings,
            instance_id,
            cursor_secret,
            reindexing: Arc::new(Notify::new()),
            viewers: events::Viewers::default(),
            attention: attention::Order::default(),
            inbound: inbound::InFlight::default(),
            bodies: room::Rooms::default(),
            values: room::Rooms::default(),
            answers: room::Rooms::default(),
            write_answers: room::Rooms::default(),
            streams: room::Rooms::default(),
            access_tokens: connector_access_token::AccessTokens::default(),
            updates: updates::Updates::new(&start.database),
            stop: watch::channel(false).0,
            health: Health::default(),
            usage: Usage::default(),
            limiter: Arc::default(),
            refusal_records: auth::allowance::RefusalRecords::default(),
            metrics: metrics::Permit::default(),
            archiving: archive::Permit::default(),
            passwords: Passwords::default(),
            housekeeping: Housekeeping::default(),
            backups: backups::Backups::default(),
            webhooks: webhooks::Webhooks::default(),
            jobs: jobs::Jobs::default(),
            transfers: transfers::Transfers::default(),
            blobs,
            mcp,
            devices,
            challenges,
            telemetry: Telemetry::default(),
            started: Instant::now(),
            catalog,
            read_only: Arc::new(ArcSwap::from_pointee(connectors::Registry::empty())),
            bound: OnceLock::new(),
            documents: oauth::clients::Documents::default(),
        });
        housekeeping::prepare(&app)
            .await
            .map_err(|refused| Failure::start(refused.to_string()))?;
        reindex::start(&app);
        fingerprint_fill::start(&app);
        app.take_late_folders();
        Ok(app)
    }

    pub fn stopping(&self) -> watch::Receiver<bool> {
        self.stop.subscribe()
    }

    pub fn begin_stop(&self) {
        self.stop.send_replace(true);
    }

    pub async fn close(&self) {
        self.close_within(Duration::MAX).await;
    }

    /// Whether the database closed within `wait`. The folders of files are let go either way.
    pub async fn close_within(&self, wait: Duration) -> bool {
        let closed = tokio::time::timeout(wait, self.db.close()).await.is_ok();
        self.blobs.let_go().await;
        closed
    }

    pub(crate) fn catalog_handle(&self) -> Arc<ArcSwap<Catalog>> {
        self.catalog.clone()
    }

    pub(crate) fn read_only_handle(&self) -> Arc<ArcSwap<connectors::Registry>> {
        self.read_only.clone()
    }

    pub fn addresses(&self) -> Addresses {
        Addresses::read(&self.settings, self.bound_port())
    }

    pub fn item_links(&self) -> item_links::Links {
        item_links::Links::of(self.addresses().sign_in().origin(), &self.instance_id)
    }

    pub fn addresses_in(&self, snapshot: Arc<crate::settings::Snapshot>) -> Addresses {
        Addresses::in_snapshot(&self.settings, snapshot, self.bound_port())
    }

    pub fn record_bound(&self, address: SocketAddr) {
        let _ = self.bound.set(address);
    }

    pub fn bound(&self) -> Option<SocketAddr> {
        self.bound.get().copied()
    }

    pub fn bound_port(&self) -> Option<u16> {
        self.bound().map(|address| address.port())
    }

    #[cfg(feature = "test-hooks")]
    pub fn contract(&self) -> u32 {
        self.settings
            .start
            .contract_version
            .unwrap_or(BUILT_CONTRACT)
    }

    #[cfg(not(feature = "test-hooks"))]
    pub fn contract(&self) -> u32 {
        BUILT_CONTRACT
    }

    pub fn release(&self) -> &str {
        release_of(&self.settings.start)
    }
}

#[cfg(feature = "test-hooks")]
fn release_of(start: &Start) -> &str {
    start.release.as_deref().unwrap_or(instance::VERSION)
}

#[cfg(not(feature = "test-hooks"))]
fn release_of(_: &Start) -> &str {
    instance::VERSION
}
