//! An error a concern repeats is written for the server's API as well, so it can name a setting
//! by its key or a command. The owner reads neither: the keys go in the concern's own field.

use crate::settings::registry::{
    self, OBJECT_STORE_BUCKET, OBJECT_STORE_ENDPOINT, OBJECT_STORE_PATH_STYLE,
    OBJECT_STORE_SECRET_ACCESS_KEY,
};

const PHRASES: [(&str, &str); 8] = [
    (
        "run `marfa backups folder adopt`",
        "adopt the backup folder",
    ),
    ("backup_path names ", "the backup folder is set to "),
    (
        "set object_store_path_style to true",
        "turn on path-style addressing",
    ),
    (
        "object_store_path_style is false",
        "path-style addressing is off",
    ),
    (
        "allow_private_addresses is false",
        "private addresses aren't allowed",
    ),
    ("turn allow_private_addresses on", "allow private addresses"),
    (
        "set object_store_access_key_id and object_store_secret_access_key",
        "set the object store's access key ID and secret key",
    ),
    (" (disk_reserve_bytes)", ""),
];

const UNREAD_START: &str = "The stored ";
const UNREAD_ENDS: [&str; 2] = [" setting does not read", " settings do not read"];

fn is_key(word: &str) -> bool {
    word.contains('_') && registry::entry(word).is_some()
}

fn part_of_a_word(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '-' | '/')
}

fn next_key(text: &str) -> Option<(usize, usize, &'static str)> {
    let mut from = 0;
    while let Some(start) = text[from..].find(part_of_a_word).map(|at| from + at) {
        let end = text[start..]
            .find(|character| !part_of_a_word(character))
            .map_or(text.len(), |length| start + length);
        let word = &text[start..end];
        if is_key(word) && !text[..start].ends_with('.') {
            return registry::entry(word).map(|entry| (start, end, entry.key));
        }
        from = end;
    }
    None
}

fn keys_in(text: &str) -> Vec<&'static str> {
    let (mut rest, mut found) = (text, Vec::new());
    while let Some((_, end, key)) = next_key(rest) {
        if !found.contains(&key) {
            found.push(key);
        }
        rest = &rest[end..];
    }
    found
}

// An error about path style names the bucket and the address only to say why it is needed.
fn to_set(mut named: Vec<&'static str>) -> Vec<&'static str> {
    let secret = OBJECT_STORE_SECRET_ACCESS_KEY.entry.key;
    if named.contains(&OBJECT_STORE_PATH_STYLE.entry.key) {
        return vec![OBJECT_STORE_PATH_STYLE.entry.key];
    }
    if named.contains(&OBJECT_STORE_BUCKET.entry.key)
        || named.contains(&OBJECT_STORE_ENDPOINT.entry.key)
    {
        // Changing either removes the stored secret.
        named.retain(|key| *key != secret);
        named.push(secret);
    }
    named
}

fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

fn unread(text: &str) -> Option<String> {
    let after = text.strip_prefix(UNREAD_START)?;
    let (keys, rest) = UNREAD_ENDS.iter().find_map(|end| after.split_once(end))?;
    let keys: Vec<&str> = keys.split(", ").collect();
    let names: Vec<&str> = keys
        .iter()
        .map(|key| registry::entry(key).map(|entry| registry::words_for(entry.key)))
        .collect::<Option<_>>()?;
    let again = if keys.len() == 1 { "it" } else { "each" };
    let rest = if rest.is_empty() { "." } else { rest };
    Some(format!(
        "The server can't read what is stored for {}, so set {again} again{rest}",
        listed(&names)
    ))
}

fn starts_a_sentence(before: &str) -> bool {
    before.is_empty() || before.ends_with(". ") || before.ends_with("? ")
}

pub fn capitalized(text: &str) -> String {
    let first_word = text.split(' ').next().unwrap_or_default();
    let mut characters = text.chars();
    match characters.next() {
        // A name such as macOS keeps its own letters.
        Some(first) if !first_word.chars().any(char::is_uppercase) => {
            first.to_uppercase().chain(characters).collect()
        }
        _ => text.to_string(),
    }
}

// The error in words for the owner, with the settings to change, in the order to set them.
pub fn plain(error: &str) -> (String, Vec<&'static str>) {
    let settings = to_set(keys_in(error));
    let mut text = unread(error).unwrap_or_else(|| error.to_string());
    for (phrase, words) in PHRASES {
        text = text.replace(phrase, words);
    }
    let mut said = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some((start, end, key)) = next_key(rest) {
        let quoted = rest[..start].ends_with('`') && rest[end..].starts_with('`');
        let (before, after) = if quoted {
            (&rest[..start - 1], &rest[end + 1..])
        } else {
            (&rest[..start], &rest[end..])
        };
        said.push_str(before);
        let name = registry::words_for(key);
        if starts_a_sentence(&said) {
            said.push_str(&capitalized(name));
        } else {
            said.push_str(name);
        }
        rest = after;
    }
    said.push_str(rest);
    (capitalized(&said), settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::outbound::store::Refused;

    #[test]
    fn an_error_that_names_settings_says_them_in_words_and_lists_their_keys() {
        for (error, words, settings) in [
            (
                "100 bytes free, less than the disk reserve of 128 MiB (disk_reserve_bytes)",
                "100 bytes free, less than the disk reserve of 128 MiB",
                &["disk_reserve_bytes"][..],
            ),
            (
                "it can never be met; lower disk_reserve_bytes, or set it to 0",
                "It can never be met; lower the disk reserve, or set it to 0",
                &["disk_reserve_bytes"],
            ),
            (
                "The stored object_store_region setting does not read",
                "The server can't read what is stored for the object store's region, so set it again.",
                &["object_store_region"],
            ),
            (
                "The stored backup_path, object_store_bucket settings do not read.",
                "The server can't read what is stored for the backup folder and the object store's \
                 bucket, so set each again.",
                &[
                    "backup_path",
                    "object_store_bucket",
                    "object_store_secret_access_key",
                ],
            ),
            (
                "object_store_path_style is false, so the bucket goes before the host of \
                 object_store_endpoint, which must then be a name, not an IP address; set \
                 object_store_path_style to true to reach the store at an address",
                "Path-style addressing is off, so the bucket goes before the host of the object \
                 store's address, which must then be a name, not an IP address; turn on \
                 path-style addressing to reach the store at an address",
                &["object_store_path_style"],
            ),
            (
                Refused::Credentials.reason(),
                "The address the object store's credentials are fetched from is not public, and \
                 private addresses aren't allowed; set the object store's access key ID and \
                 secret key, or allow private addresses",
                &[
                    "allow_private_addresses",
                    "object_store_access_key_id",
                    "object_store_secret_access_key",
                ],
            ),
            (
                "more than it can hold, which `max_bulk_request_bytes` sets.",
                "More than it can hold, which the bulk request limit sets.",
                &["max_bulk_request_bytes"],
            ),
            (
                "backup_path names /Volumes/backup_path/x, which does not exist.",
                "The backup folder is set to /Volumes/backup_path/x, which does not exist.",
                &["backup_path"],
            ),
            (
                "If that disk was replaced, run `marfa backups folder adopt` to start afresh.",
                "If that disk was replaced, adopt the backup folder to start afresh.",
                &[],
            ),
            ("Nothing to change é", "Nothing to change é", &[]),
            ("macOS refused the folder", "macOS refused the folder", &[]),
            ("the bucket was not found", "The bucket was not found", &[]),
        ] {
            assert_eq!(plain(error), (words.to_string(), settings.to_vec()));
        }
    }
}
