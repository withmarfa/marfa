//! Before a command first sends a request that can change data, it says on stderr which server, and which profile named it, so a write meant for a test server is not made to another unseen.

use std::io::Write;
use std::sync::{Mutex, OnceLock};

static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
static PROFILE: OnceLock<(String, String)> = OnceLock::new();

#[cfg(test)]
thread_local! {
    static ANNOUNCED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn chosen(origin: &str, name: &str) {
    let _ = PROFILE.set((origin.to_string(), name.to_string()));
}

pub fn announce(origin: &str) {
    crate::output::changing();
    #[cfg(test)]
    ANNOUNCED.with(|announced| announced.borrow_mut().push(origin.to_string()));
    let mut said = SAID
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if said.iter().any(|seen| seen == origin) {
        return;
    }
    said.push(origin.to_string());
    let profile = PROFILE
        .get()
        .filter(|(chosen, _)| chosen == origin)
        .map(|(_, name)| name.as_str());
    let _ = writeln!(crate::output::stderr(), "{}", line(origin, profile));
}

fn line(origin: &str, profile: Option<&str>) -> String {
    match profile {
        Some(name) => format!("marfa: writing to {origin} (profile {name})"),
        None => format!("marfa: writing to {origin}"),
    }
}

#[cfg(test)]
pub fn announced() -> Vec<String> {
    ANNOUNCED.with(|announced| announced.borrow().clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_names_the_server_and_the_profile_that_chose_it() {
        assert_eq!(
            line("https://marfa.example", None),
            "marfa: writing to https://marfa.example"
        );
        assert_eq!(
            line("http://127.0.0.1:8600", Some("demo")),
            "marfa: writing to http://127.0.0.1:8600 (profile demo)"
        );
    }
}
