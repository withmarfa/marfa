//! With `MARFA_WRITE_PAGE_PREVIEW` set to a folder, the test also writes an HTML file for each
//! state; `README.md` beside `page.css` says how.

use std::fmt::Write as _;
use std::path::Path;

use axum::http::StatusCode;

use super::*;
use crate::app::access::{Level, Permission};
use crate::app::connector_sign_in::Failure;
use crate::app::oauth::naming::{AppNamed, Mark, SendsBack};
use crate::app::oauth::offer::{
    Admin, AppShown, Choice, Held, LevelRow, Offer, Post, Reach, VendorReach, admin_levels,
};

const FOLDER_VARIABLE: &str = "MARFA_WRITE_PAGE_PREVIEW";

const OPEN_CONFIRM_DIALOG: &str = r#"document.getElementById("confirm-dialog").showModal();"#;
const OPEN_DETAILS: &str =
    r#"for (const details of document.querySelectorAll("details")) details.open = true;"#;
const SHOW_HANDOFF_FAILED: &str = r#"document.querySelector("[data-hint]").hidden = true; const late = document.querySelector("[data-late-problem]"); late.textContent = late.dataset.message;"#;
const MISMATCH_BY_SCRIPT: &str = r#"const form = document.querySelector("form[id$=-form]"); form.elements.namedItem("password").value = "harbour-kitchen-lewes"; form.elements.namedItem("confirm_password").value = "harbour-kitchen-leeds"; form.dispatchEvent(new Event("submit", { cancelable: true }));"#;
const SHOW_HANDOFF_WORKING: &str = r#"const working = document.querySelector("[data-handoff-working]"); working.textContent = working.dataset.message;"#;
const OPEN_FIRST_MENU: &str = r#"requestAnimationFrame(() => requestAnimationFrame(() => document.getElementById("more-a1").showPopover()));"#;
const OPEN_CHANGE: &str = r#"document.querySelector("[data-change-password]").click();"#;
const OPEN_ADD: &str = r#"document.querySelector('[data-passkey="add"]').click();"#;
const OPEN_RENAME: &str = r#"document.querySelector('[data-passkey-row="a2"] [data-menu-action="rename-passkey"]').click();"#;
const OPEN_REMOVE: &str = r#"document.querySelector('[data-passkey-row="a2"] [data-menu-action="remove-passkey"]').click();"#;
const ASK_PASSWORD_TO_REMOVE: &str = r#"document.querySelector("[data-confirm-fields]").hidden = false; document.getElementById("confirm-password").disabled = false; document.getElementById("confirm-text").textContent = "Enter your password to confirm it’s you."; if (matchMedia("(pointer: fine)").matches) document.getElementById("confirm-password").focus(); else { const title = document.getElementById("confirm-dialog-title"); title.tabIndex = -1; title.focus(); }"#;
const REMOVE_FAILED: &str = r#"const lede = document.getElementById("confirm-text"); lede.textContent = "Something went wrong. Try again."; lede.classList.add("err");"#;
const WRONG_PASSWORD: &str = r#"const note = document.getElementById("confirm-note"); note.className = "err"; note.textContent = "That password isn’t right."; const field = document.getElementById("confirm-password"); field.setAttribute("aria-invalid", "true"); field.setAttribute("aria-describedby", "confirm-note");"#;
const FILL_NEW_PASSWORDS: &str = r#"for (const id of ["new-password", "new-password-again"]) document.getElementById(id).value = "allotment-lewes";"#;
const WRONG_CURRENT_PASSWORD: &str = r#"const note = document.getElementById("current-note"); note.className = "err"; note.textContent = "That password isn’t right."; document.getElementById("current-password").setAttribute("aria-invalid", "true");"#;
const PASSWORDS_DIFFER: &str = r#"document.getElementById("new-password").value = "allotment-lewes"; document.getElementById("new-password-again").value = "allotment-lewis"; const note = document.getElementById("new-note"); note.className = "err"; note.textContent = "The passwords don’t match."; for (const id of ["new-password", "new-password-again"]) document.getElementById(id).setAttribute("aria-invalid", "true");"#;
const NEW_PASSWORD_TOO_SHORT: &str = r#"for (const id of ["new-password", "new-password-again"]) { const field = document.getElementById(id); field.value = "lewes"; field.setAttribute("aria-invalid", "true"); } const note = document.getElementById("new-note"); note.className = "err"; note.textContent = "Use at least 8 characters.";"#;
const TOO_MANY_PASSWORD_ATTEMPTS: &str = r#"const note = document.getElementById("new-note"); note.className = "err"; note.textContent = "Too many attempts. Try again in 2 minutes.";"#;
const DEVICE_HAS_PASSKEY: &str = r#"const note = document.getElementById("add-note"); note.className = "err"; note.textContent = "This device already has a passkey here."; document.getElementById("passkey-name").setAttribute("aria-invalid", "true");"#;
const NAME_THE_PASSKEY: &str = r#"const note = document.getElementById("rename-note"); note.className = "err"; note.textContent = "Enter a name for the passkey."; const field = document.getElementById("rename-passkey"); field.value = ""; field.setAttribute("aria-invalid", "true");"#;
const NO_PASSKEY_SUPPORT: &str =
    r#"Object.defineProperty(window, "PublicKeyCredential", { value: undefined });"#;
const NOT_A_SECURE_ADDRESS: &str =
    r#"Object.defineProperty(window, "isSecureContext", { value: false });"#;
const SHOW_PASSKEY_LINK: &str =
    r#"document.querySelector('[data-passkey="confirm"]').hidden = false;"#;
const OPEN_CHOOSE: &str = r#"document.querySelector("details.choose").open = true;"#;
const PICK: &str = r#"const pick = (title, word) => { const label = [...document.querySelectorAll("label")].find((one) => one.textContent === title); const select = document.getElementById(label.htmlFor); const option = [...select.options].find((one) => one.text === word); select.value = option.value; select.dispatchEvent(new Event("change")); };"#;
const ITEMS_EACH_TYPE: &str = r#"pick("Your items", "Each Type…");"#;
const ITEMS_READ_ONLY: &str = r#"pick("Your items", "Read Only");"#;
const ITEMS_NO_ACCESS: &str = r#"pick("Your items", "No Access");"#;
const PROFILE_DONT_ALLOW: &str = r#"pick("Your profile", "Don’t Allow");"#;
const ADMIN_READ_ONLY: &str = r#"pick("Settings, keys and more", "Read Only");"#;
const ADMIN_NONE: &str = r#"pick("Settings, keys and more", "No Access");"#;
const ADMIN_CUSTOM: &str = r#"pick("Settings, keys and more", "Custom…");"#;
const CORE_TYPES: [&str; 28] = [
    "Album",
    "Article",
    "Audio",
    "Book",
    "Bookmark",
    "Collection",
    "Conversation",
    "Entity",
    "Episode",
    "Event",
    "File",
    "Film",
    "Game",
    "Highlight",
    "Image",
    "Job",
    "Media",
    "Message",
    "Note",
    "Person",
    "Place",
    "Project",
    "Series",
    "Song",
    "Table",
    "Task",
    "Video",
    "Web Page",
];
const MIXED_TYPE_LEVELS: &str = r#"for (const [title, word] of [["Conversation", "No Access"], ["Message", "No Access"], ["Game", "No Access"], ["Song", "No Access"], ["Album", "No Access"], ["Film", "Read Only"], ["Series", "Read Only"], ["Episode", "Read Only"], ["Person", "Read Only"], ["Place", "Read Only"]]) pick(title, word);"#;
const MIXED_POWERS: &str = r#"const allowed = ["See server health", "Read and manage every file", "Read the activity log", "Back up and restore"]; for (const title of ["Make keys", "Manage every key", "Disconnect other apps", "Change settings", "See server health", "Run housekeeping and updates", "Replace or remove types", "Read and manage every file", "Manage webhooks", "Manage connectors", "Read the activity log", "Empty the trash", "Back up and restore", "Manage sign-ins and passkeys"]) pick(title, allowed.includes(title) ? "Allow" : "Don’t Allow");"#;

struct State {
    slug: &'static str,
    title: &'static str,
    page: Page,
    /// Runs before the page's own script, for a state that needs the browser to lack something.
    before: &'static [&'static str],
    /// Runs after the page's own script, for a state that needs a click: a dialog open, a detail opened.
    after: &'static [&'static str],
    without_javascript: bool,
    choose_open: bool,
}

impl State {
    fn new(slug: &'static str, title: &'static str, page: Result<Page>) -> State {
        State {
            slug,
            title,
            page: page.expect("a preview state did not render"),
            before: &[],
            after: &[],
            without_javascript: false,
            choose_open: false,
        }
    }

    fn before(mut self, scripts: &'static [&'static str]) -> State {
        self.before = scripts;
        self
    }

    fn after(mut self, scripts: &'static [&'static str]) -> State {
        self.after = scripts;
        self
    }

    fn without_javascript(mut self) -> State {
        self.without_javascript = true;
        self
    }

    fn choose_open(mut self) -> State {
        self.choose_open = true;
        self
    }

    fn file(&self) -> String {
        format!("{}.html", self.slug)
    }

    /// The page as the server sends it, with only what a browser needs to show it from a file:
    /// no refresh to a `marfa://` address, and the preview's own script, if the state has one.
    fn document(&self) -> String {
        let mut html = self.page.html().to_owned();
        if self.choose_open {
            html = html.replace(
                "<details class=\"choose\">",
                "<details class=\"choose\" open>",
            );
        }
        if let Some(start) = html.find("<meta http-equiv=\"refresh\"")
            && let Some(length) = html[start..].find('>')
        {
            html.replace_range(start..=start + length, "");
        }
        if self.without_javascript {
            if let Some(start) = html.find("<script nonce=")
                && let Some(length) = html[start..].find("</script>")
            {
                html.replace_range(start..start + length + "</script>".len(), "");
            }
        } else {
            if !self.before.is_empty()
                && let Some(at) = html.find("<script nonce=")
            {
                html.insert_str(
                    at,
                    &format!("<script>{}</script>\n", self.before.join("\n")),
                );
            }
            if !self.after.is_empty()
                && let Some(at) = html.rfind("</body>")
            {
                html.insert_str(at, &format!("<script>{}</script>\n", self.after.join("\n")));
            }
        }
        html
    }
}

const LONG_NAME: &str = "Cardigan Notes Sync and Backup Helper for the Whole Family, including the Shed Inventory, the Seed Catalogue and the Garden Planner Version Two";
const RIGHT_TO_LEFT: &str = "تطبيق الملاحظات";
const LONG_WEBSITE: &str = "sync.notes-and-garden-planner.cardigan-for-the-whole-family.xn--strickjacke-wolle-0vb.example:8443";

fn from_website(website: &str) -> Mark {
    Mark::Unverified {
        sends_back: Some(SendsBack::Website(website.into())),
    }
}

fn from_this_device() -> Mark {
    Mark::Unverified {
        sends_back: Some(SendsBack::ThisDevice),
    }
}

fn verified(website: &str) -> Mark {
    Mark::Verified {
        website: website.into(),
    }
}

fn named(name: &str, mark: Mark) -> Option<AppNamed> {
    Some(AppNamed {
        name: name.into(),
        mark,
    })
}

fn sign_in_view() -> SignIn {
    SignIn {
        username: String::new(),
        return_to: "/".into(),
        asks_login: false,
        app: None,
        problem: None,
        recovered: false,
        passkeys: 0,
        passkey: true,
    }
}

fn level_row(
    reach: Reach,
    pattern: &str,
    label: Option<&str>,
    levels: &[(Level, &str)],
    held: Level,
) -> LevelRow {
    let mut choices = vec![Choice {
        level: held,
        value: String::new(),
    }];
    choices.extend(
        levels
            .iter()
            .filter(|(level, _)| *level > held)
            .map(|(level, value)| Choice {
                level: *level,
                value: (*value).into(),
            }),
    );
    LevelRow {
        reach,
        pattern: pattern.into(),
        held,
        selected: choices
            .last()
            .map(|choice| choice.value.clone())
            .unwrap_or_default(),
        choices,
        open_ended: pattern.contains('*'),
        types: Vec::new(),
        label: label.map(str::to_owned),
        description: None,
        covers: Vec::new(),
        nothing_there: false,
        yes_or_no: false,
    }
}

fn type_row(id: &str, label: &str) -> LevelRow {
    level_row(
        Reach::Type,
        id,
        Some(label),
        &[
            (Level::Read, &format!("{id}:read")),
            (Level::Write, &format!("{id}:write")),
        ],
        Level::None,
    )
}

fn all_data_with(types: &[(&str, &str)]) -> LevelRow {
    let mut row = level_row(
        Reach::Type,
        "*",
        None,
        &[(Level::Read, "*:read"), (Level::Write, "*:write")],
        Level::None,
    );
    row.types = types
        .iter()
        .map(|(id, label)| type_row(id, label))
        .collect();
    row
}

fn all_data_of_every_type() -> LevelRow {
    let ids: Vec<String> = CORE_TYPES
        .iter()
        .map(|label| format!("core.{}", label.to_lowercase().replace(' ', "-")))
        .collect();
    let types: Vec<(&str, &str)> = ids
        .iter()
        .zip(CORE_TYPES)
        .map(|(id, label)| (id.as_str(), label))
        .collect();
    all_data_with(&types)
}

fn all_data() -> LevelRow {
    all_data_with(&[
        ("core.note", "Note"),
        ("core.task", "Task"),
        ("core.event", "Event"),
        ("core.person", "Person"),
        ("user.recipe", "Recipe"),
    ])
}

fn links() -> LevelRow {
    level_row(
        Reach::Edge,
        "edge.*",
        None,
        &[(Level::Read, "edge.*:read"), (Level::Write, "edge.*:write")],
        Level::None,
    )
}

fn extensions() -> LevelRow {
    level_row(
        Reach::Extension,
        "extension.*",
        None,
        &[
            (Level::Read, "extension.*:read"),
            (Level::Write, "extension.*:write"),
        ],
        Level::None,
    )
}

fn definitions() -> LevelRow {
    level_row(
        Reach::Metadata,
        "metadata",
        None,
        &[
            (Level::Read, "metadata:read"),
            (Level::Write, "metadata:write"),
        ],
        Level::None,
    )
}

fn profile_row() -> LevelRow {
    LevelRow {
        yes_or_no: true,
        ..level_row(
            Reach::Profile,
            "profile",
            None,
            &[(Level::Read, "profile:read")],
            Level::None,
        )
    }
}

fn profile_edit_row() -> LevelRow {
    level_row(
        Reach::Profile,
        "profile",
        None,
        &[
            (Level::Read, "profile:read"),
            (Level::Write, "profile:write"),
        ],
        Level::None,
    )
}

fn email_row() -> LevelRow {
    LevelRow {
        yes_or_no: true,
        ..level_row(
            Reach::Profile,
            "profile.email",
            None,
            &[(Level::Read, "profile.email:read")],
            Level::None,
        )
    }
}

fn admin_for(powers: &[&str]) -> Admin {
    let powers: Vec<Permission> = powers
        .iter()
        .map(|word| Permission::from_word(word).expect("a permission"))
        .collect();
    Admin {
        levels: admin_levels(&powers),
        powers,
    }
}

fn admin_all() -> Admin {
    let powers: Vec<Permission> = Permission::ALL
        .into_iter()
        .filter(|power| words::power(power.word()).is_some())
        .collect();
    Admin {
        levels: admin_levels(&powers),
        powers,
    }
}

fn app(name: &str) -> AppShown {
    AppShown {
        name: name.into(),
        mark: from_this_device(),
        client_id: "marfa-mac".into(),
        document_host: None,
        places: vec![SendsBack::ThisDevice],
        web_origins: Vec::new(),
    }
}

fn web_app(name: &str) -> AppShown {
    AppShown {
        mark: from_website("cardigan.app"),
        places: vec![SendsBack::Website("cardigan.app".into())],
        ..app(name)
    }
}

fn going_to(places: &[&str]) -> AppShown {
    AppShown {
        places: places
            .iter()
            .map(|place| SendsBack::Website((*place).into()))
            .chain([SendsBack::ThisDevice])
            .collect(),
        ..app("Cardigan")
    }
}

fn verified_app(name: &str, website: &str) -> AppShown {
    AppShown {
        mark: verified(website),
        client_id: format!("https://{website}/client.json"),
        document_host: Some(website.into()),
        ..app(name)
    }
}

fn offer() -> Offer {
    Offer {
        app: app("Marfa for Mac"),
        asks_new: true,
        data: vec![all_data()],
        profile: vec![profile_row()],
        admin: Some(admin_all()),
        held: Vec::new(),
        held_powers: Vec::new(),
        mechanisms: vec!["offline_access".into()],
        confirm: false,
        fingerprint: String::new(),
        offers_edit: true,
        returning: false,
        reach: VendorReach::default(),
    }
}

fn everything() -> Offer {
    Offer {
        data: vec![all_data(), links(), extensions(), definitions()],
        profile: vec![profile_edit_row()],
        ..offer()
    }
}

fn answer(offer: Offer) -> Consent {
    Consent {
        offer,
        answering: Answering::Authorization("client_id=cardigan&state=1".into()),
        again: None,
    }
}

fn consent_page(offer: Offer) -> Result<Page> {
    consent(&answer(offer))
}

fn device_consent_page(offer: Offer) -> Result<Page> {
    consent(&Consent {
        answering: Answering::Device("K7MP2XDV".into()),
        ..answer(offer)
    })
}

fn one_thing() -> Offer {
    Offer {
        data: vec![level_row(
            Reach::Type,
            "core.note",
            Some("Note"),
            &[
                (Level::Read, "core.note:read"),
                (Level::Write, "core.note:write"),
            ],
            Level::None,
        )],
        profile: Vec::new(),
        admin: None,
        mechanisms: Vec::new(),
        ..offer()
    }
}

fn asking_for_vendors() -> Offer {
    let mut empty = level_row(
        Reach::Type,
        "app.acme.*",
        None,
        &[
            (Level::Read, "app.acme.*:read"),
            (Level::Write, "app.acme.*:write"),
        ],
        Level::None,
    );
    empty.nothing_there = true;
    Offer {
        data: vec![
            empty,
            level_row(
                Reach::Type,
                "app.*",
                None,
                &[(Level::Read, "app.*:read"), (Level::Write, "app.*:write")],
                Level::None,
            ),
        ],
        profile: Vec::new(),
        admin: None,
        mechanisms: Vec::new(),
        ..offer()
    }
}

fn only_some_things() -> Offer {
    Offer {
        app: web_app("Cardigan"),
        data: vec![links()],
        profile: vec![email_row()],
        admin: None,
        mechanisms: Vec::new(),
        offers_edit: true,
        ..offer()
    }
}

fn several_addresses() -> Offer {
    Offer {
        app: AppShown {
            client_id: "https://cardigan.dev/client.json".into(),
            document_host: Some("cardigan.dev".into()),
            web_origins: vec![
                "https://cardigan.app".into(),
                "https://login.cardigan.app".into(),
            ],
            ..web_app("Cardigan")
        },
        ..offer()
    }
}

fn held_everything() -> Vec<Held> {
    vec![
        Held {
            reach: Reach::Type,
            pattern: "*".into(),
            level: Level::Write,
            label: None,
        },
        Held {
            reach: Reach::Profile,
            pattern: "profile".into(),
            level: Level::Read,
            label: None,
        },
    ]
}

fn asking_for_more() -> Offer {
    Offer {
        data: Vec::new(),
        profile: Vec::new(),
        held: held_everything(),
        fingerprint: "held".into(),
        returning: true,
        ..offer()
    }
}

fn asking_for_more_items() -> Offer {
    Offer {
        data: vec![level_row(
            Reach::Type,
            "core.task",
            Some("Task"),
            &[
                (Level::Read, "core.task:read"),
                (Level::Write, "core.task:write"),
            ],
            Level::Read,
        )],
        profile: Vec::new(),
        admin: Some(admin_for(&["audit.read"])),
        held: vec![Held {
            reach: Reach::Type,
            pattern: "core.note".into(),
            level: Level::Write,
            label: Some("Note".into()),
        }],
        held_powers: vec![Permission::InstanceRead],
        fingerprint: "held".into(),
        returning: true,
        ..offer()
    }
}

fn nothing_new() -> Offer {
    Offer {
        asks_new: false,
        data: Vec::new(),
        profile: Vec::new(),
        admin: None,
        held: held_everything(),
        fingerprint: "held".into(),
        returning: true,
        mechanisms: Vec::new(),
        ..offer()
    }
}

fn passkey(
    id: &str,
    name: &str,
    added: &str,
    last_used: Option<&str>,
    made_for: Option<&str>,
) -> OwnerPasskey {
    OwnerPasskey {
        id: id.into(),
        name: name.into(),
        added: added.into(),
        last_used: last_used.map(str::to_owned),
        made_for: made_for.map(str::to_owned),
    }
}

fn passkey_rows() -> Vec<OwnerPasskey> {
    vec![
        passkey(
            "a1",
            "iCloud Keychain",
            "Sep 3, 2026",
            Some("Nov 21, 2026"),
            None,
        ),
        passkey("a2", "YubiKey 5C NFC", "Oct 21, 2026", None, None),
    ]
}

fn other_address_row() -> OwnerPasskey {
    passkey(
        "a3",
        "Old MacBook",
        "Aug 9, 2026",
        None,
        Some("castell.local"),
    )
}

fn passkeys_view(rows: Vec<OwnerPasskey>) -> OwnerPasskeys {
    OwnerPasskeys {
        username: "mira".into(),
        rows,
        changed: false,
        problem: None,
    }
}

fn passkeys_page(rows: Vec<OwnerPasskey>) -> Result<Page> {
    owner_passkeys(&passkeys_view(rows))
}

fn password_problem_page(problem: PasswordProblem) -> Result<Page> {
    owner_passkeys(&OwnerPasskeys {
        problem: Some(problem),
        ..passkeys_view(passkey_rows())
    })
}

fn many_passkeys() -> Vec<OwnerPasskey> {
    (1..=8)
        .map(|number| {
            passkey(
                &format!("m{number}"),
                &format!("Passkey {number}"),
                "Oct 21, 2026",
                (number % 2 == 0).then_some("Nov 21, 2026"),
                None,
            )
        })
        .collect()
}

fn claim_view() -> SetupCode {
    SetupCode {
        problem: None,
        return_to: "/".into(),
        app: None,
    }
}

fn claim_for_an_app() -> SetupCode {
    SetupCode {
        return_to: "/oauth/authorize?client_id=cardigan".into(),
        app: named("Cardigan", from_website("cardigan.example")),
        ..claim_view()
    }
}

fn details_view() -> SetupDetails {
    SetupDetails {
        name: String::new(),
        username: String::new(),
        errors: SetupFieldErrors::default(),
        notice: None,
        return_to: "/".into(),
    }
}

fn device_view(problem: Option<DeviceProblem>) -> DeviceEntry {
    DeviceEntry {
        user_code: String::new(),
        problem,
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "one list of every state is easier to read than several"
)]
fn states() -> Vec<State> {
    let wait = Wait::from_query(Some("900"));
    let long_wait = Some(Wait::from_query(Some("61")).expect("a wait"));
    let mut states = vec![
        State::new("sign-in", "Sign in", sign_in(&sign_in_view())),
        State::new(
            "sign-in-for-an-app",
            "Sign in, on the way to an app",
            sign_in(&SignIn {
                app: named("Marfa for Mac", from_this_device()),
                return_to: "/oauth/authorize?client_id=marfa-for-mac".into(),
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-for-a-web-app",
            "Sign in, on the way to a web app, which says where it sends you back",
            sign_in(&SignIn {
                app: named("Cardigan", from_website("cardigan.example")),
                return_to: "/oauth/authorize?client_id=cardigan".into(),
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-for-a-verified-app",
            "Sign in, on the way to an app verified for its website",
            sign_in(&SignIn {
                app: named("Cardigan", verified("cardigan.example")),
                return_to: "/oauth/authorize?client_id=cardigan".into(),
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-too-many",
            "Sign in, too many attempts",
            sign_in(&SignIn {
                problem: Some(SignInProblem::TooManyAttempts(wait)),
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-recovered",
            "Sign in, after recovering",
            sign_in(&SignIn {
                recovered: true,
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-recovered-passkeys",
            "Sign in, after recovering, with passkeys that still sign in",
            sign_in(&SignIn {
                recovered: true,
                passkeys: 2,
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-no-passkey",
            "Sign in, an owner with no passkey that signs in here",
            sign_in(&SignIn {
                passkey: false,
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-without-javascript",
            "Sign in, without JavaScript, where a passkey button stays hidden",
            sign_in(&sign_in_view()),
        )
        .without_javascript(),
        State::new(
            "sign-in-wrong-without-javascript",
            "Sign in, a wrong password, without JavaScript",
            sign_in(&SignIn {
                username: "mira".into(),
                problem: Some(SignInProblem::InvalidCredentials),
                ..sign_in_view()
            }),
        )
        .without_javascript(),
        State::new(
            "sign-in-too-many-without-javascript",
            "Sign in, too many attempts, without JavaScript",
            sign_in(&SignIn {
                problem: Some(SignInProblem::TooManyAttempts(wait)),
                ..sign_in_view()
            }),
        )
        .without_javascript(),
        State::new(
            "sign-in-wrong",
            "Sign in, a wrong password",
            sign_in(&SignIn {
                username: "mira".into(),
                problem: Some(SignInProblem::InvalidCredentials),
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-empty-field",
            "Sign in, a field left empty",
            sign_in(&SignIn {
                problem: Some(SignInProblem::MissingField(Missing {
                    username: true,
                    password: true,
                })),
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-empty-password",
            "Sign in, a password left empty",
            sign_in(&SignIn {
                username: "mira".into(),
                problem: Some(SignInProblem::MissingField(Missing {
                    username: false,
                    password: true,
                })),
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-failed",
            "Sign in, something went wrong",
            sign_in(&SignIn {
                problem: Some(SignInProblem::Other),
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-too-many-no-wait",
            "Sign in, too many attempts with no wait given",
            sign_in(&SignIn {
                problem: Some(SignInProblem::TooManyAttempts(None)),
                ..sign_in_view()
            }),
        ),
        State::new(
            "sign-in-long-names",
            "Sign in, an app with a long name and website, and a right-to-left username",
            sign_in(&SignIn {
                username: RIGHT_TO_LEFT.into(),
                app: named(LONG_NAME, from_website(LONG_WEBSITE)),
                ..sign_in_view()
            }),
        ),
        State::new(
            "forgot-password",
            "Forgot your password?",
            forgot_password(),
        ),
        State::new(
            "sign-in-wrong-long-username",
            "Sign in, a wrong password for a long username",
            sign_in(&SignIn {
                username:
                    "a-very-long-username-that-keeps-going-past-what-one-line-can-hold-1234567890"
                        .into(),
                problem: Some(SignInProblem::InvalidCredentials),
                ..sign_in_view()
            }),
        ),
        State::new(
            "signed-in",
            "Signed in already, or just after claiming",
            signed_in(&SignedIn {
                username: "mira".into(),
                continue_to: "/".into(),
            }),
        ),
        State::new(
            "its-address-signed-in",
            "Its address in a browser, signed in",
            running(&Running {
                username: "mira".into(),
            }),
        ),
        State::new(
            "signed-in-long-username",
            "Signed in as a long, right-to-left username",
            signed_in(&SignedIn {
                username: format!(
                    "{RIGHT_TO_LEFT} {RIGHT_TO_LEFT} {RIGHT_TO_LEFT} {RIGHT_TO_LEFT}"
                ),
                continue_to: "/".into(),
            }),
        ),
        State::new(
            "its-address-long-username",
            "Its address in a browser, signed in as a long, right-to-left username",
            running(&Running {
                username: format!(
                    "{RIGHT_TO_LEFT} {RIGHT_TO_LEFT} {RIGHT_TO_LEFT} {RIGHT_TO_LEFT}"
                ),
            }),
        ),
        State::new(
            "recover-code",
            "Recover: the recovery code",
            recovery_code(&RecoveryCode { problem: None }),
        ),
        State::new(
            "recover-code-wrong",
            "Recover: a wrong recovery code",
            recovery_code(&RecoveryCode {
                problem: Some(SetupCodeProblem::WrongCode),
            }),
        ),
        State::new(
            "recover-code-none",
            "Recover: nothing typed",
            recovery_code(&RecoveryCode {
                problem: Some(SetupCodeProblem::MissingCode),
            }),
        ),
        State::new(
            "recover-code-session-ended",
            "Recover: the session ended",
            recovery_code(&RecoveryCode {
                problem: Some(SetupCodeProblem::SessionEnded),
            }),
        ),
        State::new(
            "recover-code-too-many",
            "Recover: too many attempts",
            recovery_code(&RecoveryCode {
                problem: Some(SetupCodeProblem::TooManyAttempts(wait)),
            }),
        ),
        State::new(
            "recover-code-without-javascript",
            "Recover: the recovery code, without JavaScript",
            recovery_code(&RecoveryCode { problem: None }),
        )
        .without_javascript(),
        State::new(
            "recover-new-password-hint",
            "Recover: a new password, nothing typed",
            recover_password(&RecoverPassword {
                error: None,
                notice: None,
                passkeys: false,
                remove: false,
            }),
        ),
        State::new(
            "recover-new-password-passkeys",
            "Recover: a new password, with passkeys that can be removed",
            recover_password(&RecoverPassword {
                error: None,
                notice: None,
                passkeys: true,
                remove: false,
            }),
        ),
        State::new(
            "recover-new-password",
            "Recover: a new password, and the two don’t match",
            recover_password(&RecoverPassword {
                error: None,
                notice: None,
                passkeys: false,
                remove: false,
            }),
        )
        .after(&[MISMATCH_BY_SCRIPT]),
        State::new(
            "recover-new-password-mismatch-without-javascript",
            "Recover: the two passwords don’t match, as the server answers, both empty",
            recover_password(&RecoverPassword {
                error: Some("The passwords don’t match.".into()),
                notice: None,
                passkeys: false,
                remove: false,
            }),
        )
        .without_javascript(),
        State::new(
            "recover-new-password-failed",
            "Recover: something went wrong",
            recover_password(&RecoverPassword {
                error: None,
                notice: Some("Something went wrong. Try again.".into()),
                passkeys: false,
                remove: false,
            }),
        ),
        State::new(
            "recover-new-password-short",
            "Recover: a password the server refuses",
            recover_password(&RecoverPassword {
                error: Some("Use at least 8 characters.".into()),
                notice: None,
                passkeys: false,
                remove: false,
            }),
        ),
        State::new("claim", "Claim, the setup code", setup_code(&claim_view())),
        State::new(
            "claim-for-an-app",
            "Claim, on the way to an app",
            setup_code(&claim_for_an_app()),
        ),
        State::new(
            "claim-wrong-code",
            "Claim, a wrong setup code",
            setup_code(&SetupCode {
                problem: Some(SetupCodeProblem::WrongCode),
                ..claim_view()
            }),
        ),
        State::new(
            "claim-help",
            "Claim, Can’t find it? opened",
            setup_code(&claim_view()),
        )
        .after(&[OPEN_DETAILS]),
        State::new(
            "claim-without-javascript",
            "Claim without JavaScript. Open Can’t find it?",
            setup_code(&claim_view()),
        )
        .without_javascript(),
        State::new(
            "claim-for-an-app-long-names",
            "Claim, on the way to an app with a long, right-to-left name",
            setup_code(&SetupCode {
                app: named(
                    &format!("{LONG_NAME} {RIGHT_TO_LEFT}"),
                    from_website("cardigan.example"),
                ),
                ..claim_for_an_app()
            }),
        ),
        State::new(
            "claim-for-an-app-on-this-device",
            "Claim, on the way to an app that goes back to this device",
            setup_code(&SetupCode {
                app: named("Marfa for Mac", from_this_device()),
                ..claim_for_an_app()
            }),
        ),
        State::new(
            "claim-for-a-verified-app",
            "Claim, on the way to an app verified for its website",
            setup_code(&SetupCode {
                app: named("Cardigan", verified("cardigan.example")),
                ..claim_for_an_app()
            }),
        ),
        State::new(
            "claim-link-expired",
            "Claim, a setup link that expired or was used",
            setup_code(&claim_view()),
        )
        .after(&[SHOW_HANDOFF_FAILED]),
        State::new(
            "claim-checking-link",
            "Claim, checking a setup link",
            setup_code(&claim_view()),
        )
        .after(&[SHOW_HANDOFF_WORKING]),
        State::new(
            "claim-no-code",
            "Claim, nothing typed",
            setup_code(&SetupCode {
                problem: Some(SetupCodeProblem::MissingCode),
                ..claim_view()
            }),
        ),
        State::new(
            "claim-session-ended",
            "Claim, the setup session ended",
            setup_code(&SetupCode {
                problem: Some(SetupCodeProblem::SessionEnded),
                ..claim_view()
            }),
        ),
        State::new(
            "claim-too-many",
            "Claim, too many attempts",
            setup_code(&SetupCode {
                problem: Some(SetupCodeProblem::TooManyAttempts(wait)),
                ..claim_view()
            }),
        ),
        State::new(
            "create-account",
            "Create your account",
            setup_details(&details_view()),
        ),
        State::new(
            "create-account-without-javascript",
            "Create your account, without JavaScript",
            setup_details(&details_view()),
        )
        .without_javascript(),
        State::new(
            "create-account-passwords-differ",
            "Create your account, the two passwords differ (checked by the page)",
            setup_details(&SetupDetails {
                name: "Mira Castell".into(),
                username: "mira".into(),
                ..details_view()
            }),
        )
        .after(&[MISMATCH_BY_SCRIPT]),
        State::new(
            "create-account-mismatch-without-javascript",
            "Create your account, the two passwords differ, as the server answers, both empty",
            setup_details(&SetupDetails {
                name: "Mira Castell".into(),
                username: "mira".into(),
                errors: SetupFieldErrors {
                    password: Some("The passwords don’t match.".into()),
                    ..SetupFieldErrors::default()
                },
                ..details_view()
            }),
        )
        .without_javascript(),
        State::new(
            "create-account-long-names",
            "Create your account, a long, right-to-left name and a long username problem",
            setup_details(&SetupDetails {
                name: format!("{RIGHT_TO_LEFT} {RIGHT_TO_LEFT} {RIGHT_TO_LEFT} {RIGHT_TO_LEFT}"),
                username:
                    "a-very-long-username-that-keeps-going-past-what-one-line-can-hold-1234567890"
                        .into(),
                errors: SetupFieldErrors {
                    username: Some(
                        "Use 1 to 64 letters a to z, numbers, dots, dashes and underscores.".into(),
                    ),
                    ..SetupFieldErrors::default()
                },
                ..details_view()
            }),
        ),
        State::new(
            "create-account-password-problem",
            "Create your account, a password the server refuses",
            setup_details(&SetupDetails {
                name: "Mira Castell".into(),
                username: "mira".into(),
                errors: SetupFieldErrors {
                    password: Some("Password must be at least 8 characters.".into()),
                    ..SetupFieldErrors::default()
                },
                ..details_view()
            }),
        ),
        State::new(
            "create-account-username-problem",
            "Create your account, a username Marfa can’t use",
            setup_details(&SetupDetails {
                name: "Mira Castell".into(),
                username: "mira castell".into(),
                errors: SetupFieldErrors {
                    username: Some(
                        "Use 1 to 64 letters a to z, numbers, dots, dashes and underscores.".into(),
                    ),
                    ..SetupFieldErrors::default()
                },
                ..details_view()
            }),
        ),
        State::new(
            "create-account-every-problem",
            "Create your account, a problem in every group and a notice",
            setup_details(&SetupDetails {
                name: "Mira".into(),
                username: "mira castell".into(),
                errors: SetupFieldErrors {
                    name: Some("That name is too long.".into()),
                    username: Some(
                        "Use letters a to z, numbers, dots, dashes and underscores.".into(),
                    ),
                    password: Some("Use at least 8 characters.".into()),
                },
                notice: Some("Something went wrong. Try again.".into()),
                ..details_view()
            }),
        ),
        State::new(
            "device-enter-code",
            "A device, typing its code",
            device_entry(&device_view(None)),
        ),
        State::new(
            "device-wrong-code",
            "A device, a wrong code",
            device_entry(&DeviceEntry {
                user_code: "WDJB-MJHX".into(),
                ..device_view(Some(DeviceProblem::InvalidCode))
            }),
        ),
        State::new(
            "device-code-without-javascript",
            "A device, typing its code without JavaScript",
            device_entry(&DeviceEntry {
                user_code: "wdjb mjhx".into(),
                ..device_view(Some(DeviceProblem::InvalidCode))
            }),
        )
        .without_javascript(),
        State::new(
            "device-check-code",
            "A device, checking its code",
            device_check(&DeviceCheck {
                user_code: "WDJBMJHT".into(),
                typed: "WDJB-MJHT".into(),
            }),
        ),
        State::new(
            "device-expired-code",
            "A device, a code known to have expired",
            device_entry(&device_view(Some(DeviceProblem::ExpiredCode))),
        ),
        State::new(
            "device-missing-code",
            "A device, the code left empty",
            device_entry(&device_view(Some(DeviceProblem::MissingCode))),
        ),
        State::new(
            "device-too-many",
            "A device, too many codes",
            device_entry(&device_view(Some(DeviceProblem::TooManyAttempts(
                long_wait,
            )))),
        ),
        State::new(
            "device-failed",
            "A device, something went wrong",
            device_entry(&device_view(Some(DeviceProblem::Other))),
        ),
        State::new(
            "device-allow",
            "A device, allowing it",
            device_consent_page(Offer {
                app: AppShown {
                    name: "marfa on mira-mbp".into(),
                    mark: Mark::Unverified { sends_back: None },
                    ..app("")
                },
                ..offer()
            }),
        ),
        State::new(
            "device-allow-other-places",
            "A device, allowing an app that also registered places to send you",
            device_consent_page(Offer {
                app: AppShown {
                    mark: Mark::Unverified { sends_back: None },
                    ..going_to(&["cardigan.app", "login.cardigan.app"])
                },
                ..offer()
            }),
        ),
        State::new("allow", "Allow an app", consent_page(offer())),
        State::new(
            "allow-other-places",
            "Allow an app on this device that also registered two websites",
            consent_page(Offer {
                app: going_to(&["cardigan.app", "login.cardigan.app"]),
                ..offer()
            }),
        ),
        State::new(
            "allow-most-addresses",
            "Allow a web app that registered the most addresses it can",
            consent_page(Offer {
                app: AppShown {
                    web_origins: (0..10)
                        .map(|n| format!("https://team-{n}.cardigan.app"))
                        .collect(),
                    ..web_app("Cardigan")
                },
                ..offer()
            }),
        ),
        State::new(
            "allow-most-places",
            "Allow an app that registered the most places it can",
            consent_page(Offer {
                app: AppShown {
                    document_host: Some("cardigan.dev".into()),
                    ..going_to(&[
                        "cardigan.app",
                        "login.cardigan.app",
                        "accounts.cardigan.app",
                        "staging.cardigan.app:8443",
                        "cardigan.dev",
                        "cardigan-notes.example",
                        "sign-in.cardigan-notes.example",
                        LONG_WEBSITE,
                        "evil.example",
                    ])
                },
                ..offer()
            }),
        ),
        State::new(
            "allow-verified",
            "Allow an app verified for its website",
            consent_page(Offer {
                app: verified_app("Cardigan", "cardigan.app"),
                ..offer()
            }),
        ),
        State::new(
            "allow-verified-web-app",
            "A web app verified for its website, asking for only some things",
            consent_page(Offer {
                app: AppShown {
                    web_origins: vec!["https://cardigan.app".into()],
                    ..verified_app("Cardigan", "cardigan.app")
                },
                ..only_some_things()
            }),
        ),
        State::new(
            "allow-verified-long-names",
            "Allow an app verified for a long website, with a long name",
            consent_page(Offer {
                app: verified_app(LONG_NAME, LONG_WEBSITE),
                ..one_thing()
            }),
        ),
        State::new(
            "allow-posing",
            "Allow an unverified app whose name copies the words of the mark",
            consent_page(Offer {
                app: AppShown {
                    mark: from_website("cardigan-login.example"),
                    ..app("Cardigan (Verified website: cardigan.app)")
                },
                ..one_thing()
            }),
        ),
        State::new(
            "allow-stacked-marks",
            "Allow an app whose name stacks vowel signs under and over its letters",
            consent_page(Offer {
                app: app(&format!(
                    "ก{}ก{}",
                    "\u{e38}".repeat(48),
                    "\u{e35}".repeat(48)
                )),
                ..one_thing()
            }),
        ),
        State::new(
            "allow-choosing",
            "Allow an app, choosing",
            consent_page(offer()),
        )
        .after(&[OPEN_CHOOSE]),
        State::new(
            "allow-each-type",
            "Allow an app, choosing a level for each type",
            consent_page(Offer {
                data: vec![all_data_of_every_type()],
                ..offer()
            }),
        )
        .after(&[PICK, OPEN_CHOOSE, ITEMS_EACH_TYPE, MIXED_TYPE_LEVELS]),
        State::new(
            "allow-admin-custom",
            "Allow an app, choosing: every power",
            consent_page(offer()),
        )
        .after(&[PICK, OPEN_CHOOSE, ADMIN_CUSTOM, MIXED_POWERS]),
        State::new(
            "allow-less",
            "A web app asking for only some things",
            consent_page(only_some_things()),
        ),
        State::new(
            "allow-more",
            "An app asking for more than it has",
            consent_page(asking_for_more()),
        ),
        State::new(
            "allow-confirm",
            "Allowing admin access more than 15 minutes after signing in",
            consent_page(Offer {
                confirm: true,
                ..offer()
            }),
        )
        .after(&[OPEN_CONFIRM_DIALOG, WRONG_PASSWORD, SHOW_PASSKEY_LINK]),
        State::new(
            "allow-addresses",
            "A web app with more than one address",
            consent_page(several_addresses()),
        ),
        State::new(
            "allow-one-thing",
            "An app asking for one thing",
            consent_page(one_thing()),
        ),
        State::new(
            "allow-vendors",
            "An app asking for a vendor with nothing kept yet, and for other apps’ data",
            consent_page(asking_for_vendors()),
        ),
        State::new(
            "allow-everything",
            "An app asking for everything",
            consent_page(everything()),
        ),
        State::new(
            "allow-everything-choosing",
            "An app asking for everything, choosing",
            consent_page(everything()),
        )
        .after(&[OPEN_CHOOSE]),
        State::new(
            "allow-more-items",
            "An app asking for more items and one more power",
            consent_page(asking_for_more_items()),
        ),
        State::new(
            "allow-more-choosing",
            "An app asking for more than it has, choosing",
            consent_page(asking_for_more_items()),
        )
        .after(&[OPEN_CHOOSE]),
        State::new(
            "allow-nothing-new",
            "An app returning with nothing new to allow",
            consent_page(nothing_new()),
        ),
        State::new(
            "allow-one-address",
            "A web app with one address, asking for one thing",
            consent_page(Offer {
                app: web_app("Cardigan"),
                ..one_thing()
            }),
        ),
        State::new(
            "allow-changed",
            "Allow an app, drawn again after its access changed",
            consent(&Consent {
                again: Some(Post {
                    held: "held".into(),
                    scopes: vec!["core.task:write".into()],
                    types: Vec::new(),
                    admin: Some("full".into()),
                    powers: Vec::new(),
                }),
                ..answer(Offer {
                    confirm: true,
                    ..asking_for_more_items()
                })
            }),
        ),
        State::new(
            "allow-level-read-only",
            "Allow an app, items at Read Only",
            consent_page(offer()),
        )
        .after(&[PICK, OPEN_CHOOSE, ITEMS_READ_ONLY]),
        State::new(
            "allow-level-no-access",
            "Allow an app, items at No Access and the profile at Don’t Allow",
            consent_page(offer()),
        )
        .after(&[PICK, OPEN_CHOOSE, ITEMS_NO_ACCESS, PROFILE_DONT_ALLOW]),
        State::new(
            "allow-admin-read-only",
            "Allow an app, admin access at Read Only",
            consent_page(offer()),
        )
        .after(&[PICK, OPEN_CHOOSE, ADMIN_READ_ONLY]),
        State::new(
            "allow-admin-none",
            "Allow an app, admin access at No Access",
            consent_page(offer()),
        )
        .after(&[PICK, OPEN_CHOOSE, ADMIN_NONE]),
        State::new(
            "allow-long-names",
            "Allow an app with a 100-character name, and a right-to-left one",
            consent_page(Offer {
                app: app(LONG_NAME),
                data: vec![all_data_with(&[
                    ("core.note", RIGHT_TO_LEFT),
                    ("user.long", LONG_NAME),
                    ("user.recipe", "Recipe"),
                    ("user.cookbook-recipe", "Recipe"),
                ])],
                ..offer()
            }),
        )
        .after(&[PICK, OPEN_CHOOSE, ITEMS_EACH_TYPE]),
        State::new(
            "allow-without-javascript",
            "Allow an app, without JavaScript",
            consent_page(offer()),
        )
        .without_javascript(),
        State::new(
            "allow-choosing-without-javascript",
            "Allow an app, choosing, without JavaScript",
            consent_page(offer()),
        )
        .without_javascript()
        .choose_open(),
        State::new(
            "passkeys-none",
            "Passkeys and password, no passkey yet",
            passkeys_page(Vec::new()),
        ),
        State::new(
            "passkeys-list",
            "Passkeys and password, two passkeys",
            passkeys_page(passkey_rows()),
        ),
        State::new(
            "passkeys-menu",
            "Passkeys and password, a passkey’s menu and one made for another address",
            passkeys_page({
                let mut rows = passkey_rows();
                rows.push(other_address_row());
                rows
            }),
        )
        .after(&[OPEN_FIRST_MENU]),
        State::new(
            "passkeys-many",
            "Passkeys and password, eight passkeys",
            passkeys_page(many_passkeys()),
        ),
        State::new(
            "passkeys-long-names",
            "Passkeys and password, a 100-character name and a right-to-left one",
            passkeys_page(vec![
                passkey("a1", LONG_NAME, "Oct 21, 2026", Some("Nov 21, 2026"), None),
                passkey("a2", RIGHT_TO_LEFT, "Oct 21, 2026", None, None),
            ]),
        ),
        State::new(
            "passkeys-long-name-menu",
            "Passkeys and password, a long name’s menu",
            passkeys_page(vec![
                passkey("a1", LONG_NAME, "Oct 21, 2026", Some("Nov 21, 2026"), None),
                passkey("a2", RIGHT_TO_LEFT, "Oct 21, 2026", None, None),
            ]),
        )
        .after(&[OPEN_FIRST_MENU]),
        State::new(
            "passkeys-address",
            "Passkeys and password, where passkeys don’t work",
            passkeys_page(passkey_rows()),
        )
        .before(&[NOT_A_SECURE_ADDRESS]),
        State::new(
            "passkeys-no-browser-support",
            "Passkeys and password, a browser that can’t make passkeys",
            passkeys_page(passkey_rows()),
        )
        .before(&[NO_PASSKEY_SUPPORT]),
        State::new(
            "passkeys-none-address",
            "Passkeys and password, no passkey where passkeys don’t work",
            passkeys_page(Vec::new()),
        )
        .before(&[NOT_A_SECURE_ADDRESS]),
        State::new(
            "change-password",
            "Changing the password",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_CHANGE]),
        State::new(
            "change-password-wrong",
            "Changing the password, the current one isn’t right",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_CHANGE, FILL_NEW_PASSWORDS, WRONG_CURRENT_PASSWORD]),
        State::new(
            "change-password-differ",
            "Changing the password, the two new ones differ",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_CHANGE, PASSWORDS_DIFFER]),
        State::new(
            "change-password-short",
            "Changing the password, the new one is too short",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_CHANGE, NEW_PASSWORD_TOO_SHORT]),
        State::new(
            "change-password-too-many",
            "Changing the password, too many attempts",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_CHANGE, FILL_NEW_PASSWORDS, TOO_MANY_PASSWORD_ATTEMPTS]),
        State::new(
            "password-changed",
            "The password, changed",
            owner_passkeys(&OwnerPasskeys {
                changed: true,
                ..passkeys_view(passkey_rows())
            }),
        ),
        State::new(
            "passkey-add",
            "Adding a passkey, before the browser asks",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_ADD]),
        State::new(
            "passkey-add-device-has-one",
            "Adding a passkey, this device already has one",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_ADD, DEVICE_HAS_PASSKEY]),
        State::new(
            "passkey-rename",
            "Renaming a passkey",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_RENAME]),
        State::new(
            "passkey-rename-empty",
            "Renaming a passkey, no name",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_RENAME, NAME_THE_PASSKEY]),
        State::new(
            "passkey-rename-long-name",
            "Renaming a passkey with a 100-character name",
            passkeys_page(vec![passkey("a2", LONG_NAME, "Oct 21, 2026", None, None)]),
        )
        .after(&[OPEN_RENAME]),
        State::new(
            "passkey-remove-recent",
            "Removing a passkey within 15 minutes of signing in",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_REMOVE]),
        State::new(
            "passkey-remove-long-name",
            "Removing a passkey with a 100-character name",
            passkeys_page(vec![passkey("a2", LONG_NAME, "Oct 21, 2026", None, None)]),
        )
        .after(&[OPEN_REMOVE]),
        State::new(
            "passkey-remove-failed",
            "Removing a passkey, something went wrong",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_REMOVE, REMOVE_FAILED]),
        State::new(
            "passkey-remove",
            "Removing a passkey, confirm it’s you",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_REMOVE, ASK_PASSWORD_TO_REMOVE]),
        State::new(
            "passkey-remove-wrong-password",
            "Removing a passkey, a wrong password",
            passkeys_page(passkey_rows()),
        )
        .after(&[OPEN_REMOVE, ASK_PASSWORD_TO_REMOVE, WRONG_PASSWORD]),
        State::new(
            "passkeys-without-javascript",
            "Passkeys and password, without JavaScript",
            passkeys_page(passkey_rows()),
        )
        .without_javascript(),
        State::new(
            "passkeys-none-without-javascript",
            "Passkeys and password, no passkey, without JavaScript",
            passkeys_page(Vec::new()),
        )
        .without_javascript(),
        State::new(
            "password-changed-without-javascript",
            "The password, changed, without JavaScript",
            owner_passkeys(&OwnerPasskeys {
                changed: true,
                ..passkeys_view(passkey_rows())
            }),
        )
        .without_javascript(),
        State::new(
            "password-wrong-without-javascript",
            "Changing the password, the current one isn’t right, without JavaScript",
            password_problem_page(PasswordProblem::CurrentNotRight),
        )
        .without_javascript(),
        State::new(
            "password-short-without-javascript",
            "Changing the password, the new one is too short, without JavaScript",
            password_problem_page(PasswordProblem::NewTooShort),
        )
        .without_javascript(),
        State::new(
            "password-differ-without-javascript",
            "Changing the password, the two new ones differ, without JavaScript",
            password_problem_page(PasswordProblem::NotTheSame),
        )
        .without_javascript(),
        State::new(
            "password-too-many-without-javascript",
            "Changing the password, too many attempts, without JavaScript",
            password_problem_page(PasswordProblem::TooManyAttempts(Wait::from_query(Some(
                "120",
            )))),
        )
        .without_javascript(),
    ];

    let notices: Vec<(&'static str, &'static str, Notice)> = vec![
        (
            "notice-running",
            "A running Marfa, signed out",
            Notice::running(),
        ),
        (
            "notice-device-not-connected",
            "A device that was not allowed",
            Notice::device_denied(),
        ),
        (
            "notice-request-expired",
            "An app’s request that expired",
            Notice::expired_request(),
        ),
        (
            "notice-request-unverified",
            "An app’s request that could not be checked",
            Notice::unverified_request(),
        ),
        (
            "notice-connector-signed-in",
            "A connector’s sign-in that finished",
            Notice::connector_signed_in(),
        ),
        (
            "notice-sign-in-unfinished",
            "A connector’s sign-in that did not finish",
            Notice::connector_sign_in_unfinished(None),
        ),
        (
            "notice-opening-item",
            "An item link, opening in an app",
            Notice::opening_item(
                "marfa://0194f2a0-1111-7000-8000-000000000001/0194f2a0-2222-7000-8000-000000000002",
            ),
        ),
        (
            "notice-not-an-item-link",
            "An item link that is not a Marfa link",
            Notice::not_an_item_link(),
        ),
        ("notice-signed-out", "Signed out", Notice::signed_out()),
        (
            "notice-already-claimed",
            "A Marfa that already has an owner",
            Notice::already_claimed("/"),
        ),
        (
            "notice-nothing-here",
            "A page that does not exist",
            Notice::missing_page(),
        ),
        (
            "notice-something-went-wrong",
            "A server fault",
            Notice::fault(),
        ),
        (
            "device-connected",
            "A device, connected",
            Notice::device_approved(),
        ),
        (
            "notice-sign-in-to-allow",
            "An approval posted without script after the sign-in aged",
            Notice::sign_in_to_allow("/auth/sign-in"),
        ),
        (
            "notice-sign-in-failed",
            "A connector’s sign-in the service refused",
            Notice::connector_sign_in_failed(&Failure::TokenError("invalid_grant")),
        ),
        (
            "notice-sign-in-unfinished-reason",
            "A connector’s sign-in that did not finish, with a reason",
            Notice::connector_sign_in_unfinished(Some(&Failure::Timeout)),
        ),
        (
            "notice-sign-in-needed",
            "A refusal that needs a sign-in",
            Notice::refusal(StatusCode::UNAUTHORIZED, "Sign in to continue."),
        ),
        (
            "notice-not-allowed",
            "A refusal, not allowed",
            Notice::refusal(StatusCode::FORBIDDEN, "This key can't do that."),
        ),
        (
            "notice-too-many-requests",
            "A refusal, too many requests",
            Notice::refusal(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many requests. Try again later.",
            ),
        ),
        (
            "notice-not-accepted",
            "A refusal, request not accepted",
            Notice::refusal(StatusCode::BAD_REQUEST, "The request wasn't valid."),
        ),
    ];
    for (slug, title, view) in notices {
        states.push(State::new(slug, title, notice(&view)));
    }

    for (slug, title, code) in [
        (
            "notice-app-cant-continue",
            "An app that can’t continue: a redirect it did not register",
            AuthErrorCode::InvalidRedirect,
        ),
        (
            "notice-unknown-app",
            "An app Marfa does not know",
            AuthErrorCode::InvalidClient,
        ),
        (
            "notice-app-needs-approval",
            "An app that needs approval",
            AuthErrorCode::ConsentRequired,
        ),
        (
            "notice-app-incomplete-request",
            "An app’s request that was incomplete",
            AuthErrorCode::InvalidRequest,
        ),
        (
            "notice-app-unsupported-sign-in",
            "An app that asked to sign in a way Marfa does not allow",
            AuthErrorCode::UnauthorizedClient,
        ),
        (
            "notice-app-too-much",
            "An app that asked for access Marfa can’t give",
            AuthErrorCode::InvalidScope,
        ),
        (
            "notice-app-wrong-server",
            "An app that asked for something this Marfa does not serve",
            AuthErrorCode::InvalidTarget,
        ),
        (
            "notice-app-needs-sign-in",
            "An app that needs the owner to sign in",
            AuthErrorCode::LoginRequired,
        ),
        (
            "notice-app-unknown-error",
            "An app’s request that failed for another reason",
            AuthErrorCode::Other,
        ),
    ] {
        states.push(State::new(slug, title, auth_error(&AuthError { code })));
    }
    states
}

fn index(states: &[State]) -> String {
    let mut cards = String::new();
    for state in states {
        let file = state.file();
        let _ = writeln!(
            cards,
            "<section id=\"{slug}\"><h2>{title}</h2>\
             <p><a href=\"{file}\">{file}</a></p>\
             <div class=\"pair\">\
             <div class=\"view desktop\"><iframe src=\"{file}\" title=\"{title}, desktop\" loading=\"lazy\"></iframe></div>\
             <div class=\"view phone\"><iframe src=\"{file}\" title=\"{title}, phone\" loading=\"lazy\"></iframe></div>\
             </div></section>",
            slug = state.slug,
            title = state.title,
        );
    }
    let mut contents = String::new();
    for state in states {
        let _ = write!(
            contents,
            "<li><a href=\"#{}\">{}</a></li>",
            state.slug, state.title,
        );
    }
    format!(
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\
         <title>Marfa pages, every state</title>\
         <style>\
         body{{margin:0;padding:24px;font:15px/1.4 system-ui,sans-serif;background:#eee;color:#111}}\
         h1{{font-size:22px}}h2{{font-size:17px;margin:32px 0 4px}}\
         .pair{{display:flex;gap:24px;align-items:flex-start}}\
         .view{{flex:none;overflow:hidden;background:#fff;box-shadow:0 0 0 1px #0002}}\
         .desktop{{width:calc(1280px * var(--scale));height:calc(800px * var(--scale))}}\
         .phone{{width:calc(390px * var(--scale));height:calc(800px * var(--scale));border-radius:16px}}\
         iframe{{border:0;height:800px;transform:scale(var(--scale));transform-origin:0 0}}\
         .desktop iframe{{width:1280px}}.phone iframe{{width:390px}}\
         :root{{--scale:.5}}\
         </style></head><body>\
         <h1>Marfa pages, every state</h1>\
         <p>Each state at desktop (1280) and phone (390) width, drawn by the server's own page functions. \
         Open a file for the page at full size.</p>\
         <details><summary>{count} states</summary><ul>{contents}</ul></details>\
         {cards}</body></html>\n",
        count = states.len(),
    )
}

fn write_preview(folder: &Path, states: &[State]) {
    std::fs::create_dir_all(folder).expect("the preview folder could not be made");
    for state in states {
        std::fs::write(folder.join(state.file()), state.document())
            .expect("a preview file could not be written");
    }
    std::fs::write(folder.join("index.html"), index(states))
        .expect("the preview index could not be written");
}

#[test]
fn every_page_renders_in_every_state_and_is_written_when_asked() {
    let states = states();
    let mut seen = std::collections::HashSet::new();
    for state in &states {
        assert!(seen.insert(state.file()), "{} is named twice", state.file());
        let html = state.page.html();
        assert!(html.starts_with("<!doctype html>"), "{}", state.file());
        assert!(html.contains("<main"), "{}", state.file());
        for form in html.split("<form").skip(1) {
            let form = form.split("</form>").next().unwrap_or_default();
            let tag = form.split('>').next().unwrap_or_default();
            assert!(
                !form.contains(" required") || tag.contains("novalidate"),
                "{} has a form with a required field and no novalidate, so an empty field would show the browser's bubble",
                state.file()
            );
        }
    }
    if let Some(folder) = std::env::var_os(FOLDER_VARIABLE) {
        write_preview(Path::new(&folder), &states);
    }
}
