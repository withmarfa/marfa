//! Names compare in NFC under full Unicode case folding, as APFS does.

use unicode_normalization::UnicodeNormalization;

pub fn folded(name: &str) -> String {
    // A fold can leave a sequence that composes differently.
    icu_casemap::CaseMapper::new()
        .fold_string(&name.nfc().collect::<String>())
        .nfc()
        .collect()
}

/// Longest name, in characters, that has a title key.
pub const MAX_NAME_LENGTH: usize = 1000;

pub fn title_key(title: &str) -> Option<String> {
    let trimmed = title.trim();
    let named = !trimmed.is_empty() && trimmed.chars().count() <= MAX_NAME_LENGTH;
    named.then(|| folded(trimmed))
}

pub fn same(one: &str, other: &str) -> bool {
    folded(one) == folded(other)
}

pub fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

pub fn title_of(path: &str) -> String {
    let name = name_of(path);
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => name.to_string(),
    }
}

/// The longest name, in bytes of UTF-8, that APFS and ext4 take.
pub const NAME_LIMIT: usize = 255;

const EXTENSION_LIMIT: usize = 32;

pub fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= EXTENSION_LIMIT => name.split_at(at),
        _ => (name, ""),
    }
}

/// `stem` cut to leave room for `tail` within [`NAME_LIMIT`], on a character boundary.
pub fn fitted(stem: &str, tail: &str) -> String {
    let room = NAME_LIMIT.saturating_sub(tail.len());
    if stem.len() <= room {
        return format!("{stem}{tail}");
    }
    let mut end = room;
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{tail}", stem[..end].trim_end())
}

/// A stem without its ` (n)` number, and the number's digits.
pub fn unnumbered(stem: &str) -> (&str, Option<&str>) {
    if let Some(open) = stem.rfind(" (")
        && let Some(digits) = stem[open + 2..].strip_suffix(')')
        && !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return (&stem[..open], Some(digits));
    }
    (stem, None)
}

/// A path inside a folder with empty and `.` names dropped; `None` for one that names `..` or nothing.
pub fn cleaned(path: &str) -> Option<String> {
    let names: Vec<&str> = path
        .split('/')
        .filter(|name| !name.is_empty() && *name != ".")
        .collect();
    if names.is_empty() || names.contains(&"..") {
        return None;
    }
    Some(names.join("/"))
}

/// Whether two paths inside a folder name one file: `./Note.md`, `note.md/` and `Note.md` do.
pub fn same_path(one: &str, other: &str) -> bool {
    matches!((cleaned(one), cleaned(other)), (Some(one), Some(other)) if same(&one, &other))
}

/// The first numbered name beside `path`, counted from 2 on its bare stem, that `taken` does not hold.
pub fn beside(path: &str, taken: impl Fn(&str) -> bool) -> String {
    let (dir, name) = match path.rsplit_once('/') {
        Some((dir, name)) => (format!("{dir}/"), name),
        None => (String::new(), path),
    };
    let (stem, extension) = split_extension(name);
    let (stem, _) = unnumbered(stem);
    (2u64..)
        .map(|n| {
            let name = fitted(stem, &format!(" ({n}){extension}"));
            format!("{dir}{name}")
        })
        .find(|candidate| !taken(candidate))
        .unwrap_or_else(|| path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_differing_only_in_case_or_form_are_one() {
        let composed = "Caf\u{e9}";
        let decomposed = "Cafe\u{301}";
        assert_ne!(composed, decomposed);
        assert!(same(composed, decomposed));
        assert!(same("PLAN.md", "plan.md"));
        assert!(same("\u{c9}t\u{e9}", "e\u{301}te\u{301}"));
        assert!(!same("plan.md", "plans.md"));
    }

    #[test]
    fn names_compare_by_full_case_folding() {
        assert!(same("ΟΔΟΣ", "οδος"));
        assert!(same("ΟΔΟΣ", "οδοσ"));
        assert!(same("ſtar", "STAR"));
        assert!(same("Straße", "STRASSE"));
        assert!(same("Straẞe", "strasse"));
        assert!(same("\u{212a}elvin", "kelvin"));
        assert!(!same("I", "ı"));
        for name in ["ΟΔΟΣ", "Straße", "ſ", "ǅ", "Cafe\u{301}", "ﬃ"] {
            assert_eq!(folded(&folded(name)), folded(name));
        }
    }
}
