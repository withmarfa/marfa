//! Owns the connector until it exits or the server closes its pipe.

use std::ffi::OsString;
use std::io;
use std::os::fd::AsFd;
use std::process::{ExitCode, Stdio};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::process::Command;

pub(super) const ARG: &str = "--supervise-cloud-connector";
pub(super) const SPAWNED: u8 = 1;
pub(super) const SPAWN_FAILED: u8 = 2;
pub(super) const EXITED: u8 = 3;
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
    if std::path::Path::new(file).file_name() != Some(super::connector::TOKEN_FILE.as_ref()) {
        return Err(io::Error::other("unexpected connector token path"));
    }
    let socket = std::os::unix::net::UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    socket.peer_addr()?;
    socket.set_nonblocking(true)?;
    let mut pipe = UnixStream::from_std(socket)?;
    let result = match pipe.read_u8().await {
        Ok(1) => supervise(program, metrics, file, &mut pipe).await,
        Ok(_) => Err(io::Error::other("unexpected connector start command")),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
        Err(error) => Err(error),
    };
    match std::fs::remove_file(file) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    result
}

async fn supervise(
    program: &OsString,
    metrics: &OsString,
    file: &OsString,
    pipe: &mut UnixStream,
) -> io::Result<u8> {
    let launched = Command::new(program)
        .args(["tunnel", "--no-autoupdate", "--metrics"])
        .arg(metrics)
        .args(["run", "--token-file"])
        .arg(file)
        .stdin(Stdio::null())
        .spawn();
    let mut child = match launched {
        Ok(child) => child,
        Err(error) => {
            pipe.write_u8(SPAWN_FAILED).await?;
            return Err(error);
        }
    };
    if pipe.write_u8(SPAWNED).await.is_ok() {
        tokio::select! {
            status = child.wait() => {
                let status = status?;
                pipe.write_u8(EXITED).await?;
                return Ok(status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1));
            }
            _ = pipe.read_u8() => {}
        }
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
