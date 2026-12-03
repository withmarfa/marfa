//! Warns once per address before a credential goes over `http` to another host; a private network may already be encrypted below the address.

use std::io::Write;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use marfa_telemetry::host::is_loopback;
use url::Url;

static ALLOWED: AtomicBool = AtomicBool::new(false);
static WARNED: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    static GUARDED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn allow() {
    ALLOWED.store(true, Ordering::Relaxed);
}

pub fn allowed_by_environment() -> bool {
    crate::environment::flag("MARFA_ALLOW_HTTP")
}

fn notice(address: &str) -> Option<(String, String)> {
    let url = Url::parse(address).ok()?;
    if url.scheme() != "http" || is_loopback(&url) {
        return None;
    }
    let origin = url.origin().ascii_serialization();
    let text = format!(
        "marfa: warning: {origin} is plain http on a host that is not this machine, so a credential sent to it can be read on the way; use an https address, or pass --allow-http (or set MARFA_ALLOW_HTTP=1) if the network is private and this is intended"
    );
    Some((origin, text))
}

pub fn guard(address: &str) {
    #[cfg(test)]
    GUARDED.with(|guarded| guarded.borrow_mut().push(address.to_string()));
    if ALLOWED.load(Ordering::Relaxed) {
        return;
    }
    let Some((origin, text)) = notice(address) else {
        return;
    };
    let mut warned = WARNED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if warned.contains(&origin) {
        return;
    }
    warned.push(origin);
    let _ = writeln!(crate::output::stderr(), "{text}");
}

#[cfg(test)]
pub fn guarded() -> Vec<String> {
    GUARDED.with(|guarded| guarded.borrow().clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warning_is_for_plain_http_to_another_host_and_names_only_its_origin() {
        let (origin, text) = notice("http://user:secret@10.0.0.5:8600/path?q=1").unwrap();
        assert_eq!(origin, "http://10.0.0.5:8600");
        assert!(
            text.contains("http://10.0.0.5:8600 is plain http"),
            "{text}"
        );
        assert!(
            !text.contains("secret") && !text.contains("/path"),
            "{text}"
        );
        assert!(text.contains("--allow-http") && text.contains("MARFA_ALLOW_HTTP"));
        assert!(notice("http://marfa.example").is_some());
        for quiet in [
            "https://marfa.example",
            "https://10.0.0.5",
            "http://localhost:8600",
            "http://127.0.0.1:1",
            "http://[::1]",
            "not a url",
            "",
        ] {
            assert_eq!(notice(quiet), None, "{quiet}");
        }
    }
}
