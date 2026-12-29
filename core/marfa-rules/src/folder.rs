//! What a folder's settings must satisfy for a device to attach it: the server
//! refuses the same settings before it stores them, and the device reads them
//! with the same functions.

use crate::pointer::token;
use serde_json::{Map, Value};

use crate::catalog::Catalog;
use crate::edges::depth_inside_folder;
use crate::error::{Code, RuleError};
use crate::filter::{self, EdgeDirection, FilterExpression, FilterField, FilterNode};
use crate::query::{EVERY_TYPE, StateFault, check_states};
use crate::{integers, pattern, validation};

/// The most files a threshold counts: the largest whole number a JSON number holds exactly.
pub const MOST_FILES: f64 = 9_007_199_254_740_991.0;

/// The fewest and most seconds between a watch's full passes.
pub const FULL_PASS_SECONDS: std::ops::RangeInclusive<f64> = 60.0..=86_400.0;

/// A refused setting and where it sits in the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    pub path: String,
    pub message: String,
    /// `ValidationError` or `InvalidProperties` for a value the grammar refuses,
    /// `Invalid` for settings that read but that no folder can follow.
    pub code: Code,
}

impl Violation {
    fn new(path: &str, code: Code, message: impl Into<String>) -> Violation {
        Violation {
            path: path.to_string(),
            message: message.into(),
            code,
        }
    }

    fn invalid(path: &str, message: impl Into<String>) -> Violation {
        Violation::new(path, Code::Invalid, message)
    }
}

/// Counts stay floating-point here so validation can reject fractional inputs.
#[derive(Debug, Clone, Copy, Default)]
pub struct Threshold {
    pub files: Option<f64>,
    pub fraction: Option<f64>,
    pub ceiling: Option<f64>,
}

/// The complete settings a device follows a folder by. An absent setting is
/// `None` or empty and is judged as the folder's default.
#[derive(Debug, Clone, Default)]
pub struct Settings<'a> {
    pub types: &'a [String],
    /// `library`, `feed` or `all`.
    pub tier: Option<&'a str>,
    pub state: Option<&'a [String]>,
    pub filter: Option<&'a str>,
    /// An item's id, or the path of a file inside the folder (`Beneath`).
    pub beneath: Option<&'a str>,
    pub default_type: Option<&'a str>,
    /// `library` or `feed`.
    pub default_tier: Option<&'a str>,
    pub tags: &'a [String],
    pub properties: Option<&'a Map<String, Value>>,
    pub include: &'a [String],
    pub ignore: &'a [String],
    /// A type and the directory its new files go in.
    pub first_placement: &'a [(&'a str, &'a str)],
    pub removal: Threshold,
    pub addition: Threshold,
    pub full_pass_interval_seconds: Option<f64>,
}

/// What a folder's `query.beneath` names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beneath<'a> {
    /// An item, which the folder holds with everything under it.
    Item(&'a str),
    /// A file inside the folder: its item is held with everything under it once the file has been sent, and nothing from the server until then.
    File(&'a str),
}

impl<'a> Beneath<'a> {
    pub fn of(named: &'a str) -> Beneath<'a> {
        match validation::id("query.beneath", named) {
            Ok(()) => Beneath::Item(named),
            Err(_) => Beneath::File(named),
        }
    }
}

/// Why `path` is no file a folder can send; whether the folder's lists and types take it is for the device.
pub fn check_beneath_file(path: &str) -> Result<(), String> {
    let refuse = |why: &str| {
        Err(format!(
            "query.beneath is an item ID or the path of a file inside the folder, such as Projects/Alpha.md, and {path:?} is not: {why}."
        ))
    };
    if path.contains(|c: char| c.is_control()) {
        return refuse("a path holds no control character");
    }
    if depth_inside_folder(path).is_none() || path.starts_with('/') {
        return refuse(
            "write a path relative to the folder's root, with \"/\" between names and no \"..\" name",
        );
    }
    let names: Vec<&str> = path.split('/').collect();
    if names.iter().any(|name| name.is_empty() || *name == ".") {
        return refuse("a path holds no empty or \".\" name");
    }
    if names.iter().any(|name| name.len() > 255) {
        return refuse("a name in a path is at most 255 bytes");
    }
    if crate::names::same(names[0], ".marfa") {
        return refuse("the folder's own state in .marfa is no file of the folder");
    }
    let file = names[names.len() - 1];
    match file.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => Ok(()),
        _ => refuse("a file's name ends in its extension"),
    }
}

/// A type only the server writes.
pub fn is_system(type_id: &str) -> bool {
    type_id.starts_with("system.")
}

/// The server and app namespaces that ordinary item listings omit.
pub fn is_hidden(type_id: &str) -> bool {
    is_system(type_id) || type_id.starts_with("app.")
}

/// Whether the query names no type or names `*`: every type but the hidden ones.
pub fn names_every_type(types: &[String]) -> bool {
    types.is_empty() || types.iter().any(|named| named.trim() == EVERY_TYPE)
}

pub fn slice_types(types: &[String]) -> Vec<String> {
    if names_every_type(types) {
        vec![EVERY_TYPE.to_string()]
    } else {
        types.iter().map(|named| named.trim().to_string()).collect()
    }
}

/// Whether a type name opts in to the hidden type it names: an exact hidden name does, and a
/// wildcard such as `app.acme.*` does not.
pub fn opens_hidden(named: &str) -> bool {
    is_hidden(named) && !named.ends_with(".*")
}

/// Whether a type name takes a row of `row_type`: the type itself or a subtype of it. A hidden
/// row needs an exact name for its type or a hidden ancestor.
pub fn takes_type(catalog: &Catalog, named: &str, row_type: &str) -> bool {
    catalog.matches(named, row_type) && (!is_hidden(row_type) || opens_hidden(named))
}

/// Whether a declaration names the type: `*` names every type but the hidden ones.
pub fn declares_type(catalog: &Catalog, declared: &[String], row_type: &str) -> bool {
    declared.iter().any(|declared| {
        if declared == EVERY_TYPE {
            !is_hidden(row_type)
        } else {
            takes_type(catalog, declared, row_type)
        }
    })
}

pub fn holds_type(catalog: &Catalog, types: &[String], named: &str) -> bool {
    declares_type(catalog, &slice_types(types), named)
}

/// A default type the query does not hold would put every new file outside
/// its own folder.
pub fn check_default_type(
    catalog: &Catalog,
    types: &[String],
    default_type: Option<&str>,
) -> Result<(), String> {
    match default_type {
        Some(named) if !holds_type(catalog, types, named) => Err(format!(
            "a new file would become a {named}, which the query does not hold"
        )),
        _ => Ok(()),
    }
}

fn check_placement(type_id: &str, directory: &str) -> Result<(), String> {
    if depth_inside_folder(directory).is_some() {
        return Ok(());
    }
    Err(format!(
        "{type_id}: {directory:?} is not a directory inside the folder: write a path relative to its root, with \"/\" between names and no \"..\" name"
    ))
}

fn check_threshold(name: &str, threshold: Threshold) -> Result<(), Violation> {
    for (key, count) in [("files", threshold.files), ("ceiling", threshold.ceiling)] {
        if let Some(count) = count
            && !((0.0..=MOST_FILES).contains(&count) && count.fract() == 0.0)
        {
            return Err(Violation::invalid(
                &format!("/{}/{}", token(name), token(key)),
                format!("{name}.{key} is a whole number from 0 to 9007199254740991."),
            ));
        }
    }
    if let Some(fraction) = threshold.fraction
        && !(0.0..=1.0).contains(&fraction)
    {
        return Err(Violation::invalid(
            &format!("/{}/fraction", token(name)),
            format!("{name}.fraction is from 0 to 1."),
        ));
    }
    Ok(())
}

fn holds_backref(expression: &FilterExpression) -> bool {
    expression.conditions.iter().any(|node| match node {
        FilterNode::Condition(condition) => matches!(
            condition.field,
            FilterField::Edge {
                direction: EdgeDirection::Backref,
                ..
            }
        ),
        FilterNode::Group(group) => holds_backref(group),
    })
}

fn check_filter(text: &str) -> Result<(), Violation> {
    let refused =
        |error: RuleError| Violation::new("/query/filter", Code::ValidationError, error.message);
    if filter::parse(text).map_err(refused)?.is_relative() {
        return Err(Violation::invalid(
            "/query/filter",
            "A folder's query cannot hold a date relative to today, such as today-7: files would come and go on disk by time passing alone.",
        ));
    }
    let expression = FilterExpression::decode(text).map_err(refused)?;
    let backref = holds_backref(&expression);
    if backref {
        return Err(Violation::invalid(
            "/query/filter",
            "A folder's query cannot hold a backref condition: a folder on disk cannot follow one.",
        ));
    }
    Ok(())
}

/// It compiles the lists, so a server runs it before its writer and not inside it.
pub fn check_patterns(include: &[String], ignore: &[String]) -> Result<(), Violation> {
    pattern::check_text(include, ignore)
        .map_err(|(list, message)| Violation::invalid(&format!("/{list}"), message))?;
    for (list, lines) in [("include", include), ("ignore", ignore)] {
        pattern::check_list(list, lines)
            .map_err(|message| Violation::invalid(&format!("/{list}"), message))?;
    }
    Ok(())
}

pub fn check(catalog: Option<&Catalog>, settings: &Settings) -> Result<(), Violation> {
    check_patterns(settings.include, settings.ignore)?;
    check_settled(catalog, settings)
}

/// Everything but the compiling of the lists: what a write is judged on in
/// its transaction. Checking the default type requires a catalog.
pub fn check_settled(catalog: Option<&Catalog>, settings: &Settings) -> Result<(), Violation> {
    if let Some(states) = settings.state {
        check_states(states).map_err(|fault| match fault {
            StateFault::Empty => Violation::invalid(
                "/query/state",
                "query.state names no state, so the query would hold nothing.",
            ),
            StateFault::Unknown(index) => Violation::invalid(
                &format!("/query/state/{}", token(index)),
                format!(
                    "query.state names {:?}, and a folder holds active and archived items.",
                    states[index]
                ),
            ),
        })?;
    }
    if let Some(filter) = settings.filter {
        check_filter(filter)?;
    }
    if let Some(Beneath::File(path)) = settings.beneath.map(Beneath::of) {
        check_beneath_file(path)
            .map_err(|message| Violation::new("/query/beneath", Code::ValidationError, message))?;
    }
    validation::tags(settings.tags)
        .map_err(|error| Violation::new("/defaults/tags", error.code, error.message))?;
    if let Some(properties) = settings.properties {
        validation::property_names(properties)
            .and_then(|()| integers::refuse_in_value(properties))
            .map_err(|error| Violation::new("/defaults/properties", error.code, error.message))?;
    }
    for (type_id, directory) in settings.first_placement {
        check_placement(type_id, directory).map_err(|message| {
            Violation::new(
                &format!("/first_placement/{}", token(type_id)),
                Code::ValidationError,
                message,
            )
        })?;
    }
    pattern::check_text(settings.include, settings.ignore)
        .map_err(|(list, message)| Violation::invalid(&format!("/{list}"), message))?;
    check_threshold("removal_threshold", settings.removal)?;
    if let Some(seconds) = settings.full_pass_interval_seconds
        && !(FULL_PASS_SECONDS.contains(&seconds) && seconds.fract() == 0.0)
    {
        return Err(Violation::invalid(
            "/full_pass_interval_seconds",
            "full_pass_interval_seconds is a whole number of seconds from 60 to 86400.",
        ));
    }
    check_threshold("addition_threshold", settings.addition)?;
    if let Some(catalog) = catalog {
        check_default_type(catalog, settings.types, settings.default_type)
            .map_err(|message| Violation::invalid("/defaults/type", message))?;
    }
    let held = settings.tier.unwrap_or("library");
    match settings.default_tier {
        Some(tier) if held != "all" && held != tier => Err(Violation::invalid(
            "/defaults/tier",
            format!(
                "a new file would be made at the {tier} tier, and the query holds the {held} tier"
            ),
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let entries = [
            ("core.note", None),
            ("core.task", None),
            ("core.media", None),
            ("core.media.photo", Some("core.media")),
            ("app.acme.setting", None),
            ("app.other.setting", Some("core.note")),
        ];
        Catalog::from_wire(
            &entries
                .iter()
                .map(|(id, parent)| {
                    serde_json::from_value(serde_json::json!({
                        "id": id,
                        "parent": parent,
                    }))
                    .unwrap()
                })
                .collect::<Vec<_>>(),
            None,
        )
    }

    fn lines(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| line.to_string()).collect()
    }

    fn judged(types: &[&str], default_type: Option<&str>) -> Result<(), Violation> {
        check(
            Some(&catalog()),
            &Settings {
                types: &lines(types),
                default_type,
                ..Settings::default()
            },
        )
    }

    #[test]
    fn beneath_names_an_item_or_a_file_inside_the_folder() {
        let id = "01a00000-0000-7000-8000-000000000001";
        assert_eq!(Beneath::of(id), Beneath::Item(id));
        assert_eq!(
            Beneath::of("Projects/Alpha.md"),
            Beneath::File("Projects/Alpha.md")
        );
        for good in ["Alpha.md", "Projects/Alpha.md", "a b/c.d/Écrit.markdown"] {
            assert!(check_beneath_file(good).is_ok(), "{good}");
        }
        for bad in [
            "",
            "/Projects/Alpha.md",
            "../Alpha.md",
            "Projects/../Alpha.md",
            "Projects//Alpha.md",
            "./Alpha.md",
            "Projects/",
            "Projects",
            ".marfa/folder.yaml",
            ".MARFA/folder.yaml",
            "C:/Alpha.md",
            "Projects\\Alpha.md",
            "Alpha\u{0}.md",
            "01a00000-0000-4000-8000-000000000001",
        ] {
            let refused = check_beneath_file(bad).unwrap_err();
            assert!(refused.contains("query.beneath"), "{bad}: {refused}");
        }
    }

    #[test]
    fn a_path_in_beneath_is_judged_with_the_settings() {
        let refused = check(
            Some(&catalog()),
            &Settings {
                beneath: Some("../x.md"),
                ..Settings::default()
            },
        )
        .unwrap_err();
        assert_eq!(refused.path, "/query/beneath");
        let item = "01a00000-0000-7000-8000-000000000001";
        for held in [item, "Projects/Alpha.md"] {
            let settings = Settings {
                beneath: Some(held),
                ..Settings::default()
            };
            assert!(check(Some(&catalog()), &settings).is_ok(), "{held}");
        }
    }

    #[test]
    fn a_default_type_outside_the_query_is_refused() {
        let refused = judged(&["core.note"], Some("core.task")).unwrap_err();
        assert_eq!(refused.path, "/defaults/type");
        assert!(refused.message.contains("core.task"), "{refused:?}");
        assert!(judged(&["core.note"], Some("core.note")).is_ok());
        assert!(judged(&["core.media"], Some("core.media.photo")).is_ok());
        assert!(judged(&["core.media.photo"], Some("core.media")).is_err());
        assert!(judged(&[], Some("core.task")).is_ok());
    }

    #[test]
    fn a_hidden_type_is_under_the_system_or_the_app_root_and_no_other() {
        for hidden in ["system.folder", "app.acme.setting"] {
            assert!(is_hidden(hidden), "{hidden}");
            assert!(!holds_type(&catalog(), &lines(&["*"]), hidden), "{hidden}");
        }
        for shown in ["core.note", "user.recipe", "application.x", "apple.pie"] {
            assert!(!is_hidden(shown), "{shown}");
        }
        assert!(is_system("system.folder"));
        assert!(!is_system("app.acme.setting"));
    }

    #[test]
    fn a_visible_type_takes_no_hidden_subtype_and_a_hidden_type_takes_only_its_own() {
        let declared = lines(&["core.note"]);
        assert!(declares_type(&catalog(), &declared, "core.note"));
        assert!(
            !declares_type(&catalog(), &declared, "app.other.setting"),
            "a visible type took its hidden subtype"
        );
        let beside = lines(&["core.note", "app.acme.setting"]);
        assert!(declares_type(&catalog(), &beside, "app.acme.setting"));
        assert!(
            !declares_type(&catalog(), &beside, "app.other.setting"),
            "naming one hidden type opened another"
        );
        let named = lines(&["app.other.setting"]);
        assert!(declares_type(&catalog(), &named, "app.other.setting"));
        for (wildcard, hidden) in [
            ("app.*", "app.acme.setting"),
            ("app.acme.*", "app.acme.setting"),
            ("system.*", "system.folder"),
        ] {
            assert!(
                !declares_type(&catalog(), &lines(&[wildcard]), hidden),
                "{wildcard} opened a hidden type"
            );
        }
        assert!(
            declares_type(&catalog(), &lines(&["core.*"]), "core.note"),
            "a visible wildcard took nothing"
        );
        assert!(!holds_type(
            &catalog(),
            &lines(&["core.note"]),
            "app.other.setting"
        ));
    }

    #[test]
    fn the_star_holds_every_type_but_the_system_types() {
        for types in [&["*"][..], &[" * "], &["*", "core.note"]] {
            assert!(judged(types, Some("core.task")).is_ok(), "{types:?}");
        }
        assert!(!holds_type(&catalog(), &lines(&["*"]), "system.folder"));
        assert_eq!(slice_types(&lines(&[" * ", "core.note"])), lines(&["*"]));
        assert_eq!(slice_types(&lines(&[" core.note "])), lines(&["core.note"]));
    }

    #[test]
    fn a_line_that_is_no_pattern_is_refused_in_either_list() {
        for bad in ["{a,b", "a{b", "[z-a]"] {
            let include = lines(&[bad]);
            let refused = check(
                Some(&catalog()),
                &Settings {
                    include: &include,
                    ..Settings::default()
                },
            )
            .unwrap_err();
            assert_eq!(refused.path, "/include", "{bad}");
            assert!(refused.message.contains(bad), "{refused:?}");
            let refused = check(
                Some(&catalog()),
                &Settings {
                    ignore: &include,
                    ..Settings::default()
                },
            )
            .unwrap_err();
            assert_eq!(refused.path, "/ignore", "{bad}");
        }
        let sound = lines(&["*.md", "{a,b}/", "!keep.md", "# a comment", "", "[abc"]);
        assert!(
            check(
                Some(&catalog()),
                &Settings {
                    include: &sound,
                    ignore: &sound,
                    ..Settings::default()
                }
            )
            .is_ok()
        );
    }

    fn patterns(include: &[String], ignore: &[String]) -> Result<(), Violation> {
        check(
            None,
            &Settings {
                include,
                ignore,
                ..Settings::default()
            },
        )
    }

    #[test]
    fn lists_that_compile_past_the_bound_are_refused() {
        let wild = vec!["?".repeat(500); 12];
        let refused = patterns(&wild, &[]).unwrap_err();
        assert_eq!(refused.path, "/include");
        assert!(refused.message.contains("too long"), "{refused:?}");
        let refused = patterns(&[], &wild).unwrap_err();
        assert_eq!(refused.path, "/ignore");
        let some = vec!["?".repeat(500)];
        assert!(patterns(&some, &some).is_ok());
    }

    #[test]
    fn lists_that_hold_too_much_text_together_are_refused() {
        let line = "a".repeat(1_000);
        let half = vec![line; 4];
        assert!(patterns(&half, &[]).is_ok());
        let refused = patterns(&half, &half).unwrap_err();
        assert_eq!(refused.path, "/ignore");
        assert!(refused.message.contains("characters"), "{refused:?}");
    }

    fn placed(directory: &str) -> Result<(), Violation> {
        check(
            None,
            &Settings {
                first_placement: &[("core.note", directory)],
                ..Settings::default()
            },
        )
    }

    #[test]
    fn a_placement_outside_the_folder_is_refused() {
        for outside in ["/abs", "C:\\x", "C:x", "a\\b", "a/../b", "..", "a\0b"] {
            assert!(placed(outside).is_err(), "{outside}");
        }
        for inside in ["Notes", "a/b", "./a", "Notes/2026"] {
            assert!(placed(inside).is_ok(), "{inside}");
        }
    }

    #[test]
    fn a_default_tier_the_query_does_not_hold_is_refused() {
        let judged = |tier: Option<&str>, default_tier: Option<&str>| {
            check(
                None,
                &Settings {
                    tier,
                    default_tier,
                    ..Settings::default()
                },
            )
        };
        assert_eq!(
            judged(None, Some("feed")).unwrap_err().path,
            "/defaults/tier"
        );
        assert!(judged(Some("library"), Some("feed")).is_err());
        assert!(judged(Some("feed"), Some("library")).is_err());
        for (tier, default_tier) in [(None, Some("library")), (Some("all"), Some("feed"))] {
            assert!(judged(tier, default_tier).is_ok(), "{tier:?}");
        }
    }

    #[test]
    fn a_threshold_and_an_interval_hold_their_bounds() {
        let removal = |files, fraction, ceiling| {
            check(
                None,
                &Settings {
                    removal: Threshold {
                        files: Some(files),
                        fraction: Some(fraction),
                        ceiling: Some(ceiling),
                    },
                    ..Settings::default()
                },
            )
        };
        assert!(removal(MOST_FILES, 1.0, MOST_FILES).is_ok());
        for (files, fraction, ceiling) in [
            (MOST_FILES + 2.0, 0.5, 1.0),
            (-1.0, 0.5, 1.0),
            (1.5, 0.5, 1.0),
            (1.0, 1.1, 1.0),
            (1.0, 0.5, -1.0),
            (1.0, 0.5, 1.5),
            (1.0, 0.5, MOST_FILES + 2.0),
        ] {
            assert!(
                removal(files, fraction, ceiling).is_err(),
                "{files} {fraction} {ceiling}"
            );
        }
        let interval = |seconds: f64| {
            check(
                None,
                &Settings {
                    full_pass_interval_seconds: Some(seconds),
                    ..Settings::default()
                },
            )
        };
        for seconds in [60.0, 86_400.0] {
            assert!(interval(seconds).is_ok(), "{seconds}");
        }
        for seconds in [59.0, 86_401.0, 60.5, f64::NAN] {
            assert!(interval(seconds).is_err(), "{seconds}");
        }
    }

    #[test]
    fn a_state_a_filter_and_a_default_a_folder_cannot_hold_are_refused() {
        let states = lines(&["active", "deleted"]);
        let refused = check(
            None,
            &Settings {
                state: Some(&states),
                ..Settings::default()
            },
        )
        .unwrap_err();
        assert_eq!(refused.path, "/query/state/1");
        assert!(
            check(
                None,
                &Settings {
                    state: Some(&[]),
                    ..Settings::default()
                }
            )
            .is_err()
        );
        let backref = check(
            None,
            &Settings {
                filter: Some("backref[parent-of] exists"),
                ..Settings::default()
            },
        )
        .unwrap_err();
        assert_eq!(backref.path, "/query/filter");
        let relative = check(
            None,
            &Settings {
                filter: Some("type eq \"a.b\" AND (updated_at gt today-7 OR tags exists)"),
                ..Settings::default()
            },
        )
        .unwrap_err();
        assert_eq!(relative.path, "/query/filter");
        assert!(
            relative.message.contains("relative to today"),
            "{}",
            relative.message
        );
        assert!(backref.message.contains("backref"), "{backref:?}");
        let grouped = check(
            None,
            &Settings {
                filter: Some(
                    "state eq \"active\" AND (type eq \"a\" OR backref[parent-of] exists)",
                ),
                ..Settings::default()
            },
        )
        .unwrap_err();
        assert_eq!(grouped.path, "/query/filter");
        assert!(grouped.message.contains("backref"), "{grouped:?}");
        assert!(
            check(
                None,
                &Settings {
                    filter: Some(
                        "(edge[parent-of] exists OR tags in [\"a\", \"b\"]) AND state in [\"x\"]"
                    ),
                    ..Settings::default()
                },
            )
            .is_ok()
        );
        let properties = serde_json::json!({ "": 1 });
        let refused = check(
            None,
            &Settings {
                properties: properties.as_object(),
                ..Settings::default()
            },
        )
        .unwrap_err();
        assert_eq!(refused.path, "/defaults/properties");
    }
}
