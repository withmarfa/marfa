use crate::app::access::{Level, Permission};
use crate::app::oauth::naming::{Mark, SendsBack};
use crate::app::oauth::offer::{AdminLevel, AppShown, HolderShown, LevelRow, Reach};

pub fn level(level: Level) -> &'static str {
    match level {
        Level::None => "No Access",
        Level::Read => "Read Only",
        Level::Write => "Read and Edit",
    }
}

pub const CHOOSE_TYPES_WORD: &str = "Each Type…";
pub const EDIT_LINE: &str = "Edit includes adding and deleting.";
pub const LATER_INCLUDED: &str = "Types added later are included.";
pub const LATER_NOT_INCLUDED: &str = "Types added later aren’t included.";
pub const PROFILE_FIELDS: &str = "Name, username, email and picture.";
pub const PROFILE_EDIT_FIELDS: &str =
    "Name, username, email and picture. Editing covers all but the username.";
pub const ADMIN_TITLE: &str = "Settings, keys and more";
pub const ADMIN_GLANCE: &str = "Admin access";
pub const ALSO_WANTS: &str = "It also wants";
pub const ALREADY_ALLOWED: &str = "Already allowed";
pub const ALLOW: &str = "Allow";
pub const DONT_ALLOW: &str = "Don’t Allow";

pub fn admin_level(level: AdminLevel) -> &'static str {
    match level {
        AdminLevel::Full => "Full Access",
        AdminLevel::ReadOnly => "Read Only",
        AdminLevel::None => "No Access",
        AdminLevel::Custom => "Custom…",
    }
}

pub fn later_by_level(levels: &[&str]) -> String {
    let verb = if levels.len() == 1 {
        "includes"
    } else {
        "include"
    };
    format!(
        "{} {verb} types added later. {} does not.",
        and_list(levels),
        CHOOSE_TYPES_WORD.trim_end_matches('…')
    )
}

pub fn counts_when(control: &str, choice: &str) -> String {
    format!(
        "These count when {control} is set to {}.",
        choice.trim_end_matches('…')
    )
}

pub const NOT_REVIEWED: &str =
    "The app’s name comes from this website. Marfa hasn’t reviewed the app.";

pub fn mark(mark: &Mark) -> String {
    match mark {
        Mark::Verified { website } => format!("Verified website: {website}"),
        Mark::Unverified { .. } => "Unverified: any app can use this name.".to_string(),
    }
}

fn place(place: &SendsBack) -> &str {
    match place {
        SendsBack::Website(website) => website,
        SendsBack::ThisDevice => "an app on this device",
    }
}

pub fn sends_back(sends_back: &SendsBack) -> String {
    format!("It sends you back to {}.", place(sends_back))
}

const MOST_IN_A_SENTENCE: usize = 3;

pub struct AppLine {
    pub text: String,
    pub listed: Vec<String>,
}

pub fn app_line(app: &AppShown) -> Option<AppLine> {
    let mut sentences = Vec::new();
    if let (Mark::Unverified { .. }, Some(host)) = (&app.mark, &app.document_host) {
        sentences.push(format!("Its details come from {host}."));
    }
    let others: Vec<&str> = app.other_places().into_iter().map(place).collect();
    let origins: Vec<&str> = app
        .web_origins
        .iter()
        .map(|origin| origin.strip_prefix("https://").unwrap_or(origin))
        .collect();
    let web = !origins.is_empty();
    let named = if web { origins } else { others };
    let long = named.len() > MOST_IN_A_SENTENCE;
    if !named.is_empty() {
        let allowed = match (web, long) {
            (false, false) => format!("it send you to {}.", and_list(&named)),
            (false, true) => "it send you to these places:".to_string(),
            (true, false) => format!("{} reach Marfa from your browser.", and_list(&named)),
            (true, true) => "these websites reach Marfa from your browser:".to_string(),
        };
        sentences.push(format!("Allowing it also lets {allowed}"));
    }
    let listed = if long { named } else { Vec::new() };
    (!sentences.is_empty()).then(|| AppLine {
        text: sentences.join(" "),
        listed: listed.into_iter().map(str::to_string).collect(),
    })
}

pub fn vendors_line(vendors: &[String]) -> Option<String> {
    let named: Vec<&str> = vendors.iter().map(String::as_str).collect();
    (!named.is_empty()).then(|| {
        format!(
            "It says it’s the app that keeps data under {}. Allowing it also lets it reach that data.",
            and_list(&named)
        )
    })
}

pub const HOLDERS_LINE: &str = "These sign-ins have that data now:";

pub fn holder_place(holder: &HolderShown) -> String {
    let hosts: Vec<&str> = holder.destinations.iter().map(String::as_str).collect();
    match (hosts.is_empty(), holder.command_line) {
        (false, _) => and_list(&hosts),
        (true, true) => "the command line".to_string(),
        (true, false) => "a device".to_string(),
    }
}

fn and_list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => (*one).to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

pub const POWER_COUNT: usize = POWERS.len();

pub struct PowerWords {
    pub title: &'static str,
    pub note: Option<&'static str>,
}

const POWERS: [(&str, PowerWords); 14] = [
    (
        "keys.mint",
        PowerWords {
            title: "Make keys",
            note: Some("They hold no more than this app does."),
        },
    ),
    (
        "keys.manage",
        PowerWords {
            title: "Manage every key",
            note: Some("With Make keys, it can make keys that outlast its access."),
        },
    ),
    (
        "grants.manage",
        PowerWords {
            title: "Disconnect other apps",
            note: None,
        },
    ),
    (
        "config.manage",
        PowerWords {
            title: "Change settings",
            note: None,
        },
    ),
    (
        "instance.read",
        PowerWords {
            title: "See server health",
            note: None,
        },
    ),
    (
        "instance.maintain",
        PowerWords {
            title: "Run housekeeping and updates",
            note: Some("Some jobs delete data for good."),
        },
    ),
    (
        "schema.write",
        PowerWords {
            title: "Replace or remove types",
            note: None,
        },
    ),
    (
        "blobs.manage",
        PowerWords {
            title: "Read and manage every file",
            note: Some("Includes files on items you don’t allow."),
        },
    ),
    (
        "webhooks.manage",
        PowerWords {
            title: "Manage webhooks",
            note: None,
        },
    ),
    (
        "connectors.manage",
        PowerWords {
            title: "Manage connectors",
            note: None,
        },
    ),
    (
        "audit.read",
        PowerWords {
            title: "Read the activity log",
            note: None,
        },
    ),
    (
        "items.purge",
        PowerWords {
            title: "Empty the trash",
            note: None,
        },
    ),
    (
        "backups.manage",
        PowerWords {
            title: "Back up and restore",
            note: Some("It can restore items outside its usual access."),
        },
    ),
    (
        "sign_ins.manage",
        PowerWords {
            title: "Manage sign-ins and passkeys",
            note: Some("Includes changing your password."),
        },
    ),
];

pub fn power_rank(literal: &str) -> usize {
    POWERS
        .iter()
        .position(|(word, _)| *word == literal)
        .unwrap_or(POWERS.len())
}

pub fn power(literal: &str) -> Option<&'static PowerWords> {
    POWERS
        .iter()
        .find(|(word, _)| *word == literal)
        .map(|(_, words)| words)
}

pub fn lower_first(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_lowercase().chain(characters).collect(),
        None => String::new(),
    }
}

pub fn title(reach: Reach, pattern: &str, label: Option<&str>) -> String {
    let own = match (reach, pattern) {
        (Reach::Type, "*") => Some("Your items"),
        (Reach::Type, "user.*") => Some("Your custom types"),
        (Reach::Type, "core.*") => Some("Built-in types"),
        (Reach::Type, "common.*") => Some("Shared types"),
        (Reach::Type, "app.*") => Some("Every app’s own data"),
        (Reach::Type, "system.view") => Some("Saved views"),
        (Reach::Content, _) => Some("Your content"),
        (Reach::Edge, "edge.*") => Some("Links between items"),
        (Reach::Extension, "extension.*") => Some("Details apps keep on your items"),
        (Reach::Metadata, "metadata") => Some("Definitions on your server"),
        (Reach::Metadata, "metadata.types") => Some("Custom data types"),
        (Reach::Metadata, "metadata.edge_types") => Some("Custom relationship types"),
        (Reach::Profile, "profile") => Some("Your profile"),
        (Reach::Profile, "profile.name") => Some("Name"),
        (Reach::Profile, "profile.username") => Some("Username"),
        (Reach::Profile, "profile.email") => Some("Email address"),
        (Reach::Profile, "profile.avatar") => Some("Avatar"),
        _ => None,
    };
    if let Some(own) = own {
        return own.to_string();
    }
    if let Some(label) = label {
        return label.to_string();
    }
    match (reach, pattern.strip_suffix(".*")) {
        (Reach::Type, Some(root))
            if root.strip_prefix("app.").is_some_and(|v| !v.contains('.')) =>
        {
            format!("{}’s own data", &root["app.".len()..])
        }
        (Reach::Type, Some(root)) => format!("All types under {root}"),
        (Reach::Edge, Some(root)) => {
            format!("Links under {}", root.strip_prefix("edge.").unwrap_or(root))
        }
        (Reach::Extension, _) => {
            let namespace = namespace_of(pattern);
            format!("Details kept under {namespace}")
        }
        _ => pattern.to_string(),
    }
}

fn namespace_of(pattern: &str) -> &str {
    pattern.strip_prefix("extension.").unwrap_or(pattern)
}

pub fn included_line(wider: &str, whole: &[&str], reading: &[&str]) -> String {
    let (at, reads_at) = (whole.join(" or "), reading.join(" or "));
    match (whole, reading) {
        (_, []) => format!("Included in “{wider}” when that’s {at}."),
        ([], _) => format!("Reading is included in “{wider}” when that’s {reads_at}."),
        _ => format!(
            "Included in “{wider}” when that’s {at}, and only reading when that’s {reads_at}."
        ),
    }
}

pub const NOTHING_THERE: &str = "Nothing is kept there yet";

pub fn reach_line(covers: &[String]) -> String {
    if covers.is_empty() {
        "Covers what exists today, and anything added later".to_string()
    } else {
        format!(
            "Covers {} today, and anything added later",
            covers.join(", ")
        )
    }
}

fn edge_line(pattern: &str) -> Option<&'static str> {
    Some(match pattern.strip_prefix("edge.")? {
        "about" => "Which items are about other items",
        "attached-to" => "Which items are attached to others",
        "comments-on" => "Which items are comments on others",
        "derived-from" => "Which items were made from others",
        "excerpt-of" => "Which items are excerpts of others",
        "in-collection" => "Which items are in collections",
        "in-folder" => "Which files sit in synced folders",
        "in-thread" => "Which items are messages in threads",
        "parent-of" => "Which items sit inside others",
        "references" => "Which items mention others",
        "supersedes" => "Which items replace others",
        "*" => "Every kind of link between items",
        _ => return None,
    })
}

pub fn description(row: &LevelRow) -> Option<String> {
    let writes = row
        .choices
        .iter()
        .any(|choice| choice.level == Level::Write);
    let verb = if writes { "Read and change" } else { "Read" };
    if row.nothing_there {
        let space = row
            .pattern
            .trim_start_matches("edge.")
            .trim_end_matches(".*");
        return Some(match row.reach {
            Reach::Edge => format!("{verb} the links later kept under {space}, whoever keeps them"),
            _ => format!("{verb} what is later kept under {space}, whoever keeps it"),
        });
    }
    match (row.reach, row.pattern.as_str()) {
        (Reach::Extension, pattern) => {
            let (verb, needs) = if writes {
                (
                    "Read, change and delete",
                    "Needs the same access to the item.",
                )
            } else {
                ("Read", "Needs access to the item.")
            };
            let kept = match namespace_of(pattern) {
                "*" => "details any app keeps on your items".to_string(),
                namespace => {
                    format!("details kept on your items under {namespace}, whoever added them")
                }
            };
            return Some(format!("{verb} {kept}. {needs}"));
        }
        (Reach::Type, "app.*") => {
            return Some(format!("{verb} what other apps keep for themselves"));
        }
        (Reach::Type, pattern) => {
            if let Some(vendor) = pattern
                .strip_prefix("app.")
                .and_then(|rest| rest.strip_suffix(".*"))
                .filter(|vendor| !vendor.contains('.'))
            {
                return Some(format!("{verb} what the {vendor} app keeps for itself"));
            }
        }
        _ => {}
    }
    let text = match (row.reach, row.pattern.as_str()) {
        (Reach::Edge, pattern) => {
            return edge_line(pattern).map(str::to_string).or_else(|| {
                row.description
                    .as_deref()
                    .filter(|text| text.len() <= 100)
                    .map(str::to_string)
            });
        }
        (Reach::Metadata, "metadata") => "The types and relationship types you have defined",
        (Reach::Metadata, "metadata.types") => "The kinds of item you have defined",
        (Reach::Metadata, "metadata.edge_types") => "The kinds of link you have defined",
        _ => return None,
    };
    Some(text.to_string())
}

pub fn gives(
    reach: Reach,
    pattern: &str,
    label: Option<&str>,
    level: Level,
) -> (&'static str, String) {
    let own = title(reach, pattern, label);
    let (verb, object) = match reach {
        Reach::Profile => (
            if level == Level::Write {
                "See and edit"
            } else {
                "See"
            },
            match pattern {
                "profile" => "your profile".to_string(),
                "profile.name" => "your name".to_string(),
                "profile.username" => "your username".to_string(),
                "profile.email" => "your email".to_string(),
                "profile.avatar" => "your picture".to_string(),
                _ => lower_first(&own),
            },
        ),
        _ => (
            reads(level),
            match (reach, pattern) {
                (Reach::Type, "*") => "all your items".to_string(),
                (Reach::Type, "system.view") => lower_first(&own),
                (Reach::Type, _) if pattern.contains('*') => lower_first(&own),
                (Reach::Type, _) => format!("{own} items"),
                (Reach::Content, _) => "your content".to_string(),
                (Reach::Edge, "edge.*") => "links between items".to_string(),
                (Reach::Edge, _) if own.starts_with("Links") => lower_first(&own),
                (Reach::Edge, _) => format!("{own} links"),
                (Reach::Metadata, "metadata") => "definitions on your server".to_string(),
                _ => lower_first(&own),
            },
        ),
    };
    (verb, object)
}

fn reads(level: Level) -> &'static str {
    if level == Level::Write {
        "Read and edit"
    } else {
        "Read"
    }
}

pub fn symbol(reach: Reach) -> &'static str {
    match reach {
        Reach::Edge => "link",
        Reach::Profile => "person",
        Reach::Type | Reach::Content | Reach::Extension | Reach::Metadata => "items",
    }
}

pub fn admin_gives(powers: &[String]) -> String {
    if powers.len() >= POWERS.len() {
        ADMIN_GLANCE.to_string()
    } else {
        format!("{ADMIN_GLANCE}: {}", powers.join(", "))
    }
}

pub fn read_only_line(powers: &[Permission]) -> String {
    let held: Vec<&str> = powers
        .iter()
        .filter_map(|power| match power {
            Permission::InstanceRead => Some("server health"),
            Permission::AuditRead => Some("the activity log"),
            _ => None,
        })
        .collect();
    format!(
        "{} is {}.",
        admin_level(AdminLevel::ReadOnly),
        and_list(&held)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_names_only_what_it_holds_of_the_powers_asked() {
        assert_eq!(
            read_only_line(&[Permission::InstanceRead, Permission::AuditRead]),
            "Read Only is server health and the activity log."
        );
        assert_eq!(
            read_only_line(&[Permission::InstanceRead]),
            "Read Only is server health."
        );
        assert_eq!(
            read_only_line(&[Permission::AuditRead]),
            "Read Only is the activity log."
        );
    }

    #[test]
    fn an_extension_is_titled_and_summed_up_as_details_an_app_keeps() {
        for (pattern, titled, given) in [
            (
                "extension.*",
                "Details apps keep on your items",
                "details apps keep on your items",
            ),
            (
                "extension.app.cursor",
                "Details kept under app.cursor",
                "details kept under app.cursor",
            ),
        ] {
            assert_eq!(title(Reach::Extension, pattern, None), titled);
            assert_eq!(
                gives(Reach::Extension, pattern, None, Level::Write),
                ("Read and edit", given.to_string())
            );
            assert_eq!(
                gives(Reach::Extension, pattern, None, Level::Read),
                ("Read", given.to_string())
            );
        }
    }

    #[test]
    fn the_view_type_is_named_as_saved_views() {
        assert_eq!(
            title(Reach::Type, "system.view", Some("View")),
            "Saved views"
        );
        for (level, verb) in [(Level::Write, "Read and edit"), (Level::Read, "Read")] {
            assert_eq!(
                gives(Reach::Type, "system.view", None, level),
                (verb, "saved views".to_string())
            );
        }
    }

    #[test]
    fn an_app_namespace_row_says_whose_data_it_covers() {
        assert_eq!(title(Reach::Type, "app.*", None), "Every app’s own data");
        assert_eq!(title(Reach::Type, "app.acme.*", None), "acme’s own data");
        assert_eq!(
            title(Reach::Type, "app.acme.widget", Some("Widget")),
            "Widget"
        );
        assert_eq!(title(Reach::Type, "acme.*", None), "All types under acme");
    }
}
