//! Owns the connector until it exits or the server closes its pipe.

use std::ffi::OsString;
use std::io;
use std::os::fd::AsFd;
use std::path::Path;
use std::process::{ExitCode, Stdio};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe::Receiver;
use tokio::process::Command;

pub(super) const ARG: &str = "--supervise-cloud-connector";
const GRACE: Duration = Duration::from_secs(2);

pub fn if_requested() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(ARG)) {
        return None;
    }
    let args: Vec<_> = args.collect();
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| runtime.block_on(run(&args)));
    Some(match result {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("The tunnel connector could not be supervised: {error}");
            ExitCode::FAILURE
        }
    })
}

async fn run(args: &[OsString]) -> io::Result<u8> {
    let [program, metrics, file] = args else {
        return Err(io::Error::other(
            "expected the program, metrics address and token file",
        ));
    };
    let lock = Path::new(file).with_file_name("connector.lock");
    let _held = crate::server_lock::take(&lock)
        .map_err(|error| io::Error::other(format!("connector lock: {error:?}")))?;
    let mut pipe = Receiver::from_owned_fd(io::stdin().as_fd().try_clone_to_owned()?)?;
    let mut child = Command::new(program)
        .args(["tunnel", "--no-autoupdate", "--metrics"])
        .arg(metrics)
        .args(["run", "--token-file"])
        .arg(file)
        .stdin(Stdio::null())
        .spawn()?;
    let mut byte = [0u8; 1];
    tokio::select! {
        status = child.wait() => {
            return Ok(status?.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1));
        }
        _ = pipe.read(&mut byte) => {}
    }
    if let Some(pid) = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
    }
    match tokio::time::timeout(GRACE, child.wait()).await {
        Ok(result) => {
            result?;
        }
        Err(_) => child.kill().await?,
    }
    Ok(0)
}
