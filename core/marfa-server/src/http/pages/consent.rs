use askama::Template;

use super::mark::MarkShown;
use super::{Needs, Page, document, render_body};
use super::{messages, words};
use crate::app::access::{Level, Permission};
use crate::app::oauth::offer::{
    Admin, AdminLevel, Choice, LevelRow, Offer, Post, Reach, choose_types, included_at, powers_at,
    types_field, types_parent,
};
use crate::app::refusal::Result;

#[derive(Debug, Clone)]
pub enum Answering {
    Authorization(String),
    Device(String),
}

#[derive(Debug, Clone)]
pub struct Consent {
    pub offer: Offer,
    pub answering: Answering,
    pub again: Option<Post>,
}

struct HolderRow {
    name: String,
    place: String,
}

struct Pick {
    value: String,
    word: &'static str,
    selected: bool,
}

struct Ident {
    id: String,
    text: String,
}

struct Row {
    id: String,
    field: String,
    title: String,
    lines: Vec<String>,
    ident: Option<Ident>,
    now: Option<&'static str>,
    options: Vec<Pick>,
}

impl Row {
    fn line_id(&self, index: usize) -> String {
        format!("{}-line-{index}", self.id)
    }

    fn now_id(&self) -> String {
        format!("{}-now", self.id)
    }

    fn described_by(&self) -> String {
        let lines = (0..self.lines.len()).map(|index| self.line_id(index));
        let ident = self.ident.iter().map(|ident| ident.id.clone());
        let now = self.now.iter().map(|_| self.now_id());
        lines.chain(ident).chain(now).collect::<Vec<_>>().join(" ")
    }
}

struct DataRow {
    row: Row,
    types: Vec<Row>,
    choose: String,
    /// Without scripts every type row shows, and counts only under Each Type.
    counts: String,
}

struct PowerRow {
    id: String,
    title: String,
    line: Option<&'static str>,
    options: [Pick; 2],
}

impl PowerRow {
    fn note_id(&self) -> String {
        if self.line.is_some() {
            format!("{}-note", self.id)
        } else {
            String::new()
        }
    }
}

struct AdminRow {
    level: Row,
    powers: Vec<PowerRow>,
    /// Without scripts every power row shows, and counts only under Custom.
    counts: String,
    /// Shown under the box at Read Only, and always without scripts, since no choice shows it.
    read_only: Option<String>,
    asked: String,
}

/// A row of the summary box, or of what the app already holds. The object may carry a type's own
/// name, so it is drawn in its own direction; a row with no verb is all one phrase.
struct Glance {
    symbol: &'static str,
    verb: &'static str,
    object: String,
}

struct ItemsAfter {
    edit: Option<&'static str>,
    later_by: Option<String>,
    /// The values of the row that grant a level reaching types added later, which the page's
    /// script reads as a list divided by `|`.
    later_at: String,
    later_not_at: String,
    /// Without scripts, which levels reach types added later.
    later_by_level: String,
}

struct Titled {
    title: String,
    type_id: Option<String>,
}

fn titled(row: &LevelRow) -> Titled {
    Titled {
        title: words::title(row.reach, &row.pattern, row.label.as_deref()),
        type_id: (row.reach == Reach::Type && !row.pattern.contains('*'))
            .then(|| row.pattern.clone()),
    }
}

fn chosen_of(row: &LevelRow, posted: Option<&[String]>) -> String {
    let Some(posted) = posted else {
        return row.selected.clone();
    };
    if let Some(choice) = row
        .choices
        .iter()
        .rev()
        .find(|choice| !choice.value.is_empty() && posted.contains(&choice.value))
    {
        return choice.value.clone();
    }
    let choose = choose_types(&row.pattern);
    if !row.types.is_empty() && posted.contains(&choose) {
        return choose;
    }
    String::new()
}

fn level_word(level: Level, yes_or_no: bool) -> &'static str {
    match (yes_or_no, level) {
        (true, Level::None) => words::DONT_ALLOW,
        (true, _) => words::ALLOW,
        (false, level) => words::level(level),
    }
}

fn option_of(choice: &Choice, selected: &str, yes_or_no: bool) -> Pick {
    Pick {
        value: choice.value.clone(),
        word: level_word(choice.level, yes_or_no),
        selected: choice.value == selected,
    }
}

struct Numbering<'a> {
    next: usize,
    shared: Vec<Titled>,
    drawn: Vec<&'a LevelRow>,
}

impl Numbering<'_> {
    fn row(&mut self, row: &LevelRow, field: &str, posted: Option<&[String]>) -> Row {
        self.next += 1;
        let own = titled(row);
        let clashes = own.type_id.as_ref().is_some_and(|id| {
            self.shared
                .iter()
                .any(|other| other.title == own.title && other.type_id.as_ref() != Some(id))
        });
        let mut lines = Vec::new();
        if let Some(text) = words::description(row) {
            lines.push(text);
        }
        if row.nothing_there {
            lines.push(words::NOTHING_THERE.to_string());
        } else if row.open_ended && row.types.is_empty() {
            lines.push(words::reach_line(&row.covers));
        }
        lines.extend(
            self.drawn
                .iter()
                .filter(|wider| types_parent(field) != Some(&wider.pattern))
                .filter_map(|wider| {
                    let at = included_at(row, wider)?;
                    let words_of = |levels: &[Level]| -> Vec<&str> {
                        levels
                            .iter()
                            .map(|level| level_word(*level, wider.yes_or_no))
                            .collect()
                    };
                    Some(words::included_line(
                        &titled(wider).title,
                        &words_of(&at.whole),
                        &words_of(&at.reading),
                    ))
                }),
        );
        let chosen = chosen_of(row, posted);
        let mut options: Vec<Pick> = row
            .choices
            .iter()
            .rev()
            .map(|choice| option_of(choice, &chosen, row.yes_or_no))
            .collect();
        if !row.types.is_empty() {
            let value = choose_types(&row.pattern);
            options.push(Pick {
                selected: chosen == value,
                value,
                word: words::CHOOSE_TYPES_WORD,
            });
        }
        Row {
            id: format!("row-{}", self.next),
            field: field.to_string(),
            ident: clashes.then(|| Ident {
                id: format!("ident-{}", self.next),
                text: row.pattern.clone(),
            }),
            now: (row.held != Level::None).then(|| words::level(row.held)),
            title: own.title,
            lines,
            options,
        }
    }
}

fn power_title(power: Permission) -> String {
    words::power(power.word())
        .map_or_else(|| power.word().to_string(), |words| words.title.to_string())
}

fn power_row(index: usize, power: Permission, allowed: bool) -> PowerRow {
    PowerRow {
        id: format!("power-{index}"),
        title: power_title(power),
        line: words::power(power.word()).and_then(|words| words.note),
        options: [
            Pick {
                value: power.word().to_string(),
                word: words::ALLOW,
                selected: allowed,
            },
            Pick {
                value: String::new(),
                word: words::DONT_ALLOW,
                selected: !allowed,
            },
        ],
    }
}

fn admin_row(admin: &Admin, again: Option<&Post>) -> AdminRow {
    let mut ordered = admin.powers.clone();
    ordered.sort_by_key(|power| words::power_rank(power.word()));
    let level = match again {
        None => admin.levels.first().copied(),
        Some(post) => Some(
            admin
                .levels
                .iter()
                .copied()
                .find(|level| post.admin.as_deref() == Some(level.word()))
                .unwrap_or(AdminLevel::None),
        ),
    };
    let read_only = admin.levels.contains(&AdminLevel::ReadOnly).then(|| {
        words::read_only_line(&powers_at(AdminLevel::ReadOnly, &ordered, &[]).unwrap_or_default())
    });
    let asked = if ordered.len() >= words::POWER_COUNT {
        format!("all {}", words::POWER_COUNT)
    } else {
        ordered.len().to_string()
    };
    AdminRow {
        level: Row {
            id: "admin-level".into(),
            field: "admin".into(),
            title: words::ADMIN_TITLE.into(),
            lines: Vec::new(),
            ident: None,
            now: None,
            options: admin
                .levels
                .iter()
                .map(|one| Pick {
                    value: one.word().to_string(),
                    word: words::admin_level(*one),
                    selected: Some(*one) == level,
                })
                .collect(),
        },
        counts: words::counts_when(words::ADMIN_TITLE, words::admin_level(AdminLevel::Custom)),
        read_only,
        asked,
        powers: ordered
            .into_iter()
            .enumerate()
            .map(|(index, power)| {
                let allowed =
                    again.is_none_or(|post| post.powers.iter().any(|row| row == power.word()));
                power_row(index, power, allowed)
            })
            .collect(),
    }
}

fn sorted_titles(powers: &[Permission]) -> Vec<String> {
    let mut ordered = powers.to_vec();
    ordered.sort_by_key(|power| words::power_rank(power.word()));
    ordered
        .iter()
        .map(|power| words::lower_first(&power_title(*power)))
        .collect()
}

fn admin_glance(powers: &[Permission]) -> Glance {
    Glance {
        symbol: "sliders",
        verb: "",
        object: words::admin_gives(&sorted_titles(powers)),
    }
}

fn gets(row: &LevelRow) -> Glance {
    let level = row
        .choices
        .last()
        .map_or(Level::None, |choice| choice.level);
    let (verb, object) = words::gives(row.reach, &row.pattern, row.label.as_deref(), level);
    Glance {
        symbol: words::symbol(row.reach),
        verb,
        object,
    }
}

fn glance(offer: &Offer) -> Vec<Glance> {
    let mut lines: Vec<Glance> = offer.data.iter().chain(&offer.profile).map(gets).collect();
    if let Some(admin) = &offer.admin {
        lines.push(admin_glance(&admin.powers));
    }
    lines
}

fn held_glance(offer: &Offer) -> Vec<Glance> {
    let mut lines: Vec<Glance> = offer
        .held
        .iter()
        .map(|held| {
            let (verb, object) =
                words::gives(held.reach, &held.pattern, held.label.as_deref(), held.level);
            Glance {
                symbol: words::symbol(held.reach),
                verb,
                object,
            }
        })
        .collect();
    if !offer.held_powers.is_empty() {
        lines.push(admin_glance(&offer.held_powers));
    }
    lines
}

#[derive(Template)]
#[template(path = "consent.html")]
struct ConsentBody<'a> {
    view: &'a Consent,
    action: &'static str,
    link_field: &'static str,
    link_value: &'a str,
    heading: &'static str,
    heading_name: &'a str,
    heading_after: &'static str,
    mark: MarkShown,
    app_line: Option<words::AppLine>,
    vendors_line: Option<String>,
    holders_line: &'static str,
    holders: Vec<HolderRow>,
    glance_heading: &'static str,
    allowed_heading: &'static str,
    access_changed: &'static str,
    allow: &'static str,
    dont_allow: &'static str,
    glance: Vec<Glance>,
    held: Vec<Glance>,
    data: Vec<DataRow>,
    items_after: ItemsAfter,
    later_included: &'static str,
    later_excluded: &'static str,
    choices: bool,
    profile: Vec<Row>,
    profile_after: Option<&'static str>,
    admin: Option<AdminRow>,
    custom: &'static str,
    full: &'static str,
    read_only: &'static str,
}

pub fn consent(view: &Consent) -> Result<Page> {
    let (action, link_field, link_value) = match &view.answering {
        Answering::Authorization(query) => {
            ("/auth/consent", "authorization_request", query.as_str())
        }
        Answering::Device(code) => ("/auth/device/consent", "user_code", code.as_str()),
    };
    let offer = &view.offer;
    let drawn: Vec<&LevelRow> = offer.data.iter().chain(&offer.profile).collect();
    let shared: Vec<Titled> = drawn
        .iter()
        .copied()
        .flat_map(|row| std::iter::once(row).chain(&row.types))
        .map(titled)
        .collect();
    let mut numbering = Numbering {
        next: 0,
        shared,
        drawn,
    };
    let again = view.again.as_ref();
    let scopes = again.map(|post| post.scopes.as_slice());
    let data: Vec<DataRow> = offer
        .data
        .iter()
        .map(|row| {
            let row_drawn = numbering.row(row, "scopes", scopes);
            let field = types_field(&row.pattern);
            let posted: Option<Vec<String>> = again.map(|post| {
                post.types
                    .iter()
                    .filter(|(parent, _)| *parent == row.pattern)
                    .map(|(_, literal)| literal.clone())
                    .collect()
            });
            DataRow {
                choose: choose_types(&row.pattern),
                counts: words::counts_when(&row_drawn.title, words::CHOOSE_TYPES_WORD),
                types: row
                    .types
                    .iter()
                    .map(|one| numbering.row(one, &field, posted.as_deref()))
                    .collect(),
                row: row_drawn,
            }
        })
        .collect();
    let profile: Vec<Row> = offer
        .profile
        .iter()
        .map(|row| numbering.row(row, "scopes", scopes))
        .collect();
    let admin = offer.admin.as_ref().map(|admin| admin_row(admin, again));
    let later_row = offer
        .data
        .iter()
        .zip(&data)
        .find(|(_, drawn)| !drawn.types.is_empty());
    let granting: Vec<&Choice> = later_row
        .map(|(row, _)| {
            row.choices
                .iter()
                .filter(|choice| choice.level != Level::None)
                .collect()
        })
        .unwrap_or_default();
    let items_after = ItemsAfter {
        edit: offer.offers_edit.then_some(words::EDIT_LINE),
        later_by: later_row.map(|(_, drawn)| drawn.row.id.clone()),
        later_at: granting
            .iter()
            .map(|choice| choice.value.as_str())
            .collect::<Vec<_>>()
            .join("|"),
        later_not_at: later_row
            .map(|(_, drawn)| drawn.choose.clone())
            .unwrap_or_default(),
        later_by_level: words::later_by_level(
            &granting
                .iter()
                .map(|choice| words::level(choice.level))
                .collect::<Vec<_>>(),
        ),
    };
    let profile_after = offer
        .profile
        .iter()
        .find(|row| row.pattern == "profile")
        .map(|row| {
            if row
                .choices
                .iter()
                .any(|choice| choice.level == Level::Write)
            {
                words::PROFILE_EDIT_FIELDS
            } else {
                words::PROFILE_FIELDS
            }
        });
    let choices = offer.asks_new && (!data.is_empty() || !profile.is_empty() || admin.is_some());
    let device = matches!(view.answering, Answering::Device(_));
    let (heading, heading_name, heading_after) = if device {
        ("Allow this device?", "", "")
    } else if offer.returning && offer.asks_new {
        ("Allow ", offer.app.name.as_str(), " more access?")
    } else {
        ("Allow ", offer.app.name.as_str(), "?")
    };
    let title_text = format!("{heading}{heading_name}{heading_after}");
    let body = render_body(&ConsentBody {
        view,
        action,
        link_field,
        link_value,
        heading,
        heading_name,
        heading_after,
        mark: MarkShown::explained(&offer.app.mark),
        app_line: words::app_line(&offer.app),
        vendors_line: words::vendors_line(&offer.reach.vendors),
        holders_line: words::HOLDERS_LINE,
        holders: offer
            .reach
            .holders
            .iter()
            .map(|holder| HolderRow {
                name: holder.name.clone(),
                place: words::holder_place(holder),
            })
            .collect(),
        glance_heading: if offer.returning && offer.asks_new {
            words::ALSO_WANTS
        } else {
            ""
        },
        allowed_heading: words::ALREADY_ALLOWED,
        access_changed: messages::ACCESS_CHANGED,
        allow: words::ALLOW,
        dont_allow: words::DONT_ALLOW,
        glance: if offer.asks_new {
            glance(offer)
        } else {
            Vec::new()
        },
        held: held_glance(offer),
        data,
        items_after,
        later_included: words::LATER_INCLUDED,
        later_excluded: words::LATER_NOT_INCLUDED,
        choices,
        profile,
        profile_after,
        admin,
        custom: AdminLevel::Custom.word(),
        full: AdminLevel::Full.word(),
        read_only: AdminLevel::ReadOnly.word(),
    })?;
    document(
        &title_text,
        &body,
        Needs {
            connect: true,
            confirm_dialog: offer
                .confirm
                .then_some("Enter your password to allow this."),
        },
    )
}
