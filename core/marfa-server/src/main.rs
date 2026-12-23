#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::disallowed_methods,
        clippy::disallowed_types
    )
)]

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use marfa_server::app::updates;
use marfa_server::failure::Failure;
use marfa_server::settings::{Environment, Settings};
use marfa_server::{log, run, telemetry};

#[global_allocator]
static ALLOCATOR: marfa_allocator::Allocator = marfa_allocator::Allocator;

// Dropping the runtime instead would wait for every blocking thread, such as one reading a disk
// that does not answer.
const LEAVE_WITHIN: Duration = Duration::from_millis(300);

/// The Marfa server. It is configured through its environment.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Says whether this build accepts the environment's settings and opens the database file, reading it only, and ends.
    #[arg(long, value_name = "FILE")]
    can_open: Option<PathBuf>,
}

fn read_settings() -> Result<marfa_server::settings::Accepted, Failure> {
    match Settings::read(Environment::of_process()) {
        Ok(accepted) => {
            accepted.warn_of_unknown();
            Ok(accepted)
        }
        Err(refused) => Err(Failure::start(refused.to_string())),
    }
}

fn start() -> Result<u8, Failure> {
    let accepted = read_settings()?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| Failure::start(format!("The runtime did not start: {error}")))?;
    let ended = runtime.block_on(run::run(accepted));
    runtime.shutdown_timeout(LEAVE_WITHIN);
    ended
}

/// Status 78 says this build will not run on this server's settings or database.
fn can_open(file: &std::path::Path) -> ExitCode {
    if let Err(failure) = read_settings() {
        eprintln!("{}", failure.message);
        return ExitCode::from(78);
    }
    match updates::inspect(file) {
        Ok(said) => {
            println!("{said}");
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("{}", failure.message);
            ExitCode::from(failure.status)
        }
    }
}

/// Keep exited children waitable until their owner releases their process identifiers.
fn keep_children_waitable() -> std::io::Result<()> {
    // SAFETY: the action has no handler or flags and is installed before the runtime starts.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = libc::SIG_DFL;
        if libc::sigemptyset(&mut action.sa_mask) != 0
            || libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut()) != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    if let Err(error) = keep_children_waitable() {
        eprintln!("The server could not prepare to wait for its children: {error}");
        return ExitCode::FAILURE;
    }
    marfa_server::private_files::take_umask();
    if let Some(exit) = marfa_server::app::cloud::connector_guard::if_requested() {
        return exit;
    }
    marfa_allocator::route_sqlite();
    marfa_enrichment::serve_child_if_asked();
    let cli = Cli::parse();
    if let Some(file) = cli.can_open {
        return can_open(&file);
    }
    log::init();
    telemetry::install_panic_hook();
    match start() {
        Ok(status) => ExitCode::from(status),
        Err(failure) => {
            log::start_failed(&failure);
            ExitCode::from(failure.status)
        }
    }
}
