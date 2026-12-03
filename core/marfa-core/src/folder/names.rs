use std::collections::HashMap;

use marfa_rules::names::folded;

/// The longest name, in bytes of UTF-8, that APFS and ext4 take.
const NAME_LIMIT: usize = 255;

const EXTENSION_LIMIT: usize = 32;

pub(crate) fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 && name.len() - at <= EXTENSION_LIMIT => name.split_at(at),
        _ => (name, ""),
    }
}

pub(crate) fn fitted(stem: &str, tail: &str) -> String {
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

pub(crate) fn title_stem(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|glyph| match glyph {
            '/' | '\\' | ':' => '-',
            glyph if glyph.is_control() => ' ',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim().trim_start_matches('.').trim();
    if trimmed.is_empty() {
        "untitled".into()
    } else {
        trimmed.into()
    }
}

pub(crate) fn unnumbered(stem: &str) -> (&str, Option<&str>) {
    if let Some(open) = stem.rfind(" (")
        && let Some(digits) = stem[open + 2..].strip_suffix(')')
        && !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return (&stem[..open], Some(digits));
    }
    (stem, None)
}

pub(crate) fn in_step(name: &str, title: &str) -> bool {
    if title.trim().is_empty() {
        return false;
    }
    let (stem, extension) = split_extension(name);
    let made = title_stem(title);
    let name = folded(name);
    if name == folded(&fitted(&made, extension)) {
        return true;
    }
    unnumbered(stem)
        .1
        .is_some_and(|number| name == folded(&fitted(&made, &format!(" ({number}){extension}"))))
}

pub(crate) fn renamed_for(name: &str, title: &str) -> String {
    fitted(&title_stem(title), split_extension(name).1)
}

pub(crate) fn holders(keys: &[String], bound: impl Fn(&str) -> bool) -> Vec<usize> {
    let mut holder: HashMap<String, usize> = HashMap::new();
    for (at, key) in keys.iter().enumerate() {
        let name = folded(key);
        match holder.get(&name) {
            Some(&held) if bound(&keys[held]) || !bound(key) => {}
            _ => {
                holder.insert(name, at);
            }
        }
    }
    keys.iter().map(|key| holder[&folded(key)]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_in_step_with_the_title_it_is_made_from() {
        assert!(in_step("Plan.md", "Plan"));
        assert!(in_step("plan.md", "PLAN"));
        assert!(in_step("Plan (2).md", "Plan"));
        assert!(in_step("Plan- v2.md", "Plan: v2"));
        assert!(in_step("a-b.md", "a/b"));
        assert!(in_step("hidden.md", "  ..hidden "));
        assert!(in_step("Cafe\u{301}.md", "Caf\u{e9}"));
        assert!(in_step("Caf\u{e9}.markdown", "Cafe\u{301}"));
        assert!(!in_step("Plan.md", "Plans"));
        assert!(!in_step("Plan (x).md", "Plan"));
        assert!(!in_step("Plan (2).md", "Plan (3)"));
        assert!(!in_step("untitled.md", ""));
        assert!(!in_step("untitled.md", "  "));
        let long = "\u{e9}".repeat(200);
        let made = renamed_for("x.md", &long);
        assert!(made.len() <= NAME_LIMIT && made.ends_with(".md"));
        assert!(in_step(&made, &long));
        let numbered = fitted(&title_stem(&long), " (2).md");
        assert!(in_step(&numbered, &long));
    }

    #[test]
    fn a_renamed_file_keeps_its_extension() {
        assert_eq!(
            renamed_for("a/old.markdown", "New: one"),
            "New- one.markdown"
        );
        assert_eq!(renamed_for("old.MD", "  "), "untitled.MD");
        assert_eq!(unnumbered("Plan (12)"), ("Plan", Some("12")));
        assert_eq!(unnumbered("Plan (x)"), ("Plan (x)", None));
    }

    #[test]
    fn one_file_holds_a_name_the_bound_one_else_the_first() {
        let keys: Vec<String> = ["a/Note.md", "a/note.md", "b.md", "a/NOTE.md"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(holders(&keys, |_| false), [0, 0, 2, 0]);
        assert_eq!(holders(&keys, |key| key == "a/note.md"), [1, 1, 2, 1]);
        let forms: Vec<String> = ["Caf\u{e9}.md", "Cafe\u{301}.md"]
            .into_iter()
            .map(str::to_string)
            .collect();
        assert_eq!(holders(&forms, |_| false), [0, 0]);
    }
}
