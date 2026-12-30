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
            said: None,
        }
    }

    pub fn ended(&self, now: Instant) -> bool {
        now >= self.until
    }

    // Takes in the log of this start, and gives what to tell the person, if anything.
    pub fn read(&mut self, log: &str, now: Instant) -> Option<String> {
        let standing = upgrade_standing(log);
        self.upgrading = match standing {
            Some(UpgradeStanding::UnderWay(progress)) => Some(progress),
            _ => None,
        };
        let further = match standing {
            Some(UpgradeStanding::UnderWay(progress)) => {
                let further = self
                    .furthest
                    .is_none_or(|furthest| progress.elapsed_ms > furthest);
                self.furthest = self.furthest.max(Some(progress.elapsed_ms));
                further
            }
            Some(UpgradeStanding::Done) => !std::mem::replace(&mut self.done, true),
            None => false,
        };
        if !further {
            return None;
        }
        self.until = now + self.wait;
        let progress = self.upgrading?;
        let first = self.said.is_none_or(|(step, _)| step != progress.step);
        if let Some((_, at)) = self.said.filter(|_| !first)
            && now.duration_since(at) < BETWEEN_WORDS
        {
            return None;
        }
        self.said = Some((progress.step, now));
        Some(if first {
            begun(&progress)
        } else {
            format!("Still {}...", doing(&progress))
        })
    }

    // Why the wait ended although the server still runs.
    pub fn still_running(&self, last: &str, dir: &Path) -> String {
        let seconds = self.wait.as_secs();
        let status = format!(
            "`marfa server status --dir {}` shows whether it answers.",
            shell_word(dir)
        );
        match &self.upgrading {
            Some(progress) => format!(
                "this command stopped waiting, and the server is still running: it is {}, and its log has shown no progress for {seconds} seconds. Leave it running, because the upgrade begins again if it is stopped or restarted. {status}",
                doing(progress)
            ),
            None => format!(
                "the server did not become healthy in {seconds} seconds ({last}), and it is still running. {status}"
            ),
        }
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

fn doing(progress: &UpgradeProgress) -> String {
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
        serde_json::json!({
            "message": step.message(),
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
        log += &line(UpgradeStep::Copy, 0);
        patience.read(&log, at(40, start));
        log += &line(UpgradeStep::Copy, 10_000);
        patience.read(&log, at(45, start));
        assert!(patience.ended(at(50, start)));
        log += &line(UpgradeStep::Migrate, 10_001);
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
                .still_running("no answer yet", Path::new("/i"))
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
}
