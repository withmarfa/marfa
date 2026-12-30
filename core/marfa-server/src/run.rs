use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use marfa_rules::update_record::keep_served_release;
use tokio::net::{TcpListener, UnixListener};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::app::auth::claim;
use crate::app::blobs::LET_GO_WAIT;
use crate::app::instance::VERSION;
use crate::app::{
    App, blocking, cloud, housekeeping, jobs, take_files, transfers, updates, webhooks,
};
use crate::control_socket::Claim;
use crate::failure::Failure;
use crate::http;
use crate::http::listening::{Socket, Tcp};
use crate::http::{Caps, Entrance, Gate, Patience};
use crate::listener::Declaration;
use crate::open_files;
use crate::settings::Accepted;
use crate::telemetry::FLUSH_WITHIN;

// These, `LET_GO_WAIT` and `LEAVE_WITHIN` in `main.rs` add up to less than the nine seconds of
// `instance/stop-exits-in-time`.
const STOP_WAIT: Duration = Duration::from_millis(6500);
const CLOSE_AFTER_WAIT: Duration = Duration::from_millis(700);
const FLUSH_AFTER_CLOSE: Duration = Duration::from_millis(400);

async fn bind_public(app: &App) -> Result<TcpListener, Failure> {
    let start = &app.settings.start;
    let refused = |error: std::io::Error| {
        let port = start.port;
        Failure::start(if error.kind() == ErrorKind::AddrInUse {
            format!("The port {port} is already taken (EADDRINUSE)")
        } else {
            format!("The port {port} could not be bound: {error}")
        })
    };
    match &start.listen_host {
        Some(host) => TcpListener::bind((host.as_str(), start.port))
            .await
            .map_err(refused),
        None => match TcpListener::bind(("::", start.port)).await {
            Ok(listener) => Ok(listener),
            Err(error) if error.kind() == ErrorKind::AddrInUse => Err(refused(error)),
            Err(_) => TcpListener::bind(("0.0.0.0", start.port))
                .await
                .map_err(refused),
        },
    }
}

struct Signals {
    terminate: Signal,
    interrupt: Signal,
}

impl Signals {
    fn install() -> Result<Signals, Failure> {
        let refused =
            |error| Failure::start(format!("The stop signals could not be taken: {error}"));
        Ok(Signals {
            terminate: signal(SignalKind::terminate()).map_err(refused)?,
            interrupt: signal(SignalKind::interrupt()).map_err(refused)?,
        })
    }

    async fn next(&mut self) {
        tokio::select! {
            _ = self.terminate.recv() => {}
            _ = self.interrupt.recv() => {}
        }
    }
}

async fn stopped(mut stop: watch::Receiver<bool>) {
    let _ = stop.wait_for(|stopping| *stopping).await;
}

fn caps(app: &App) -> Caps {
    let start = &app.settings.start;
    let limit = open_files::raise();
    let (total, per_address) = open_files::fit(
        start.max_connections,
        start.max_connections_per_address,
        limit,
    );
    let open_files = limit.map_or_else(|| "unbounded".to_string(), |limit| limit.to_string());
    if total < start.max_connections {
        tracing::warn!(
            open_files,
            total,
            per_address,
            "The open-file limit leaves room for fewer connections than MARFA_MAX_CONNECTIONS"
        );
    } else {
        tracing::info!(open_files, total, per_address, "Connection caps");
    }
    Caps { total, per_address }
}

fn listen(
    servers: &mut JoinSet<std::io::Result<()>>,
    app: &Arc<App>,
    public: Option<TcpListener>,
    private: UnixListener,
) {
    let unread = app.settings.start.tuning.response_idle;
    let patience = Patience {
        unread,
        ..Patience::PUBLIC
    };
    if let Some(listener) = public {
        let gate = Gate::new(caps(app));
        let public = app.settings.start.public_listener.clone();
        servers.spawn(http::serve(
            Tcp::new(listener, public.name),
            http::public(app.clone()),
            stopped(app.stopping()),
            patience,
            Some(Entrance {
                gate: gate.clone(),
                trust: public.trust,
            }),
        ));
        // The tunnel listener shares the public listener's caps, which fit the open-file limit.
        cloud::tunnel::install(app, move |app, listener, stop| {
            let tunnel = Declaration::tunnel();
            let entrance = Entrance {
                gate: gate.clone(),
                trust: tunnel.trust.clone(),
            };
            Box::pin(http::serve(
                Socket::new(listener, tunnel.name),
                http::public_on(app, tunnel),
                stop,
                patience,
                Some(entrance),
            ))
        });
    }
    servers.spawn(http::serve(
        Socket::new(private, Declaration::control().name),
        http::control(app.clone()),
        stopped(app.stopping()),
        Patience {
            unread,
            ..Patience::CONTROL
        },
        None,
    ));
}

/// The command line reads the release an install is on from this while no server runs.
async fn keep_release(database: PathBuf) {
    let kept = tokio::task::spawn_blocking(move || keep_served_release(&database, VERSION))
        .await
        .map_err(std::io::Error::other)
        .and_then(|kept| kept);
    if let Err(error) = kept {
        tracing::warn!("The release serving the database could not be named beside it: {error}");
    }
}

pub async fn run(accepted: Accepted) -> Result<u8, Failure> {
    let fixed = accepted.fixed();
    // Before the first lock is taken and the first folder is opened.
    #[cfg(feature = "test-hooks")]
    if fixed.test_hooks {
        crate::folder_lock::stated::set(fixed.no_locks.as_deref(), fixed.network_share.as_deref());
        if let Some(answers) = &fixed.macos_access {
            marfa_rules::folder_access::stated::set(answers);
        }
    }
    let (database, blob_path) = (fixed.database.clone(), fixed.blob_path.clone());
    // Before the claim, so a second server on these files is refused for them, not the socket.
    let (kept, held) = blocking(move || {
        crate::private_files::make_data_folder(&database)?;
        take_files(&database, &blob_path)
    })
    .await?;
    let mut claim = Claim::take(&fixed.control_socket)?;
    let app = App::start_kept(accepted, kept, held).await?;
    let telemetry = app
        .telemetry
        .start(&app.instance_id, &app.settings, app.faults.clone());
    let mut signals = Signals::install()?;
    transfers::recover(&app)
        .await
        .map_err(|refusal| Failure::start(refusal.message.to_string()))?;

    let public = if app.settings.start.control_only {
        None
    } else {
        Some(bind_public(&app).await?)
    };
    let private = UnixListener::from_std(claim.bind()?)
        .map_err(|error| Failure::start(format!("The control socket failed: {error}")))?;

    let bound = public
        .as_ref()
        .and_then(|listener| listener.local_addr().ok());
    if let Some(address) = bound {
        app.record_bound(address);
    }
    let port = bound.map(|address| address.port());
    claim::announce_at_start(&app)
        .await
        .map_err(|refusal| Failure::start(refusal.message.to_string()))?;
    let mut servers = JoinSet::new();
    listen(&mut servers, &app, public, private);
    if !app.settings.start.control_only {
        housekeeping::start(&app);
        webhooks::start(&app);
        jobs::start(&app);
        app.transfers.attach(http::transfer_door(app.clone()));
        transfers::start(&app);
        cloud::follow(&app);
    }
    tracing::info!("{}", marfa_rules::server_log::LISTENING);
    if let Some(port) = port {
        tracing::info!("Marfa server listening on port {port}");
    }
    let unread = marfa_enrichment::unread_types();
    if !unread.is_empty() {
        tracing::warn!(
            types = unread.join(", "),
            "This build has no PDF or picture reader, so it reads no text from these types"
        );
    }
    #[cfg(feature = "test-hooks")]
    if app.settings.start.test_hooks {
        tracing::warn!("Test hooks are on; this instance must hold no real data");
    }
    if let Some(database) = app.settings.start.database.file() {
        keep_release(database).await;
    }

    updates::settle_when_up(&app);
    let restarting = tokio::select! {
        () = signals.next() => false,
        () = app.updates.restart_wanted() => true,
    };
    let stopping_at = Instant::now();
    tracing::info!("Stopping");
    app.updates.stop();
    app.housekeeping.stop();
    app.webhooks.stop();
    app.jobs.stop();
    app.transfers.stop();
    app.cloud.stop();
    #[cfg(feature = "test-hooks")]
    app.faults.clear(None);
    app.begin_stop();
    let (answered, (), (), (), (), (), (), ()) = tokio::join!(
        tokio::time::timeout(STOP_WAIT, servers.join_all()),
        app.housekeeping.settle(STOP_WAIT),
        app.webhooks.settle(STOP_WAIT),
        app.jobs.settle(STOP_WAIT),
        app.transfers.settle(STOP_WAIT),
        app.cloud.settle(STOP_WAIT),
        app.updates.settle(STOP_WAIT),
        app.blobs.settle_fetches(STOP_WAIT),
    );
    if answered.is_err() {
        tracing::error!("A request was still open when the stop's wait ended");
    }
    app.transfers.detach();
    let close_by = STOP_WAIT + CLOSE_AFTER_WAIT;
    let left = close_by.saturating_sub(stopping_at.elapsed());
    let closed = app.close_within(left).await;
    if !closed {
        tracing::error!("The database was still in use when the stop's wait ended");
    }
    let flush_by = close_by + LET_GO_WAIT + FLUSH_AFTER_CLOSE;
    telemetry.stop(FLUSH_WITHIN.min(flush_by.saturating_sub(stopping_at.elapsed())));
    claim.release();
    Ok(match (answered.is_ok() && closed, restarting) {
        (true, true) => updates::RESTART_STATUS,
        (true, false) => 0,
        (false, _) => 1,
    })
}
