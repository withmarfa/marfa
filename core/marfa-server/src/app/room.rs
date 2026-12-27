//! The memory each credential's requests hold at once: the bodies it sent, and the answers and
//! events it has yet to take. What is written to disk or read from it as it passes isn't held.

use std::any::Any;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Four bulk writes of the largest size the settings start with, and sixteen pages.
pub const ROOM_BYTES: usize = 64 * 1024 * 1024;
/// What isn't counted, so that a small request never waits behind large ones.
pub const SMALL_BYTES: usize = 64 * 1024;

type Holders = Arc<Mutex<HashMap<String, Arc<Semaphore>>>>;

#[derive(Default)]
pub struct Rooms(Holders);

struct Place {
    holders: Holders,
    holder: String,
    room: Option<Arc<Semaphore>>,
}

/// Gives its bytes back when it is dropped, before it leaves its place.
pub struct Held {
    bytes: OwnedSemaphorePermit,
    place: Place,
}

fn permits(bytes: usize) -> u32 {
    u32::try_from(bytes.min(ROOM_BYTES)).unwrap_or(u32::MAX)
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut holders = self.holders.lock().unwrap_or_else(PoisonError::into_inner);
        self.room = None;
        if holders
            .get(&self.holder)
            .is_some_and(|room| Arc::strong_count(room) == 1)
        {
            holders.remove(&self.holder);
        }
    }
}

impl Rooms {
    fn place(&self, holder: &str) -> (Place, Arc<Semaphore>) {
        let mut holders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let room = holders
            .entry(holder.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(ROOM_BYTES)))
            .clone();
        let place = Place {
            holders: self.0.clone(),
            holder: holder.to_string(),
            room: Some(room.clone()),
        };
        (place, room)
    }

    pub async fn hold(&self, holder: &str, bytes: usize, within: Duration) -> Option<Held> {
        tokio::time::timeout(within, self.wait(holder, bytes))
            .await
            .ok()?
    }

    /// Waits its turn behind what the holder asked for before. More than the whole room takes all
    /// of it, so it is held once nothing else is. No room is ever closed, which `None` would say.
    pub async fn wait(&self, holder: &str, bytes: usize) -> Option<Held> {
        let (place, room) = self.place(holder);
        let bytes = room.acquire_many_owned(permits(bytes)).await.ok()?;
        Some(Held { bytes, place })
    }

    /// Holds only where there is room now and nothing waits for it.
    pub fn take(&self, holder: &str, bytes: usize) -> Option<Held> {
        let (place, room) = self.place(holder);
        let bytes = room.try_acquire_many_owned(permits(bytes)).ok()?;
        Some(Held { bytes, place })
    }
}

impl Held {
    /// Gives back all but `bytes`, or takes as much of what is missing as there is room for.
    pub fn resize(&mut self, bytes: usize) {
        let (held, wanted) = (self.bytes.num_permits(), bytes.min(ROOM_BYTES));
        if held > wanted {
            drop(self.bytes.split(held - wanted));
        } else if let Some(more) = self.more(wanted - held) {
            self.bytes.merge(more.bytes);
        }
    }

    /// As much of `bytes` as there is room for now, held apart.
    pub fn more(&self, bytes: usize) -> Option<Held> {
        let room = self.place.room.as_ref()?;
        let bytes = permits(bytes.min(room.available_permits()));
        let taken = room.clone().try_acquire_many_owned(bytes).ok()?;
        Some(Held {
            bytes: taken,
            place: Place {
                holders: self.place.holders.clone(),
                holder: self.place.holder.clone(),
                room: Some(room.clone()),
            },
        })
    }
}

struct Leaving<T> {
    data: Bytes,
    _held: T,
}

impl<T> AsRef<[u8]> for Leaving<T> {
    fn as_ref(&self) -> &[u8] {
        &self.data
    }
}

// Hyper 1.x lets go of a body once it has the last frame, and of a frame once it is written, so
// the room goes with the frame.
pub fn leaving(data: Bytes, held: impl Send + 'static) -> Bytes {
    Bytes::from_owner(Leaving { data, _held: held })
}

type Carried = Arc<dyn Any + Send + Sync>;

tokio::task_local! {
    static CARRIED: Carried;
}

/// Runs `work` with the room its body takes. A read or write of the database it starts keeps the
/// room until it is done with what it was given, since it can outlast a client that leaves.
pub async fn carrying<F: Future>(held: impl Any + Send + Sync, work: F) -> F::Output {
    CARRIED.scope(Arc::new(held), work).await
}

pub fn carried() -> Option<Carried> {
    CARRIED.try_with(Clone::clone).ok()
}

#[cfg(test)]
mod tests {
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::*;

    const LONG: Duration = Duration::from_secs(600);

    fn polled<F: Future>(work: std::pin::Pin<&mut F>) -> Option<F::Output> {
        match work.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(done) => Some(done),
            Poll::Pending => None,
        }
    }

    #[tokio::test]
    async fn what_passes_a_holders_room_waits_its_turn_and_no_other_holder_does() {
        let rooms = Rooms::default();
        let first = rooms.take("a", ROOM_BYTES - 10).unwrap();
        let mut large = pin!(rooms.hold("a", 20, LONG));
        assert!(polled(large.as_mut()).is_none());
        let mut small = pin!(rooms.hold("a", 5, LONG));
        assert!(
            polled(small.as_mut()).is_none(),
            "it is behind the large one"
        );
        assert!(rooms.take("a", 1).is_none(), "so is what doesn't wait");
        let other = rooms.take("b", ROOM_BYTES).unwrap();
        drop(first);
        let large = polled(large.as_mut()).unwrap();
        let small = polled(small.as_mut()).unwrap();
        drop((large, small, other));
        assert!(rooms.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn more_than_the_whole_room_is_held_alone() {
        let rooms = Rooms::default();
        let whole = rooms.hold("a", 9 * ROOM_BYTES, LONG).await.unwrap();
        let mut next = pin!(rooms.hold("a", 1, LONG));
        assert!(polled(next.as_mut()).is_none());
        drop(whole);
        assert!(polled(next.as_mut()).unwrap().is_some());
    }

    #[tokio::test]
    async fn a_wait_that_runs_out_holds_nothing_and_one_given_up_leaves_no_trace() {
        let rooms = Rooms::default();
        let first = rooms.take("a", ROOM_BYTES).unwrap();
        let soon = Duration::from_millis(20);
        assert!(rooms.hold("a", 1, soon).await.is_none());
        {
            let mut given_up = pin!(rooms.hold("a", ROOM_BYTES, LONG));
            assert!(polled(given_up.as_mut()).is_none());
        }
        drop(first);
        assert!(rooms.0.lock().unwrap().is_empty());
        assert!(rooms.take("a", ROOM_BYTES).is_some());
    }

    #[test]
    fn what_is_held_shrinks_to_what_it_needs_and_grows_only_as_far_as_there_is_room() {
        let rooms = Rooms::default();
        let free = |bytes| rooms.take("a", bytes).is_some();
        let mut held = rooms.take("a", 100).unwrap();
        held.resize(40);
        assert!(free(ROOM_BYTES - 40) && !free(ROOM_BYTES - 39));
        held.resize(90);
        assert!(free(ROOM_BYTES - 90) && !free(ROOM_BYTES - 89));
        let other = rooms.take("a", ROOM_BYTES - 100).unwrap();
        held.resize(200);
        assert!(!free(1));
        drop(other);
        assert!(free(ROOM_BYTES - 100) && !free(ROOM_BYTES - 99));
        let more = held.more(ROOM_BYTES).unwrap();
        assert!(!free(1));
        drop((held, more));
        assert!(rooms.0.lock().unwrap().is_empty());
    }
}
