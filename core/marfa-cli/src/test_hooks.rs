#[cfg(not(debug_assertions))]
pub use absent::*;
#[cfg(debug_assertions)]
pub use injected::*;

#[cfg(debug_assertions)]
mod injected {
    use crate::error::CliError;
    use std::path::PathBuf;
    use std::time::Duration;

    pub fn panic_if_asked() {
        if let Ok(message) = std::env::var("MARFA_TEST_PANIC") {
            panic!("{message}");
        }
    }

    pub fn new_build_check(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_NEW_BUILD_CHECK_MS", otherwise)
    }

    pub fn let_go_wait(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_LET_GO_MS", otherwise)
    }

    pub fn trial_limit(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_TRIAL_LIMIT_MS", otherwise)
    }

    pub fn upgrade_limit(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_UPGRADE_LIMIT_MS", otherwise)
    }

    pub fn stop_grace(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_STOP_GRACE_MS", otherwise)
    }

    pub fn launcher_grace(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_LAUNCHER_GRACE_MS", otherwise)
    }

    pub fn server_end_wait(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_SERVER_END_MS", otherwise)
    }

    pub fn macos_answer_wait(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_MACOS_ANSWER_MS", otherwise)
    }

    pub fn transfer_retry_budget(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_TRANSFER_RETRY_MS", otherwise)
    }

    pub fn transfer_queue_notice(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_TRANSFER_QUEUE_MS", otherwise)
    }

    pub fn tailscale_processes() -> Option<Result<String, CliError>> {
        let file = std::env::var_os("MARFA_TEST_TAILSCALE_PROCESSES")?;
        Some(
            std::fs::read_to_string(file).map_err(|error| {
                CliError::Install(format!("cannot read the process list: {error}"))
            }),
        )
    }

    pub fn tailscale_app() -> Option<PathBuf> {
        std::env::var_os("MARFA_TEST_TAILSCALE_APP").map(PathBuf::from)
    }

    pub fn plugins_repository(otherwise: &str) -> String {
        std::env::var("MARFA_TEST_PLUGINS_REPOSITORY").unwrap_or_else(|_| otherwise.to_string())
    }

    pub fn host_report(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_HOST_REPORT_MS", otherwise)
    }

    pub fn first_run(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_FIRST_RUN_MS", otherwise)
    }

    pub fn permission_wait(otherwise: Duration) -> Duration {
        milliseconds("MARFA_TEST_PERMISSION_WAIT_MS", otherwise)
    }

    /// The macOS this computer is taken to run, and the empty text for none.
    pub fn macos_version() -> Option<String> {
        std::env::var("MARFA_TEST_MACOS_VERSION").ok()
    }

    /// A stand-in for the script a release's proof named: no proof covers one a fixture writes.
    pub fn host_script(proven: Vec<u8>) -> Vec<u8> {
        match std::env::var_os("MARFA_TEST_HOST_SCRIPT") {
            Some(file) => std::fs::read(file).expect("the stand-in script can be read"),
            None => proven,
        }
    }

    fn milliseconds(name: &str, otherwise: Duration) -> Duration {
        std::env::var(name)
            .ok()
            .and_then(|ms| ms.parse().ok())
            .map_or(otherwise, Duration::from_millis)
    }
}

#[cfg(not(debug_assertions))]
mod absent {
    use crate::error::CliError;
    use std::path::PathBuf;
    use std::time::Duration;

    pub fn panic_if_asked() {}

    pub fn new_build_check(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn let_go_wait(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn trial_limit(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn upgrade_limit(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn stop_grace(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn launcher_grace(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn server_end_wait(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn macos_answer_wait(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn transfer_retry_budget(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn transfer_queue_notice(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn tailscale_processes() -> Option<Result<String, CliError>> {
        None
    }

    pub fn tailscale_app() -> Option<PathBuf> {
        None
    }

    pub fn plugins_repository(otherwise: &str) -> String {
        otherwise.to_string()
    }

    pub fn host_report(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn first_run(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn permission_wait(otherwise: Duration) -> Duration {
        otherwise
    }

    pub fn macos_version() -> Option<String> {
        None
    }

    pub fn host_script(proven: Vec<u8>) -> Vec<u8> {
        proven
    }
}
