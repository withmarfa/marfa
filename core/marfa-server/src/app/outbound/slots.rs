use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::sync::watch;

use super::fair::{AtDeadline, Held, Joined, Pool};

pub const BOUND: Duration = Duration::from_secs(3);

/// Half of the sender's 64 attempts: a lookup is only the first part of an attempt.
const DELIVERY_TOTAL: usize = 32;
/// Half of the sender's 8 attempts for a maker, so eight makers fill the lane as they fill the sender.
const DELIVERY_PER_MAKER: usize = 4;
const REGISTRATION_TOTAL: usize = 8;
const REGISTRATION_PER_MAKER: usize = 2;
const CLIENT_DOCUMENT_TOTAL: usize = 4;
const OWNER_CLIENT_DOCUMENT_TOTAL: usize = 1;
const FILE_FETCH_TOTAL: usize = 4;
const FILE_FETCH_PER_MAKER: usize = 2;
const RELEASE_TOTAL: usize = 1;
const SIGN_IN_ADDRESS_TOTAL: usize = 2;
const CLOUD_TOTAL: usize = 1;
const CONNECTOR_SIGN_IN_TOTAL: usize = 2;

#[derive(Clone, Copy, Debug)]
pub enum Asker<'a> {
    Delivery(&'a str),
    Registration(&'a str),
    ClientDocument,
    OwnerClientDocument,
    FileFetch(&'a str),
    Release,
    SignInAddress,
    Cloud,
    ConnectorSignIn,
}

pub(super) struct Lane {
    pool: Arc<Pool>,
    pub(super) patient: bool,
}

impl Lane {
    pub(super) fn new(total: usize, per_maker: Option<usize>, patient: bool) -> Lane {
        Lane {
            pool: Pool::new(total, per_maker),
            patient,
        }
    }

    pub(super) async fn take(&self, maker: Option<&str>, wait: Duration) -> Option<Held> {
        let mut place = match self.pool.join(maker.unwrap_or_default()) {
            Joined::Held(held) => return Some(held),
            Joined::Queued(place) => place,
        };
        let mut deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Ok(held) = tokio::time::timeout_at(deadline, &mut place).await {
                return Some(held);
            }
            match place.at_deadline(!self.patient) {
                AtDeadline::Served(held) => return Some(held),
                AtDeadline::Left => return None,
                AtDeadline::Stays => deadline += wait,
            }
        }
    }

    fn share_is_free(&self, maker: &str) -> bool {
        self.pool.has_room(maker)
    }

    #[cfg(test)]
    pub(super) fn free(&self) -> usize {
        self.pool.free()
    }
}

// Taken at once or not at all.
pub struct Places(Arc<Pool>);

impl Places {
    pub fn new(total: usize, per_maker: usize) -> Places {
        Places(Pool::new(total, Some(per_maker)))
    }

    pub fn take(&self, maker: &str) -> Option<Held> {
        match self.0.join(maker) {
            Joined::Held(held) => Some(held),
            Joined::Queued(_) => None,
        }
    }
}

pub fn deliveries_released() -> watch::Receiver<u64> {
    DELIVERY.pool.released()
}

pub fn delivery_share_is_free(maker: &str) -> bool {
    DELIVERY.share_is_free(maker)
}

static DELIVERY: LazyLock<Lane> =
    LazyLock::new(|| Lane::new(DELIVERY_TOTAL, Some(DELIVERY_PER_MAKER), true));
static REGISTRATION: LazyLock<Lane> =
    LazyLock::new(|| Lane::new(REGISTRATION_TOTAL, Some(REGISTRATION_PER_MAKER), false));
static CLIENT_DOCUMENT: LazyLock<Lane> =
    LazyLock::new(|| Lane::new(CLIENT_DOCUMENT_TOTAL, None, false));
static OWNER_CLIENT_DOCUMENT: LazyLock<Lane> =
    LazyLock::new(|| Lane::new(OWNER_CLIENT_DOCUMENT_TOTAL, None, false));
static FILE_FETCH: LazyLock<Lane> =
    LazyLock::new(|| Lane::new(FILE_FETCH_TOTAL, Some(FILE_FETCH_PER_MAKER), false));
static RELEASE: LazyLock<Lane> = LazyLock::new(|| Lane::new(RELEASE_TOTAL, None, false));
static SIGN_IN_ADDRESS: LazyLock<Lane> =
    LazyLock::new(|| Lane::new(SIGN_IN_ADDRESS_TOTAL, None, false));
static CLOUD: LazyLock<Lane> = LazyLock::new(|| Lane::new(CLOUD_TOTAL, None, false));
static CONNECTOR_SIGN_IN: LazyLock<Lane> =
    LazyLock::new(|| Lane::new(CONNECTOR_SIGN_IN_TOTAL, None, false));

impl<'a> Asker<'a> {
    pub(super) fn lane(self) -> &'static Lane {
        match self {
            Asker::Delivery(_) => &DELIVERY,
            Asker::Registration(_) => &REGISTRATION,
            Asker::ClientDocument => &CLIENT_DOCUMENT,
            Asker::OwnerClientDocument => &OWNER_CLIENT_DOCUMENT,
            Asker::FileFetch(_) => &FILE_FETCH,
            Asker::Release => &RELEASE,
            Asker::SignInAddress => &SIGN_IN_ADDRESS,
            Asker::Cloud => &CLOUD,
            Asker::ConnectorSignIn => &CONNECTOR_SIGN_IN,
        }
    }

    pub(super) fn maker(self) -> Option<&'a str> {
        match self {
            Asker::Delivery(maker) | Asker::Registration(maker) | Asker::FileFetch(maker) => {
                Some(maker)
            }
            Asker::ClientDocument
            | Asker::OwnerClientDocument
            | Asker::Release
            | Asker::SignInAddress
            | Asker::Cloud
            | Asker::ConnectorSignIn => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_slot_given_back_is_counted_for_whoever_waits() {
        let lane = Lane::new(1, Some(1), false);
        let released = lane.pool.released();
        let slot = lane.take(Some("a"), BOUND).await.unwrap();
        assert_eq!(*released.borrow(), 0);
        drop(slot);
        assert_eq!(*released.borrow(), 1);
    }

    #[tokio::test]
    async fn a_makers_share_is_free_once_its_slots_are_back() {
        let lane = Lane::new(4, Some(1), true);
        assert!(lane.share_is_free("a"));
        let slot = lane.take(Some("a"), BOUND).await.unwrap();
        assert!(!lane.share_is_free("a"));
        assert!(lane.share_is_free("b"));
        drop(slot);
        assert!(lane.share_is_free("a"));
    }

    #[tokio::test]
    async fn a_patient_lane_waits_past_its_bound_for_the_pool_while_the_maker_has_room() {
        const WAIT: Duration = Duration::from_millis(20);
        let lane = Arc::new(Lane::new(1, Some(4), true));
        let other = lane.take(Some("other"), WAIT).await.unwrap();
        let waiting = {
            let lane = lane.clone();
            tokio::spawn(async move { lane.take(Some("a"), WAIT).await.is_some() })
        };
        tokio::time::sleep(WAIT * 8).await;
        assert!(!waiting.is_finished());
        drop(other);
        assert!(waiting.await.unwrap());
    }
}
