use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::watch;
use tokio::time::{Instant, Sleep, sleep};

use super::listening::Source;
use crate::settings::tuning::RESPONSE_IDLE;

// Twice this is inside the stop's wait for requests: a client's system can take a last few bytes
// some seconds after the client itself stopped.
const AT_STOP: Duration = Duration::from_secs(3);
// A socket takes more only once a good part of its buffer is free, which a slow reader can need
// longer than the limit for, so a blocked write looks at what the reader took meanwhile.
const LOOK_EVERY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug)]
pub struct Patience {
    /// From the moment the server waits for a request head; a connection waiting for its next
    /// request is held to the same time.
    pub head: Duration,
    /// Counted from the last bytes of a response the client took, while there are more for it.
    pub unread: Duration,
}

impl Patience {
    pub const PUBLIC: Patience = Patience {
        head: Duration::from_secs(30),
        unread: RESPONSE_IDLE,
    };
    pub const CONTROL: Patience = Patience {
        head: Duration::from_secs(10),
        unread: RESPONSE_IDLE,
    };
}

pub(super) fn unacknowledged(socket: &impl AsRawFd) -> Option<usize> {
    #[cfg(target_os = "macos")]
    fn ask(socket: RawFd, held: &mut libc::c_int) -> libc::c_int {
        let mut size = size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: the option fills one `c_int`, which `held` is and `size` says.
        unsafe {
            libc::getsockopt(
                socket,
                libc::SOL_SOCKET,
                libc::SO_NWRITE,
                std::ptr::from_mut(held).cast(),
                &mut size,
            )
        }
    }
    #[cfg(target_os = "linux")]
    fn ask(socket: RawFd, held: &mut libc::c_int) -> libc::c_int {
        // SAFETY: the request fills one `c_int`, which `held` is.
        unsafe { libc::ioctl(socket, libc::TIOCOUTQ, held) }
    }
    let mut held = 0;
    (ask(socket.as_raw_fd(), &mut held) == 0)
        .then(|| usize::try_from(held).ok())
        .flatten()
}

struct Blocked {
    untaken: Option<usize>,
    took_at: Instant,
    look: Pin<Box<Sleep>>,
}

pub(super) struct Patient<L: Source> {
    stream: L::Io,
    unread: Duration,
    stopping: watch::Receiver<Option<Instant>>,
    blocked: Option<Blocked>,
}

impl<L: Source> Patient<L> {
    pub fn new(
        stream: L::Io,
        unread: Duration,
        stopping: watch::Receiver<Option<Instant>>,
    ) -> Patient<L> {
        Patient {
            stream,
            unread,
            stopping,
            blocked: None,
        }
    }

    fn judged(
        &mut self,
        context: &mut Context<'_>,
        wrote: Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        if wrote.is_ready() {
            self.blocked = None;
            return wrote;
        }
        let now = Instant::now();
        let untaken = L::untaken(&self.stream);
        let blocked = self.blocked.get_or_insert_with(|| Blocked {
            untaken,
            took_at: now,
            look: Box::pin(sleep(LOOK_EVERY)),
        });
        if untaken < blocked.untaken {
            blocked.untaken = untaken;
            blocked.took_at = now;
        }
        let stop = *self.stopping.borrow();
        let mut ends = blocked.took_at + self.unread;
        if let Some(stop) = stop {
            ends = ends.min(blocked.took_at.max(stop) + AT_STOP);
        }
        if ends <= now {
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        blocked.look.as_mut().reset(ends.min(now + LOOK_EVERY));
        if blocked.look.as_mut().poll(context).is_ready() {
            context.waker().wake_by_ref();
        }
        Poll::Pending
    }
}

impl<L: Source> AsyncRead for Patient<L> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(context, into)
    }
}

impl<L: Source> AsyncWrite for Patient<L> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let wrote = Pin::new(&mut self.stream).poll_write(context, bytes);
        self.judged(context, wrote)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        parts: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let wrote = Pin::new(&mut self.stream).poll_write_vectored(context, parts);
        self.judged(context, wrote)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    // Neither waits on the reader: tokio 1.54's TCP and Unix streams answer both at once.
    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}
