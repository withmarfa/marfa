use std::path::Path;
use std::time::{Duration, Instant};

use marfa_rules::server_log::{UpgradeProgress, UpgradeStanding, UpgradeStep, upgrade_standing};

use super::shell_word;

const BETWEEN_WORDS: Duration = Duration::from_secs(60);

// How long to go on waiting for a start. The wait begins again each time the server's log shows
// its database upgrade further on than before, so a server that dies and starts the upgrade over
// again and again does not hold the wait open.
pub struct Patience {
    wait: Duration,
    until: Instant,
    furthest: Option<u64>,
    done: bool,
    upgrading: Option<UpgradeProgress>,
    began_at: Option<String>,
    again: usize,
    said: Option<(UpgradeStep, Instant)>,
}

impl Patience {
    pub fn new(seconds: u64, now: Instant) -> Patience {
        let wait = Duration::from_secs(seconds);
        Patience {
            wait,
            until: now + wait,
            furthest: None,
            done: false,
            upgrading: None,
            began_at: None,
            again: 0,
            said: None,
        }
    }

    // For a server whose upgrade was under way before this wait.
    pub fn joining(progress: UpgradeProgress, seconds: u64, now: Instant) -> Patience {
        Patience {
            furthest: Some(progress.elapsed_ms),
            began_at: Some(progress.began_at.clone()),
            said: Some((progress.step, now)),
            upgrading: Some(progress),
            ..Patience::new(seconds, now)
        }
    }

    fn seconds(&self) -> u64 {
        self.wait.as_secs()
    }

    pub fn ended(&self, now: Instant) -> bool {
        now >= self.until
    }

    // Takes in the log of this start, and gives what to tell the person, if anything.
    pub fn read(&mut self, log: &str, now: Instant) -> Option<String> {
        let progress = match upgrade_standing(log) {
            Some(UpgradeStanding::UnderWay(progress)) => progress,
            Some(UpgradeStanding::Done) => {
                self.upgrading = None;
                if !std::mem::replace(&mut self.done, true) {
                    self.until = now + self.wait;
                }
                return None;
            }
            Some(UpgradeStanding::Over) => {
                self.upgrading = None;
                return None;
            }
            None => return None,
        };
        let again = self
            .began_at
            .replace(progress.began_at.clone())
            .is_some_and(|began_at| began_at != progress.began_at);
        self.again += usize::from(again);
        let further = self
            .furthest
            .is_none_or(|furthest| progress.elapsed_ms > furthest);
        self.furthest = self.furthest.max(Some(progress.elapsed_ms));
        if further {
            self.until = now + self.wait;
        }
        let first = self.said.is_none_or(|(step, _)| step != progress.step);
        let due = self
            .said
            .is_none_or(|(_, at)| now.duration_since(at) >= BETWEEN_WORDS);
        let words = if again && (due || self.again == 1) {
            Some(format!(
                "The server stopped and began its upgrade again{}. {}",
                match self.again {
                    1 => String::new(),
                    times => format!(", {times} times so far"),
                },
                begun(&progress)
            ))
        } else if further && first {
            Some(begun(&progress))
        } else if further && due {
            Some(format!("Still {}...", doing(&progress)))
        } else {
            None
        };
        if words.is_some() {
            self.said = Some((progress.step, now));
        }
        self.upgrading = Some(progress);
        words
    }

    // Why the wait ended although the server still runs.
    pub fn still_running(&self, last: &str, dir: &Path, log_at: &str) -> String {
        let seconds = self.seconds();
        let dir = shell_word(dir);
        let status = format!("`marfa server status --dir {dir}`");
        let Some(progress) = &self.upgrading else {
            return format!(
                "the server did not become healthy in {seconds} seconds ({last}), and it is still running. {status} shows whether it answers."
            );
        };
        let doing = doing(progress);
        let stopped =
            format!("this command stopped waiting, and the server is still running: it is {doing}");
        match self.cut_short(log_at) {
            None => format!(
                "{stopped}, and its log has shown no progress for {seconds} seconds. Leave it running, because the upgrade begins again if it is stopped or restarted. {status} shows how far it is. If it gets no further, stop it with `marfa server stop --dir {dir}`, and the next start begins the upgrade again."
            ),
            Some(why) => format!(
                "{stopped}, and for {seconds} seconds it has got no further than it had before. {why} {status} shows how far it is."
            ),
        }
    }

    // Why the wait ended for a server that does not run, or not at this moment: a service manager pauses between two starts.
    pub fn not_running(&self, last: &str, log_at: &str) -> String {
        let ended = format!(
            "the server did not become healthy in {} seconds ({last}).",
            self.seconds()
        );
        match self.cut_short(log_at) {
            Some(why) => format!("{ended} {why}"),
            None => ended,
        }
    }

    fn cut_short(&self, log_at: &str) -> Option<String> {
        let times = match self.again {
            0 => return None,
            1 => "once".to_string(),
            times => format!("{times} times"),
        };
        Some(format!(
            "While this command waited, the server stopped and began its upgrade again {times}. An upgrade that is cut short each time never ends, so look in the log for why the server stopped: {log_at}."
        ))
    }
}

fn size(bytes: u64) -> String {
    match bytes {
        1_000_000_000.. => format!("{:.1} GB", bytes as f64 / 1e9),
        _ => format!("{} MB", bytes.div_ceil(1_000_000)),
    }
}

fn begun(progress: &UpgradeProgress) -> String {
    let of = progress
        .bytes
        .map(|bytes| format!(" ({})", size(bytes)))
        .unwrap_or_default();
    match progress.step {
        UpgradeStep::Copy => {
            format!("Waiting while the server copies its database{of}, before it upgrades it...")
        }
        UpgradeStep::Migrate => "Waiting while the server upgrades its database...".to_string(),
        UpgradeStep::Vacuum => {
            format!("Waiting while the server clears old data out of its database{of}...")
        }
    }
}

pub(super) fn doing(progress: &UpgradeProgress) -> String {
    let written = progress.written.filter(|bytes| *bytes > 0);
    match (progress.step, written, progress.bytes) {
        (UpgradeStep::Copy, Some(written), Some(bytes)) => format!(
            "copying its database before an upgrade, {} of {}",
            size(written),
            size(bytes)
        ),
        (UpgradeStep::Copy, ..) => "copying its database before an upgrade".to_string(),
        (UpgradeStep::Migrate, ..) => "upgrading its database".to_string(),
        (UpgradeStep::Vacuum, ..) => "clearing old data out of its database".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use marfa_rules::server_log::{START_FAILED, upgraded, upgrading};

    use super::*;

    fn line(step: UpgradeStep, elapsed_ms: u64) -> String {
        line_of("the first", step, elapsed_ms)
    }

    fn line_of(began_at: &str, step: UpgradeStep, elapsed_ms: u64) -> String {
        serde_json::json!({
            "message": step.message(),
            upgrading::RELEASE: "0.0.95",
            upgrading::BEGAN: began_at,
            upgrading::ELAPSED: elapsed_ms,
            upgrading::BYTES: 1_100_000_000,
            upgrading::WRITTEN: 420_000_000,
        })
        .to_string()
            + "\n"
    }

    fn at(seconds: u64, from: Instant) -> Instant {
        from + Duration::from_secs(seconds)
    }

    #[test]
    fn the_wait_begins_again_only_while_the_upgrade_gets_further() {
        let start = Instant::now();
        let mut patience = Patience::new(20, start);
        assert!(!patience.ended(at(19, start)) && patience.ended(at(20, start)));

        let mut log = line(UpgradeStep::Copy, 0);
        patience.read(&log, at(15, start));
        assert!(!patience.ended(at(34, start)));
        // The same line read again is no progress.
        patience.read(&log, at(30, start));
        assert!(patience.ended(at(35, start)));
        log += &line(UpgradeStep::Copy, 10_000);
        patience.read(&log, at(30, start));
        assert!(!patience.ended(at(49, start)));

        // Another start of the server has the same ground to cover again.
        log += &line_of("the second", UpgradeStep::Copy, 0);
        patience.read(&log, at(40, start));
        log += &line_of("the second", UpgradeStep::Copy, 10_000);
        patience.read(&log, at(45, start));
        assert!(patience.ended(at(50, start)));
        log += &line_of("the second", UpgradeStep::Migrate, 10_001);
        patience.read(&log, at(49, start));
        assert!(!patience.ended(at(68, start)));
    }

    #[test]
    fn a_finished_upgrade_gives_the_start_its_whole_wait_once() {
        let start = Instant::now();
        let mut patience = Patience::new(20, start);
        let done = serde_json::json!({ "message": upgraded::MESSAGE }).to_string();
        let log = line(UpgradeStep::Migrate, 0) + &done;
        assert_eq!(patience.read(&log, at(10, start)), None);
        assert!(!patience.ended(at(29, start)));
        patience.read(&log, at(20, start));
        assert!(patience.ended(at(30, start)));
        assert!(
            patience
                .still_running("no answer yet", Path::new("/i"), "/l")
                .contains("did not become healthy in 20 seconds (no answer yet)")
        );
    }

    #[test]
    fn a_log_with_no_word_of_an_upgrade_leaves_the_wait_as_it_was() {
        let start = Instant::now();
        let mut patience = Patience::new(20, start);
        for log in ["", "not json\n", "{\"message\":\"Listening\"}\n"] {
            assert_eq!(patience.read(log, at(10, start)), None);
        }
        let failed = serde_json::json!({ "message": START_FAILED }).to_string();
        patience.read(&(line(UpgradeStep::Copy, 5) + &failed), at(10, start));
        assert!(patience.ended(at(20, start)));
    }

    #[test]
    fn each_step_is_said_once_and_then_at_most_once_a_minute() {
        let start = Instant::now();
        let mut patience = Patience::new(120, start);
        let mut say =
            |step, elapsed: u64| patience.read(&line(step, elapsed * 1000), at(elapsed, start));
        assert_eq!(
            say(UpgradeStep::Copy, 0).as_deref(),
            Some("Waiting while the server copies its database (1.1 GB), before it upgrades it...")
        );
        assert_eq!(say(UpgradeStep::Copy, 10), None);
        assert_eq!(say(UpgradeStep::Copy, 59), None);
        assert_eq!(
            say(UpgradeStep::Copy, 61).as_deref(),
            Some("Still copying its database before an upgrade, 420 MB of 1.1 GB...")
        );
        assert_eq!(say(UpgradeStep::Copy, 70), None);
        assert!(say(UpgradeStep::Migrate, 71).is_some());
        assert!(say(UpgradeStep::Vacuum, 72).is_some());
    }

    #[test]
    fn a_server_that_begins_again_is_counted_and_is_not_said_to_only_need_time() {
        let start = Instant::now();
        let mut patience = Patience::new(120, start);
        let mut log = String::new();
        let mut say = |began_at: &str, elapsed_ms, second| {
            log += &line_of(began_at, UpgradeStep::Copy, elapsed_ms);
            patience.read(&log, at(second, start))
        };
        say("the first", 5, 0);
        let first = say("the second", 3, 9).unwrap();
        assert!(
            first.contains("began its upgrade again. Waiting"),
            "{first}"
        );
        // Seen by when it began, since this line alone looks like progress.
        assert_eq!(say("the third", 7, 18), None);
        assert_eq!(say("the third", 8, 27), None);
        let later = say("the fourth", 2, 80).unwrap();
        assert!(later.contains("again, 3 times so far"), "{later}");

        let words = patience.still_running("no answer yet", Path::new("/i"), "/l/marfa.log");
        assert!(
            words.contains("began its upgrade again 3 times") && words.contains("/l/marfa.log"),
            "{words}"
        );
        assert!(!words.contains("Leave it running"), "{words}");
        assert!(!words.contains("shown no progress"), "{words}");

        let paused = patience.not_running("no answer yet", "/l/marfa.log");
        assert!(
            paused.starts_with("the server did not become healthy in 120 seconds (no answer yet).")
                && paused.contains("began its upgrade again 3 times")
                && paused.contains("/l/marfa.log"),
            "{paused}"
        );
        let first = Patience::new(120, start).not_running("no answer yet", "/l/marfa.log");
        assert!(!first.contains("again"), "{first}");
    }

    #[test]
    fn a_wait_that_joins_an_upgrade_goes_on_from_where_it_was() {
        let start = Instant::now();
        let log = line(UpgradeStep::Copy, 10_000);
        let Some(UpgradeStanding::UnderWay(progress)) = upgrade_standing(&log) else {
            panic!("{log}");
        };
        let mut patience = Patience::joining(progress, 20, start);
        let words = patience.still_running("no answer yet", Path::new("/i"), "/l");
        assert!(
            words.contains("Leave it running") && words.contains("`marfa server stop --dir "),
            "{words}"
        );
        patience.read(&log, at(10, start));
        assert!(patience.ended(at(20, start)));
        patience.read(&line(UpgradeStep::Copy, 20_000), at(10, start));
        assert!(!patience.ended(at(29, start)));
    }
}
