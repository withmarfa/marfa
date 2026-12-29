//! The file name a `Content-Disposition` gives, as RFC 6266 and RFC 8187 write it.

use percent_encoding::percent_decode_str;

use crate::app::sources::hidden;

const MOST_CHARACTERS: usize = 200;

pub(super) fn named_in(disposition: &[u8]) -> Option<String> {
    let text = match std::str::from_utf8(disposition) {
        Ok(text) => text.to_string(),
        // Latin-1, each byte the character of its number.
        Err(_) => disposition.iter().map(|&byte| char::from(byte)).collect(),
    };
    let parameters = parameters(&text);
    let value_of = |wanted: &str| {
        parameters
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
            .map(|(_, value)| value.as_str())
    };
    let extended = value_of("filename*")
        .and_then(extended)
        .as_deref()
        .and_then(cleaned);
    extended.or_else(|| value_of("filename").and_then(cleaned))
}

// Each `name=value`, quoted or not. The disposition's own type has no `=`, so it is none.
fn parameters(text: &str) -> Vec<(&str, String)> {
    let mut found = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(['=', ';']).unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        let Some(value) = after.strip_prefix('=') else {
            rest = after.strip_prefix(';').unwrap_or_default();
            continue;
        };
        let (value, after) = match value.trim_start().strip_prefix('"') {
            Some(quoted) => unquoted(quoted),
            None => {
                let (value, after) = value.split_at(value.find(';').unwrap_or(value.len()));
                (value.trim().to_string(), after)
            }
        };
        found.push((name.trim(), value));
        rest = after.split_once(';').map_or("", |(_, next)| next);
    }
    found
}

// The string up to its closing quote, and what follows. A `\` before anything but a quote or
// another `\` stands for itself, since some hosts send a Windows path unescaped.
fn unquoted(quoted: &str) -> (String, &str) {
    let mut value = String::new();
    let mut characters = quoted.chars();
    while let Some(at) = characters.next() {
        match at {
            '"' => break,
            '\\' if characters.as_str().starts_with(['"', '\\']) => value.extend(characters.next()),
            _ => value.push(at),
        }
    }
    (value, characters.as_str())
}

fn extended(value: &str) -> Option<String> {
    let mut parts = value.splitn(3, '\'');
    let (charset, _language, encoded) = (parts.next()?, parts.next()?, parts.next()?);
    if !charset.eq_ignore_ascii_case("utf-8") {
        return None;
    }
    let decoded = percent_decode_str(encoded).decode_utf8().ok()?;
    Some(decoded.into_owned())
}

fn cleaned(name: &str) -> Option<String> {
    let name: String = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|&at| !hidden(at))
        .take(MOST_CHARACTERS)
        .collect();
    let name = name.trim();
    (!matches!(name, "" | "." | "..")).then(|| name.to_string())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn a_header_no_sender_should_write_still_reads() {
        for (sent, name) in [
            ("filename=\"never closed.pdf", Some("never closed.pdf")),
            ("filename=\"a.pdf\" stray; filename*=", Some("a.pdf")),
            ("filename=first.pdf; filename=second.pdf", Some("first.pdf")),
            ("filename*=ISO-8859-1''caf%E9.pdf", None),
            ("filename*=UTF-8''..; filename=kept.pdf", Some("kept.pdf")),
            ("filename*=\"UTF-8''quoted.pdf\"", Some("quoted.pdf")),
            (";;=;filename", None),
        ] {
            assert_eq!(named_in(sent.as_bytes()).as_deref(), name, "{sent}");
        }
    }

    proptest! {
        #[test]
        fn a_name_never_holds_a_path_or_a_hidden_character(
            sent in prop_oneof![
                prop::collection::vec(any::<u8>(), 0..60),
                "(filename\\*?=|UTF-8''|[\"\\\\/;=%.a-z ]|%2F|%E2%80%AE){0,20}".prop_map(String::into_bytes),
            ],
        ) {
            if let Some(name) = named_in(&sent) {
                prop_assert!(!name.contains(['/', '\\']) && !name.contains(hidden));
                prop_assert!(!matches!(name.as_str(), "" | "." | ".."));
            }
        }
    }
}
