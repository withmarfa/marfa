//! The bytes of the requests each credential has in memory at once. A body that is written to disk
//! as it arrives isn't one, and an inbound delivery is counted by `inbound`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::refusal::{Code, Refusal, Result};

/// Four bulk writes of the largest size the settings start with.
pub const HELD_BYTES: u32 = 64 * 1024 * 1024;
const RETRY_AFTER_SECONDS: i64 = 5;

type Rooms = Arc<Mutex<HashMap<String, Arc<Semaphore>>>>;

#[derive(Default)]
pub struct Bodies(Rooms);

struct Place {
    rooms: Rooms,
    holder: String,
    room: Option<Arc<Semaphore>>,
}

/// Gives its bytes back when it is dropped, before it leaves its place.
pub struct Held {
    _bytes: OwnedSemaphorePermit,
    _place: Place,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut rooms = self.rooms.lock().unwrap_or_else(PoisonError::into_inner);
        self.room = None;
        if rooms
            .get(&self.holder)
            .is_some_and(|room| Arc::strong_count(room) == 1)
        {
            rooms.remove(&self.holder);
        }
    }
}

impl Bodies {
    fn place(&self, holder: &str) -> (Place, Arc<Semaphore>) {
        let mut rooms = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let room = rooms
            .entry(holder.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(HELD_BYTES as usize)))
            .clone();
        let place = Place {
            rooms: self.0.clone(),
            holder: holder.to_string(),
            room: Some(room.clone()),
        };
        (place, room)
    }

    /// Waits its turn behind the holder's earlier requests. A body larger than the holder may have
    /// takes all of it, so it is held once nothing else is.
    pub async fn hold(&self, holder: &str, bytes: usize, within: Duration) -> Result<Held> {
        let bytes = u32::try_from(bytes).unwrap_or(u32::MAX).min(HELD_BYTES);
        let (place, room) = self.place(holder);
        match tokio::time::timeout(within, room.acquire_many_owned(bytes)).await {
            Ok(Ok(permit)) => Ok(Held {
                _bytes: permit,
                _place: place,
            }),
            _ => Err(Refusal::new(
                Code::RateLimited,
                "This credential's other requests take all the memory the server gives it. Send fewer large requests at once.",
            )
            .with_detail("retry_after_seconds", RETRY_AFTER_SECONDS)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    use super::*;

    const ALL: usize = HELD_BYTES as usize;
    const LONG: Duration = Duration::from_secs(600);

    fn asked<F: Future<Output = Result<Held>>>(hold: std::pin::Pin<&mut F>) -> Option<Held> {
        match hold.poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(held) => Some(held.unwrap()),
            Poll::Pending => None,
        }
    }

    #[tokio::test]
    async fn a_body_past_what_a_holder_may_have_waits_its_turn_and_no_other_holder_does() {
        let bodies = Bodies::default();
        let first = bodies.hold("a", ALL - 10, LONG).await.unwrap();
        let mut large = pin!(bodies.hold("a", 20, LONG));
        assert!(asked(large.as_mut()).is_none());
        let mut small = pin!(bodies.hold("a", 5, LONG));
        assert!(
            asked(small.as_mut()).is_none(),
            "it is behind the large one"
        );
        let other = bodies.hold("b", ALL, LONG).await.unwrap();
        drop(first);
        let large = asked(large.as_mut()).unwrap();
        let small = asked(small.as_mut()).unwrap();
        drop((large, small, other));
        assert!(bodies.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_body_larger_than_a_holder_may_have_is_held_alone() {
        let bodies = Bodies::default();
        let whole = bodies.hold("a", 9 * ALL, LONG).await.unwrap();
        let mut next = pin!(bodies.hold("a", 1, LONG));
        assert!(asked(next.as_mut()).is_none());
        drop(whole);
        assert!(asked(next.as_mut()).is_some());
    }

    #[tokio::test]
    async fn a_wait_that_runs_out_is_refused_and_one_given_up_leaves_no_trace() {
        let bodies = Bodies::default();
        let first = bodies.hold("a", ALL, LONG).await.unwrap();
        let soon = Duration::from_millis(20);
        let refused = bodies.hold("a", 1, soon).await.err().unwrap();
        assert_eq!(refused.code, Code::RateLimited);
        assert_eq!(refused.details.unwrap()["retry_after_seconds"], 5);
        {
            let mut given_up = pin!(bodies.hold("a", ALL, LONG));
            assert!(asked(given_up.as_mut()).is_none());
        }
        drop(first);
        assert!(bodies.0.lock().unwrap().is_empty());
        drop(bodies.hold("a", ALL, LONG).await.unwrap());
    }
}
