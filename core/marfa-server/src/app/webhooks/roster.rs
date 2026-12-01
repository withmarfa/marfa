//! New attention entries sent from memory while the database fails, to the subscriptions the
//! last committed state let hear them. Nothing here is recorded, so nothing can be redelivered.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use arc_swap::ArcSwap;
use serde_json::{Map, Value};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use url::Url;

use super::send::{ATTEMPT_BOUND, signature};
use super::store;
use crate::app::App;
use crate::app::access::{Listener, attention_listeners};
use crate::app::attention::RAISED;
use crate::app::outbound::{self, Asker, Outcome, Outgoing, Reach};
use crate::settings::registry::ALLOW_PRIVATE_ADDRESSES;

/// Entries waiting to be sent; one past this is dropped.
const QUEUE: usize = 16;
/// The waits before each attempt after the first.
const WAITS: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(40),
];

/// How many times in a row one attempt signs again for a replaced secret before it counts as
/// tried.
const CHANGES: usize = 4;

/// How long a send waits for the list to follow the last commit; a list that cannot be read
/// in that time is used as it last stood.
const CATCH_UP: Duration = Duration::from_secs(2);

/// Called once the entry is handed to a subscription's send, and dropped uncalled when it is not.
pub type Handed = Box<dyn FnOnce() + Send>;

#[derive(Debug)]
pub struct Roster {
    listeners: ArcSwap<Vec<Listener>>,
    /// The commit count the list was read after.
    read_after: watch::Sender<u64>,
    queue: OnceLock<mpsc::Sender<(Value, Handed)>>,
}

impl Default for Roster {
    fn default() -> Roster {
        Roster {
            listeners: ArcSwap::default(),
            read_after: watch::Sender::new(0),
            queue: OnceLock::new(),
        }
    }
}

/// Follows the committed subscriptions, and sends what `tell` queues.
pub fn start(app: &Arc<App>) {
    let (queue, waiting) = mpsc::channel(QUEUE);
    if app.webhooks.roster.queue.set(queue).is_err() {
        return;
    }
    tokio::spawn(follow(app.clone()));
    tokio::spawn(send_queued(app.clone(), waiting));
}

/// Queues a new entry, its `attention` as an `attention.raised` event carries it.
pub fn tell(app: &App, attention: Value, handed: Handed) {
    let Some(queue) = app.webhooks.roster.queue.get() else {
        tracing::warn!("An attention entry was not sent from memory: the sender has not started");
        return;
    };
    if queue.try_send((attention, handed)).is_err() {
        tracing::warn!("An attention entry was not sent from memory: too many were waiting");
    }
}

/// A list that cannot be read stays as it last stood, so a failing database does not empty it.
async fn follow(app: Arc<App>) {
    let mut commits = app.db.commits();
    let mut stopping = app.stopping();
    loop {
        let count = *commits.borrow_and_update();
        let at = app.clock.stamp();
        let read = app
            .db
            .read(move |tx| Ok(attention_listeners(tx, store::active(tx)?, &at)))
            .await;
        match read {
            Ok(listeners) => {
                app.webhooks.roster.listeners.store(Arc::new(listeners));
                app.webhooks.roster.read_after.send_replace(count);
            }
            Err(refused) => {
                tracing::warn!(error = %refused, "The webhooks for attention could not be read");
            }
        }
        tokio::select! {
            changed = commits.changed() => if changed.is_err() { return },
            () = stopped(&mut stopping) => return,
        }
    }
}

async fn stopped(stopping: &mut watch::Receiver<bool>) {
    let _ = stopping.wait_for(|stopping| *stopping).await;
}

async fn send_queued(app: Arc<App>, mut waiting: mpsc::Receiver<(Value, Handed)>) {
    let mut stopping = app.stopping();
    loop {
        let (attention, handed) = tokio::select! {
            next = waiting.recv() => match next {
                Some(next) => next,
                None => return,
            },
            () = stopped(&mut stopping) => return,
        };
        caught_up(&app).await;
        let listeners = app.webhooks.roster.listeners.load_full();
        if listeners.is_empty() {
            tracing::info!("An attention entry was not sent from memory: no webhook could hear it");
            continue;
        }
        handed();
        let mut sending = JoinSet::new();
        for listener in listeners.iter() {
            sending.spawn(deliver(app.clone(), listener.clone(), attention.clone()));
        }
        let (mut delivered, mut undelivered) = (0u32, 0u32);
        while let Some(done) = sending.join_next().await {
            if matches!(done, Ok(true)) {
                delivered += 1;
            } else {
                undelivered += 1;
            }
        }
        let reference = attention["reference"].as_str().unwrap_or_default();
        tracing::info!(
            reference,
            delivered,
            undelivered,
            "An attention entry was sent from memory"
        );
    }
}

/// Waits for the list to follow what has been committed by now.
async fn caught_up(app: &App) {
    let committed = *app.db.commits().borrow();
    let mut read_after = app.webhooks.roster.read_after.subscribe();
    let caught_up = read_after.wait_for(|count| *count >= committed);
    let _ = tokio::time::timeout(CATCH_UP, caught_up).await;
}

enum Tried {
    Delivered,
    Again,
    Given,
    /// The secret was replaced after the request was signed, and nothing was sent.
    Changed,
}

/// One delivery, under one id, over a few attempts.
async fn deliver(app: Arc<App>, listener: Listener, attention: Value) -> bool {
    deliver_after(&app, &listener, &attention, &WAITS).await
}

async fn deliver_after(
    app: &App,
    listener: &Listener,
    attention: &Value,
    waits: &[Duration],
) -> bool {
    let delivery_id = uuid::Uuid::now_v7().to_string();
    let mut stopping = app.stopping();
    for attempt in 0..=waits.len() {
        if let Some(wait) = attempt.checked_sub(1).and_then(|index| waits.get(index)) {
            tokio::select! {
                () = tokio::time::sleep(*wait) => {}
                () = stopped(&mut stopping) => return false,
            }
        }
        let mut changes = 0;
        loop {
            match once(app, listener, attention, &delivery_id).await {
                Tried::Delivered => return true,
                Tried::Given => return false,
                Tried::Changed if changes < CHANGES => changes += 1,
                Tried::Again | Tried::Changed => break,
            }
        }
    }
    false
}

/// The listener as the list now holds it, where it stands as it did when the attempt began: the
/// same maker and address and its key not past its expiry. Its secret may have been replaced.
fn standing(app: &App, listener: &Listener) -> Option<Listener> {
    let now_ms = app.clock.now_ms();
    if listener.expires_at.is_some_and(|end| end.ms() <= now_ms) {
        return None;
    }
    let listeners = app.webhooks.roster.listeners.load();
    let held = listeners
        .iter()
        .find(|held| held.webhook_id == listener.webhook_id)?;
    let unchanged = Listener {
        secret: held.secret.clone(),
        ..listener.clone()
    };
    (*held == unchanged).then(|| held.clone())
}

async fn once(app: &App, listener: &Listener, attention: &Value, delivery_id: &str) -> Tried {
    caught_up(app).await;
    let Some(signing) = standing(app, listener) else {
        return Tried::Given;
    };
    let Ok(url) = Url::parse(&listener.url) else {
        return Tried::Given;
    };
    let private_allowed = app.settings.live().get(ALLOW_PRIVATE_ADDRESSES);
    let maker = super::slot_key(&listener.maker);
    let targets = match outbound::reach(&app.faults, &url, private_allowed, Asker::Delivery(&maker))
        .await
    {
        Reach::Targets(targets) => targets,
        Reach::Unresolved | Reach::NoSlot => return Tried::Again,
        Reach::NotPublic => {
            tracing::warn!(
                "An attention entry was not sent from memory: the receiver's address is not public"
            );
            return Tried::Given;
        }
    };
    let mut body = Map::new();
    body.insert("event_type".into(), RAISED.into());
    body.insert("attention".into(), attention.clone());
    body.insert("delivery_id".into(), delivery_id.into());
    body.insert("delivered_at".into(), app.clock.stamp().into());
    let Ok(printed) = marfa_rules::number::to_vec(&Value::Object(body)) else {
        return Tried::Given;
    };
    let Ok(signed) = signature(
        &signing.secret,
        app.clock.now_ms().div_euclid(1_000),
        &printed,
    ) else {
        return Tried::Given;
    };
    let headers = [
        ("x-marfa-signature", signed),
        ("x-marfa-event-type", RAISED.to_string()),
    ];
    let outgoing = Outgoing {
        headers: &headers,
        body: String::from_utf8_lossy(&printed).into_owned(),
    };
    let signing = &signing;
    // The list as it stands: a wait here would take from the bound the answer needs.
    let check = || async move {
        match standing(app, listener) {
            Some(now) if now.secret == signing.secret => Ok(()),
            Some(_) => Err(Tried::Changed),
            None => Err(Tried::Given),
        }
    };
    match outbound::post(&url, &targets, outgoing, ATTEMPT_BOUND, check).await {
        Ok(Outcome::Answered { status, .. }) => match status {
            200..=299 => Tried::Delivered,
            408 | 429 | 500.. | 100..=199 => Tried::Again,
            _ => Tried::Given,
        },
        Ok(Outcome::Unreachable | Outcome::TimedOut) => Tried::Again,
        Err(refused) => refused,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::super::started;
    use super::*;
    use crate::app::access::Maker;
    use crate::db::Write;

    /// Counts how often a told entry was handed to a send, and how often it was dropped unsent.
    #[derive(Clone, Default)]
    struct Counts {
        handed: Arc<AtomicUsize>,
        dropped: Arc<AtomicUsize>,
    }

    struct Guard {
        counts: Counts,
        handed: bool,
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let count = if self.handed {
                &self.counts.handed
            } else {
                &self.counts.dropped
            };
            count.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Counts {
        fn told(&self) -> Handed {
            let guard = Guard {
                counts: self.clone(),
                handed: false,
            };
            Box::new(move || {
                let mut guard = guard;
                guard.handed = true;
            })
        }

        fn read(&self) -> (usize, usize) {
            (
                self.handed.load(Ordering::SeqCst),
                self.dropped.load(Ordering::SeqCst),
            )
        }

        async fn settled(&self) -> (usize, usize) {
            for _ in 0..200 {
                let read = self.read();
                if read != (0, 0) {
                    return read;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            self.read()
        }
    }

    fn entry() -> Value {
        serde_json::json!({ "kind": "fault", "reference": "database:job backup" })
    }

    #[tokio::test]
    async fn an_entry_past_a_full_queue_is_dropped_unsent() {
        let (_dir, app) = started().await;
        let (queue, _waiting) = mpsc::channel(QUEUE);
        app.webhooks.roster.queue.set(queue).unwrap();
        let counts = Counts::default();
        for _ in 0..QUEUE {
            tell(&app, entry(), counts.told());
        }
        assert_eq!(counts.read(), (0, 0));
        tell(&app, entry(), counts.told());
        assert_eq!(counts.read(), (0, 1));
    }

    #[tokio::test]
    async fn an_entry_told_before_the_sender_starts_is_dropped_unsent() {
        let (_dir, app) = started().await;
        let counts = Counts::default();
        tell(&app, entry(), counts.told());
        assert_eq!(counts.read(), (0, 1));
    }

    #[tokio::test]
    async fn a_sender_started_while_reads_fail_has_no_list_and_drops_the_entry_unsent() {
        let (_dir, app) = started().await;
        app.faults.set("refuse:read", None).unwrap();
        start(&app);
        let counts = Counts::default();
        tell(&app, entry(), counts.told());
        assert_eq!(counts.settled().await, (0, 1));

        // The witness: with a list, the same entry is handed to a send.
        app.webhooks.roster.listeners.store(Arc::new(vec![Listener {
            webhook_id: "w".into(),
            maker: Maker::Key("k".into()),
            url: "http://127.0.0.1:9/hook".into(),
            secret: "s".into(),
            expires_at: None,
        }]));
        let counts = Counts::default();
        tell(&app, entry(), counts.told());
        assert_eq!(counts.settled().await, (1, 0));
    }

    async fn allowed(app: &App) {
        app.db
            .write(Write::own(), |tx| {
                Ok(tx.execute(
                    "INSERT INTO settings (key, value) VALUES ('allow_private_addresses', 'true')",
                    [],
                )?)
            })
            .await
            .unwrap();
        let rows = app.db.read(crate::app::stored::rows).await.unwrap();
        app.settings.apply_stored(&rows);
    }

    /// Answers each request read with the next status after `wait`, keeping what it read.
    async fn answering(
        listener: tokio::net::TcpListener,
        statuses: Vec<u16>,
        wait: Duration,
        requests: Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0u8; 1024];
            while !seen.ends_with(b"}") {
                match stream.read(&mut chunk).await {
                    Ok(read) if read > 0 => seen.extend_from_slice(&chunk[..read]),
                    _ => break,
                }
            }
            if !seen.ends_with(b"}") {
                continue;
            }
            let nth = {
                let mut requests = requests.lock().unwrap();
                requests.push(String::from_utf8_lossy(&seen).into_owned());
                requests.len() - 1
            };
            let status = statuses.get(nth).copied().unwrap_or(204);
            tokio::time::sleep(wait).await;
            let _ = stream
                .write_all(format!("HTTP/1.1 {status} X\r\ncontent-length: 0\r\n\r\n").as_bytes())
                .await;
        }
    }

    fn signed_with(request: &str, secret: &str) -> bool {
        let (head, body) = request.split_once("\r\n\r\n").unwrap();
        let signed = head
            .lines()
            .find_map(|line| line.strip_prefix("x-marfa-signature: "))
            .unwrap();
        let at: i64 = signed[2..signed.find(',').unwrap()].parse().unwrap();
        signed == signature(secret, at, body.as_bytes()).unwrap()
    }

    fn held(url: String) -> Listener {
        Listener {
            webhook_id: "w".into(),
            maker: Maker::Key("k".into()),
            url,
            secret: "the old secret".into(),
            expires_at: None,
        }
    }

    #[tokio::test]
    async fn a_secret_replaced_during_the_last_attempts_lookup_is_signed_again_at_once() {
        let (_dir, app) = started().await;
        allowed(&app).await;
        let receiver = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = receiver.local_addr().unwrap().port();
        let old = held(format!("http://localhost:{port}/hook"));
        let new = Listener {
            secret: "the new secret".into(),
            ..old.clone()
        };
        app.webhooks
            .roster
            .listeners
            .store(Arc::new(vec![old.clone()]));
        app.webhooks.roster.read_after.send_replace(u64::MAX);
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        tokio::spawn(answering(
            receiver,
            vec![503, 503, 503],
            Duration::ZERO,
            requests.clone(),
        ));
        let waits = [Duration::from_millis(400); 3];
        let (sending_app, sending) = (app.clone(), old.clone());
        let sending =
            tokio::spawn(
                async move { deliver_after(&sending_app, &sending, &entry(), &waits).await },
            );
        while requests.lock().unwrap().len() < 3 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The fourth attempt's lookup is held while the secret is replaced.
        app.faults
            .set("resolve:localhost", Some("stall:1000"))
            .unwrap();
        while app.faults.list()[0].fired == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        app.webhooks.roster.listeners.store(Arc::new(vec![new]));
        app.faults.clear(None);
        assert!(sending.await.unwrap(), "the last attempt was not lost");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 4);
        assert!(signed_with(&requests[3], "the new secret"));
    }

    #[tokio::test]
    async fn a_delivery_the_receiver_takes_after_the_list_was_behind_is_not_sent_again() {
        let (_dir, app) = started().await;
        allowed(&app).await;
        let receiver = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let listener = held(format!("http://{}/hook", receiver.local_addr().unwrap()));
        app.webhooks
            .roster
            .listeners
            .store(Arc::new(vec![listener.clone()]));
        // The list is behind the commits, so a wait for it runs its whole time; the receiver
        // answers within the bound, but not within what is left of it after such a wait.
        assert!(*app.db.commits().borrow() > 0);
        app.webhooks.roster.read_after.send_replace(0);
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        tokio::spawn(answering(
            receiver,
            vec![204],
            ATTEMPT_BOUND - Duration::from_millis(1_500),
            requests.clone(),
        ));
        let tried = once(&app, &listener, &entry(), "delivery").await;
        assert!(matches!(tried, Tried::Delivered));
        assert_eq!(requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_replaced_secret_signs_the_attempts_that_follow() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let (_dir, app) = started().await;
        let receiver = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook", receiver.local_addr().unwrap());
        app.db
            .write(Write::own(), |tx| {
                Ok(tx.execute(
                    "INSERT INTO settings (key, value) VALUES ('allow_private_addresses', 'true')",
                    [],
                )?)
            })
            .await
            .unwrap();
        let rows = app.db.read(crate::app::stored::rows).await.unwrap();
        app.settings.apply_stored(&rows);
        let held = Listener {
            webhook_id: "w".into(),
            maker: Maker::Key("k".into()),
            url,
            secret: "the old secret".into(),
            expires_at: None,
        };
        let replaced = Listener {
            secret: "the new secret".into(),
            ..held.clone()
        };
        app.webhooks
            .roster
            .listeners
            .store(Arc::new(vec![replaced]));
        app.webhooks.roster.read_after.send_replace(u64::MAX);
        let served = tokio::spawn(async move {
            let (mut stream, _) = receiver.accept().await.unwrap();
            let mut seen = Vec::new();
            let mut chunk = [0u8; 1024];
            while !seen.ends_with(b"}") {
                let read = stream.read(&mut chunk).await.unwrap();
                assert!(read > 0);
                seen.extend_from_slice(&chunk[..read]);
            }
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
            String::from_utf8(seen).unwrap()
        });
        // An attempt that began before the replacement, as a retry does.
        let tried = once(&app, &held, &entry(), "delivery").await;
        assert!(matches!(tried, Tried::Delivered));
        let request = served.await.unwrap();
        let (head, body) = request.split_once("\r\n\r\n").unwrap();
        let signed = head
            .lines()
            .find_map(|line| line.strip_prefix("x-marfa-signature: "))
            .unwrap();
        let at: i64 = signed[2..signed.find(',').unwrap()].parse().unwrap();
        assert_eq!(
            signed,
            signature("the new secret", at, body.as_bytes()).unwrap()
        );
    }
}
