use std::collections::HashSet;

use axum::http::{StatusCode, header};
use axum::response::IntoResponse;

use super::*;
use crate::app::oauth::naming::{AppNamed, Mark, SendsBack};

const HOSTILE: &str = "\"><img src=x onerror=alert(1)> & 'q'";

fn sign_in_view() -> SignIn {
    SignIn {
        username: String::new(),
        return_to: "/".into(),
        asks_login: false,
        app: None,
        problem: None,
        recovered: false,
        passkeys: 0,
        passkey: false,
    }
}

fn sent_to(name: &str, website: &str) -> AppNamed {
    AppNamed {
        name: name.into(),
        mark: Mark::Unverified {
            sends_back: Some(SendsBack::Website(website.into())),
        },
    }
}

fn verified_for(name: &str, website: &str) -> AppNamed {
    AppNamed {
        name: name.into(),
        mark: Mark::Verified {
            website: website.into(),
        },
    }
}

fn mark_row(html: &str) -> &str {
    let (_, rest) = html.split_once("<ul class=\"box sym\">").unwrap();
    rest.split_once("</ul>").unwrap().0
}

fn without_code(page: &Page) -> String {
    let mut html = page.html().to_owned();
    for open in [
        "<script nonce=",
        "<style nonce=",
        "<script type=\"application/json\" id=\"page-words\">",
    ] {
        let tag = if open.starts_with("<style") {
            "style"
        } else {
            "script"
        };
        let close = format!("</{tag}>");
        let start = html.find(open).unwrap();
        let end = start + html[start..].find(&close).unwrap() + close.len();
        html.replace_range(start..end, "");
    }
    html
}

fn nonce_of(page: &Page) -> String {
    let policy = page.policy().to_str().unwrap();
    let script = policy
        .split("; ")
        .find_map(|part| part.strip_prefix("script-src 'nonce-"))
        .unwrap();
    script.trim_end_matches('\'').to_owned()
}

fn directive<'a>(policy: &'a str, name: &str) -> Option<&'a str> {
    policy
        .split("; ")
        .find_map(|part| part.strip_prefix(name)?.strip_prefix(' '))
}

#[test]
fn each_answer_carries_a_nonce_of_its_own_and_only_that_one() {
    let mut seen = HashSet::new();
    for _ in 0..20 {
        let page = sign_in(&sign_in_view()).unwrap();
        let nonce = nonce_of(&page);
        assert!(seen.insert(nonce.clone()), "a nonce came twice");
        let carried: HashSet<&str> = page
            .html()
            .split("nonce=\"")
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect();
        assert_eq!(carried, HashSet::from([nonce.as_str()]));
    }
}

#[test]
fn the_answer_carries_the_headers_a_page_needs() {
    let page = sign_in(&sign_in_view()).unwrap();
    let nonce = format!("'nonce-{}'", nonce_of(&page));
    let response = page.into_response();
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::REFERRER_POLICY], "same-origin");
    let policy = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert_eq!(directive(policy, "default-src"), Some("'none'"));
    assert_eq!(directive(policy, "script-src"), Some(nonce.as_str()));
    assert_eq!(directive(policy, "style-src"), Some(nonce.as_str()));
    assert_eq!(directive(policy, "img-src"), Some("data:"));
    assert_eq!(directive(policy, "connect-src"), Some("'self'"));
    assert!(!policy.contains("unsafe-inline"));
}

#[test]
fn only_a_page_that_asks_the_server_for_something_may_connect() {
    let device = device_entry(&DeviceEntry {
        user_code: String::new(),
        problem: None,
    })
    .unwrap();
    assert_eq!(
        directive(device.policy().to_str().unwrap(), "connect-src"),
        None
    );
    let signed_in_with_dialog = document(
        "T",
        "",
        Needs {
            connect: false,
            confirm_dialog: Some("Enter your password to continue."),
        },
    )
    .unwrap();
    assert_eq!(
        directive(
            signed_in_with_dialog.policy().to_str().unwrap(),
            "connect-src"
        ),
        Some("'self'")
    );
    assert!(signed_in_with_dialog.html().contains("Confirm it’s you"));
    assert!(!device.html().contains("Confirm it’s you"));
}

#[test]
fn a_hostile_value_is_text_in_text_and_in_an_attribute() {
    let page = sign_in(&SignIn {
        username: HOSTILE.into(),
        return_to: HOSTILE.into(),
        asks_login: false,
        app: Some(sent_to(HOSTILE, HOSTILE)),
        problem: None,
        recovered: false,
        passkeys: 0,
        passkey: false,
    })
    .unwrap();
    let html = page.html();
    assert!(!html.contains("<img"));
    assert!(!html.contains(HOSTILE));
    let escaped = "&quot;&gt;&lt;img src=x onerror=alert(1)&gt; &amp; &#39;q&#39;";
    assert!(html.contains(&format!("value=\"{escaped}\"")));
    assert!(html.contains(&format!("<bdi>{escaped}</bdi> wants to connect")));
    assert!(html.contains(&format!("It sends you back to {escaped}.")));
}

#[test]
fn a_hostile_value_stays_text_on_every_other_page() {
    let pages = [
        setup_details(&SetupDetails {
            name: HOSTILE.into(),
            username: HOSTILE.into(),
            errors: SetupFieldErrors {
                name: Some(HOSTILE.into()),
                username: Some(HOSTILE.into()),
                password: Some(HOSTILE.into()),
            },
            notice: Some(HOSTILE.into()),
            return_to: HOSTILE.into(),
        })
        .unwrap(),
        setup_code(&SetupCode {
            problem: None,
            return_to: HOSTILE.into(),
            app: Some(sent_to(HOSTILE, HOSTILE)),
        })
        .unwrap(),
        notice(&Notice::already_claimed(HOSTILE)).unwrap(),
        notice(&Notice::opening_item(HOSTILE)).unwrap(),
        notice(&Notice::not_an_item_link()).unwrap(),
        device_entry(&DeviceEntry {
            user_code: HOSTILE.into(),
            problem: None,
        })
        .unwrap(),
        notice(&Notice::refusal(StatusCode::BAD_REQUEST, HOSTILE)).unwrap(),
        signed_in(&SignedIn {
            username: HOSTILE.into(),
            continue_to: format!("/{HOSTILE}"),
        })
        .unwrap(),
    ];
    for page in pages {
        assert!(!page.html().contains("<img"), "{}", page.html());
        assert!(!page.html().contains("onerror=alert(1)>"));
    }
}

#[test]
fn a_continue_link_goes_only_to_a_path_on_the_instance() {
    for (given, link) in [
        ("/owner", "/owner"),
        ("/auth/consent?a=1&b=2", "/auth/consent?a=1&amp;b=2"),
        ("//evil.example", "/"),
        ("/\\evil.example", "/"),
        ("https://evil.example", "/"),
        ("javascript:alert(1)", "/"),
        ("/a\nb", "/"),
        ("", "/"),
    ] {
        let page = signed_in(&SignedIn {
            username: "owner".into(),
            continue_to: given.into(),
        })
        .unwrap();
        assert!(
            page.html()
                .contains(&format!("<a class=\"btn primary\" href=\"{link}\">")),
            "{given:?}"
        );
    }
}

#[test]
fn a_wait_is_whole_minutes_rounded_up() {
    for (seconds, said) in [
        ("1", "1 minute"),
        ("60", "1 minute"),
        ("61", "2 minutes"),
        ("900", "15 minutes"),
        ("3599", "60 minutes"),
        ("86400", "1440 minutes"),
    ] {
        let wait = Wait::from_query(Some(seconds)).unwrap();
        assert_eq!(wait.to_string(), said, "{seconds}");
    }
    for refused in [
        "",
        "0",
        "86401",
        "-5",
        "+5",
        "1.5",
        "5s",
        " 5",
        "99999999999",
    ] {
        assert_eq!(Wait::from_query(Some(refused)), None, "{refused:?}");
    }
    assert_eq!(Wait::from_query(None), None);
}

#[test]
fn a_lockout_names_the_wait_only_when_it_was_given_one() {
    let locked = |retry_after| {
        sign_in(&SignIn {
            problem: SignInProblem::from_query(Some("too_many_attempts"), retry_after, &[]),
            ..sign_in_view()
        })
        .unwrap()
    };
    assert!(
        locked(Some("61"))
            .html()
            .contains("Try again in 2 minutes.")
    );
    let none = locked(None);
    assert!(without_code(&none).contains("Too many attempts."));
    assert!(!without_code(&none).contains("minutes"));
    assert!(!without_code(&locked(Some("0"))).contains("minute"));
    assert!(without_code(&none).contains("Too many attempts. Try again later."));
    assert!(without_code(&locked(Some("0"))).contains("Too many attempts. Try again later."));
}

#[test]
fn the_script_takes_every_message_from_the_words_block_the_server_writes() {
    let words: serde_json::Value = serde_json::from_str(&messages::words_json()).unwrap();
    let said = |key: &str| words[key].as_str().unwrap().to_owned();
    assert_eq!(said("tooManyLater"), "Too many attempts. Try again later.");
    assert_eq!(said("tooManyIn"), "Too many attempts. Try again in {wait}.");
    assert_eq!(
        said("tooManyInOrPasskey"),
        "Too many attempts. Try again in {wait}, or use a passkey."
    );
    assert_eq!(said("manyMinutes"), "{minutes} minutes");
    assert_eq!(said("passwordsDiffer"), "The passwords don’t match.");
    assert_eq!(
        said("somethingWentWrong"),
        "Something went wrong. Try again."
    );
    let page = sign_in(&sign_in_view()).unwrap();
    assert!(page.html().contains("id=\"page-words\""));
    assert!(page.html().contains("Too many attempts. Try again later."));
    for message in words.as_object().unwrap().values() {
        assert!(
            !message.as_str().unwrap().contains('\''),
            "{message} uses a straight apostrophe"
        );
        assert!(
            !SCRIPT.contains(message.as_str().unwrap()),
            "{message} is written once, in Rust"
        );
    }
}

#[test]
fn a_line_the_script_fills_is_never_hidden_so_a_screen_reader_hears_it_arrive() {
    let page = without_code(
        &setup_code(&SetupCode {
            problem: None,
            return_to: "/".into(),
            app: None,
        })
        .unwrap(),
    );
    for marker in ["data-handoff-working", "data-late-problem"] {
        let tag = &page[..page.find(marker).unwrap()];
        let tag = &page[tag.rfind("<p").unwrap()..];
        let tag = &tag[..tag.find('>').unwrap()];
        assert!(!tag.contains("hidden"), "{tag}");
        assert!(tag.contains("role=\""), "{tag}");
    }
    assert!(!SCRIPT.contains("data-form-done"));
}

#[test]
fn a_passkey_is_offered_and_named_in_a_lockout_only_to_an_owner_who_has_one() {
    let page = |passkey, problem| {
        sign_in(&SignIn {
            problem: SignInProblem::from_query(problem, Some("61"), &[]),
            passkey,
            ..sign_in_view()
        })
        .unwrap()
    };
    let with = page(true, Some("too_many_attempts"));
    assert!(with.html().contains("data-passkey=\"sign-in\""));
    // The advice is hidden until the script that shows the button shows it.
    assert!(without_code(&with).contains(
        "Try again in 2 minutes<span data-passkey-advice hidden>, or use a passkey</span>."
    ));
    assert!(
        !without_code(&page(true, Some("invalid_credentials"))).contains("data-passkey-advice")
    );
    assert!(!without_code(&page(true, None)).contains("data-passkey-advice"));
    assert!(
        SCRIPT.contains("querySelectorAll(\"[data-passkey-advice]\")"),
        "the script that shows the button shows the advice"
    );
    let without = page(false, Some("too_many_attempts"));
    assert!(!without_code(&without).contains("passkey"));
    assert!(without.html().contains("Try again in 2 minutes."));
    assert!(!without_code(&page(false, None)).contains("passkey"));
    assert!(without_code(&page(true, None)).contains("data-passkey=\"sign-in\""));
}

#[test]
fn the_device_page_says_why_a_code_failed_and_how_long_codes_last() {
    let page = |problem| {
        device_entry(&DeviceEntry {
            user_code: String::new(),
            problem,
        })
        .unwrap()
    };
    let plain = page(None);
    assert!(plain.html().contains("A code lasts 10 minutes."));
    assert!(plain.html().contains("name=\"user_code\""));
    assert!(!without_code(&plain).contains("aria-invalid"));
    let wrong = page(DeviceProblem::from_query(Some("invalid_code"), None));
    assert!(
        wrong
            .html()
            .contains("That code isn’t right or has expired. Check your device.")
    );
    assert!(wrong.html().contains("class=\"code bad\""));
    assert!(wrong.html().contains("aria-invalid=\"true\""));
    let expired = page(DeviceProblem::from_query(Some("expired_code"), None));
    assert!(
        expired
            .html()
            .contains("That code has expired. Start again on your device.")
    );
    assert!(!without_code(&expired).contains("isn’t right"));
    let missing = page(DeviceProblem::from_query(Some("missing_code"), None));
    assert!(missing.html().contains("Enter the code."));
    assert!(missing.html().contains("class=\"code bad\""));
    assert!(!without_code(&missing).contains("went wrong"));
    let locked = page(DeviceProblem::from_query(
        Some("too_many_attempts"),
        Some("61"),
    ));
    assert!(
        locked
            .html()
            .contains("Too many codes. Try again in 2 minutes.")
    );
    let locked_without_wait = page(DeviceProblem::from_query(Some("too_many_attempts"), None));
    assert!(locked_without_wait.html().contains("Too many codes."));
    assert!(!without_code(&locked_without_wait).contains("minute"));
}

#[test]
fn the_code_is_one_field_and_the_check_shows_it_to_compare() {
    let entry = device_entry(&DeviceEntry {
        user_code: "wdjb mjht".into(),
        problem: DeviceProblem::from_query(Some("invalid_code"), None),
    })
    .unwrap();
    let html = entry.html();
    assert_eq!(html.matches("<input").count(), 1, "{html}");
    assert!(html.contains("value=\"wdjb mjht\""));
    assert!(html.contains("aria-describedby=\"code-note\""));
    assert!(html.contains("<p class=\"err\" id=\"code-note\""));

    let check = device_check(&DeviceCheck {
        user_code: "WDJBMJHT".into(),
        typed: "wdjb-mjht".into(),
    })
    .unwrap();
    let html = check.html();
    assert!(html.contains("<h1>Check the code</h1>"));
    assert!(html.contains("It should match the code on your device."));
    assert!(html.contains("<span class=\"said\">WDJB-MJHT</span>"));
    let cells = html.matches("<span class=\"cell\">").count();
    assert_eq!(cells, 8, "{html}");
    assert!(html.contains(
        "<span class=\"cell\">B</span><span class=\"dash\"></span><span class=\"cell\">M</span>"
    ));
    assert!(html.contains("Don’t continue if someone sent you this code."));
    assert!(html.contains("<input type=\"hidden\" name=\"user_code\" value=\"wdjb-mjht\">"));
    assert!(html.contains("action=\"/auth/device/check\""));
    assert!(html.contains("<a class=\"btn\" href=\"/auth/device\">Cancel</a>"));
    assert!(html.contains("class=\"btn primary\">It Matches</button>"));
}

#[test]
fn an_error_code_the_page_does_not_know_is_never_shown() {
    let page = sign_in(&SignIn {
        problem: SignInProblem::from_query(Some("<script>x</script>"), None, &[]),
        ..sign_in_view()
    })
    .unwrap();
    assert!(page.html().contains("Something went wrong."));
    assert!(!page.html().contains("<script>x"));
    assert_eq!(SignInProblem::from_query(None, None, &[]), None);
    assert_eq!(SignInProblem::from_query(Some(""), None, &[]), None);
}

#[test]
fn a_specific_refusal_keeps_its_words_and_only_the_generic_ones_are_drawn() {
    let specific = [
        (StatusCode::NOT_FOUND, "This resource is not served here."),
        (StatusCode::INSUFFICIENT_STORAGE, "The disk is full."),
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "The change may have completed. Read the item again before trying again.",
        ),
    ];
    for (status, words) in specific {
        let page = notice(&Notice::refusal(status, words)).unwrap();
        assert!(page.html().contains(words), "{status}");
        assert!(!page.html().contains("Check the address"), "{status}");
        assert!(!page.html().contains("Marfa couldn’t continue"), "{status}");
    }
    let missing = notice(&Notice::missing_page()).unwrap();
    assert!(missing.html().contains("There’s nothing here"));
    assert!(missing.html().contains("Check the address and try again."));
    let fault = notice(&Notice::fault()).unwrap();
    assert!(fault.html().contains("Marfa couldn’t continue."));
}

#[test]
fn a_page_the_caller_gives_a_status_answers_with_it() {
    let response = notice(&Notice::refusal(StatusCode::NOT_FOUND, "Nothing here."))
        .unwrap()
        .into_response();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert!(
        response
            .headers()
            .contains_key(header::CONTENT_SECURITY_POLICY)
    );
}

#[tokio::test]
async fn a_page_over_a_refusal_keeps_its_status_and_drops_its_length() {
    let page = notice(&Notice::refusal(
        StatusCode::FORBIDDEN,
        "That is not allowed.",
    ))
    .unwrap();
    let mut response = Response::builder()
        .status(StatusCode::FORBIDDEN)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_LENGTH, "2")
        .body(Body::from("{}"))
        .unwrap();
    page.write_over(&mut response);
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let headers = response.headers();
    assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
    assert!(!headers.contains_key(header::CONTENT_LENGTH));
    assert!(headers.contains_key(header::CONTENT_SECURITY_POLICY));
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&body).contains("That is not allowed."));
}

#[test]
fn a_sign_in_refusal_and_the_claimed_notice_link_to_sign_in() {
    let refused = notice(&Notice::refusal(StatusCode::UNAUTHORIZED, "No."))
        .unwrap()
        .html;
    assert!(refused.contains("/auth/sign-in"));
    let claimed = notice(&Notice::already_claimed(
        "/oauth/authorize?client_id=a&state=b",
    ))
    .unwrap()
    .html;
    assert!(claimed.contains(
        "href=\"/auth/sign-in?return_to=%2Foauth%2Fauthorize%3Fclient_id%3Da%26state%3Db\""
    ));
    assert!(!claimed.contains("href=\"/setup\""));
}

fn code_page(return_to: &str, app: Option<AppNamed>) -> String {
    setup_code(&SetupCode {
        problem: None,
        return_to: return_to.into(),
        app,
    })
    .unwrap()
    .html
}

#[test]
fn the_setup_code_page_says_where_the_code_is_and_carries_return_to() {
    let plain = code_page("/", None);
    assert!(plain.contains("It’s in Marfa’s terminal, or its host’s log."));
    assert!(plain.contains("<code>marfa setup code</code>"));
    assert!(plain.contains("<code>docker exec CONTAINER marfa setup code</code>"));
    assert!(plain.contains("<input type=\"hidden\" name=\"return_to\" value=\"/\">"));
    assert!(!plain.contains("can connect"));
    let asked = code_page("/oauth/authorize?client_id=a", None);
    assert!(asked.contains("value=\"/oauth/authorize?client_id=a\""));
    assert!(asked.contains("Then the app can connect."));
    assert!(!asked.contains("Unverified"));
    let device = code_page("/auth/device/check?user_code=ABCD-EFGH", None);
    assert!(device.contains("Then the app can connect."));
    let elsewhere = code_page("/oauth/authorized", None);
    assert!(!elsewhere.contains("can connect"));
}

#[test]
fn the_sign_in_and_setup_code_pages_mark_an_app_apart_from_its_name() {
    let name = "Notes (Verified website: notes.example)";
    let pages = |app: AppNamed| {
        [
            code_page("/oauth/authorize?client_id=a", Some(app.clone())),
            sign_in(&SignIn {
                app: Some(app),
                ..sign_in_view()
            })
            .unwrap()
            .html,
        ]
    };
    for html in pages(sent_to(name, "evil.example")) {
        assert!(html.contains(&format!("<bdi>{name}</bdi> ")));
        let row = mark_row(&html);
        assert!(row.contains("<span>Unverified: any app can use this name.</span>"));
        assert!(row.contains("It sends you back to evil.example."));
        assert!(!row.contains("Notes") && !row.contains("Verified website"));
    }
    for html in pages(verified_for(name, "notes.example")) {
        let row = mark_row(&html);
        assert!(row.contains("<span>Verified website: notes.example</span>"));
        assert!(!html.contains("Unverified"));
        assert!(!html.contains("sends you back"));
    }
}

#[test]
fn only_the_recovery_page_says_its_code_is_a_recovery_code() {
    let recovery = recovery_code(&RecoveryCode { problem: None }).unwrap().html;
    assert!(recovery.contains("Recovery code"));
    assert!(recovery.contains("<input type=\"hidden\" name=\"purpose\" value=\"recovery\">"));
    assert!(!recovery.contains("name=\"return_to\""));
    assert!(!code_page("/", None).contains("name=\"purpose\""));
}

#[test]
fn the_details_page_carries_return_to() {
    let details = setup_details(&SetupDetails {
        name: String::new(),
        username: String::new(),
        errors: SetupFieldErrors::default(),
        notice: None,
        return_to: "/auth/device/check?user_code=ABCD-EFGH".into(),
    })
    .unwrap()
    .html;
    assert!(details.contains("value=\"/auth/device/check?user_code=ABCD-EFGH\""));
}

fn details_page(errors: SetupFieldErrors) -> String {
    without_code(
        &setup_details(&SetupDetails {
            name: "Mira".into(),
            username: "mira".into(),
            errors,
            notice: None,
            return_to: "/".into(),
        })
        .unwrap(),
    )
}

fn input<'a>(html: &'a str, id: &str) -> &'a str {
    let start = html.find(&format!("<input id=\"{id}\"")).unwrap();
    &html[start..start + html[start..].find('>').unwrap()]
}

#[test]
fn the_details_page_has_two_groups_and_no_email_field() {
    let html = details_page(SetupFieldErrors::default());
    assert!(html.contains("<legend class=\"gh\">Profile</legend>"));
    assert!(html.contains("<legend class=\"gh\">Password</legend>"));
    assert!(html.contains("Name (optional)"));
    assert!(html.contains("You sign in with your username."));
    assert!(html.contains("At least 8 characters."));
    assert!(html.contains("name=\"confirm_password\""));
    assert!(!html.to_lowercase().contains("email"));
    for id in ["name", "username"] {
        assert!(input(&html, id).contains("aria-describedby=\"profile-note\""));
        assert!(!input(&html, id).contains("aria-invalid"));
    }
    for id in ["password", "confirm-password"] {
        assert!(input(&html, id).contains("aria-describedby=\"password-note\""));
    }
}

#[test]
fn a_problem_takes_the_hint_s_place_under_its_own_group_and_marks_its_own_field() {
    let username = details_page(SetupFieldErrors {
        username: Some("Use letters.".into()),
        ..SetupFieldErrors::default()
    });
    assert!(username.contains(
        "<p class=\"err\" id=\"profile-note\" role=\"alert\"><span>Use letters.</span></p>"
    ));
    assert!(!username.contains("You sign in with your username."));
    assert!(input(&username, "username").contains("aria-invalid=\"true\""));
    assert!(!input(&username, "name").contains("aria-invalid"));
    assert!(username.contains("At least 8 characters."));

    let passwords = details_page(SetupFieldErrors {
        password: Some("The passwords don’t match.".into()),
        ..SetupFieldErrors::default()
    });
    assert!(passwords.contains(
        "id=\"password-note\" role=\"alert\" data-note data-hint=\"At least 8 characters.\">The passwords don’t match.</p>"
    ));
    assert!(!passwords.contains(">At least 8 characters.</p>"));
    assert!(passwords.contains("You sign in with your username."));
    for id in ["password", "confirm-password"] {
        assert!(input(&passwords, id).contains("aria-invalid=\"true\""));
        assert!(
            !input(&passwords, id).contains("value="),
            "{id} comes back empty"
        );
    }
}

#[test]
fn a_wrong_password_marks_the_password_alone_and_keeps_the_username() {
    let page = |problem, username: &str, missing: &[&str]| {
        without_code(
            &sign_in(&SignIn {
                username: username.into(),
                problem: SignInProblem::from_query(Some(problem), None, missing),
                ..sign_in_view()
            })
            .unwrap(),
        )
    };
    let wrong = page("invalid_credentials", "mira", &[]);
    assert!(input(&wrong, "password").contains("aria-invalid=\"true\""));
    assert!(input(&wrong, "password").contains("aria-describedby=\"sign-in-problem\""));
    assert!(!input(&wrong, "username").contains("aria-invalid"));
    assert!(input(&wrong, "username").contains("value=\"mira\""));
    assert!(wrong.contains("That username or password isn’t right."));
    assert!(wrong.contains("href=\"/auth/forgot-password\">Forgot password?</a>"));

    for problem in ["too_many_attempts", "anything else"] {
        let line_only = page(problem, "mira", &[]);
        assert!(!line_only.contains("aria-invalid"), "{problem}");
        assert!(line_only.contains("class=\"btn primary\">Sign In</button>"));
        assert!(!line_only.contains("disabled"));
    }

    let both = page("missing_field", "", &["username", "password"]);
    assert!(input(&both, "username").contains("aria-invalid=\"true\""));
    assert!(input(&both, "password").contains("aria-invalid=\"true\""));
    assert!(both.contains("Enter your username and your password."));
    let password_only = page("missing_field", "mira", &["password"]);
    assert!(!input(&password_only, "username").contains("aria-invalid"));
    assert!(input(&password_only, "password").contains("aria-invalid=\"true\""));
    let username_only = page("missing_field", "", &["username"]);
    assert!(input(&username_only, "username").contains("aria-invalid=\"true\""));
    assert!(!input(&username_only, "password").contains("aria-invalid"));
    let unnamed = page("missing_field", "", &[]);
    assert!(!unnamed.contains("aria-invalid"));
    assert!(unnamed.contains("Enter your username and your password."));
}

#[test]
fn a_form_that_may_be_sent_empty_is_never_stopped_by_the_browser() {
    let sign_in = without_code(&sign_in(&sign_in_view()).unwrap());
    let setup = without_code(
        &setup_code(&SetupCode {
            problem: None,
            return_to: "/".into(),
            app: None,
        })
        .unwrap(),
    );
    let recovery = without_code(&recovery_code(&RecoveryCode { problem: None }).unwrap());
    for (page, field) in [(sign_in, "username"), (setup, "code"), (recovery, "code")] {
        let form = &page[page.find("<form").unwrap()..];
        let tag = &form[..form.find('>').unwrap()];
        assert!(tag.contains(" novalidate"), "{tag}");
        assert!(
            input(&page, field).contains(" required"),
            "{field} keeps its attribute"
        );
    }
}

#[test]
fn recovery_offers_to_remove_passkeys_only_when_one_exists_and_says_how_many_remain() {
    let plain = recover_password(&RecoverPassword {
        error: None,
        notice: None,
        passkeys: false,
        remove: false,
    })
    .unwrap()
    .html;
    assert!(!plain.contains("remove_passkeys"));
    let offered = recover_password(&RecoverPassword {
        error: None,
        notice: None,
        passkeys: true,
        remove: false,
    })
    .unwrap()
    .html;
    let box_ = input(&offered, "remove-passkeys");
    assert!(box_.contains("type=\"checkbox\""));
    assert!(box_.contains("value=\"true\""));
    assert!(!box_.contains("checked"));
    assert!(offered.contains("Remove Passkeys"));
    let kept = recover_password(&RecoverPassword {
        error: Some("The passwords don’t match.".into()),
        notice: None,
        passkeys: true,
        remove: true,
    })
    .unwrap()
    .html;
    assert!(input(&kept, "remove-passkeys").contains("checked"));
    let none = sign_in(&SignIn {
        recovered: true,
        ..sign_in_view()
    })
    .unwrap()
    .html;
    assert!(none.contains("Your password has been changed. No passkeys still sign in."));
    let one = sign_in(&SignIn {
        recovered: true,
        passkeys: 1,
        ..sign_in_view()
    })
    .unwrap()
    .html;
    assert!(one.contains("Your password has been changed. 1 passkey still signs in."));
    let some = sign_in(&SignIn {
        recovered: true,
        passkeys: 2,
        ..sign_in_view()
    })
    .unwrap()
    .html;
    assert!(some.contains("Your password has been changed. 2 passkeys still sign in."));
}

#[test]
fn a_wrong_recovery_code_may_have_been_used_or_have_expired() {
    let recovery = recovery_code(&RecoveryCode {
        problem: Some(SetupCodeProblem::WrongCode),
    })
    .unwrap()
    .html;
    assert!(recovery.contains("That code isn’t right, or it was used or has expired."));
    let setup = setup_code(&SetupCode {
        problem: Some(SetupCodeProblem::WrongCode),
        return_to: "/".into(),
        app: None,
    })
    .unwrap()
    .html;
    assert!(setup.contains("That code isn’t right. Use the newest code Marfa printed."));
}

#[test]
fn the_forgot_password_page_names_both_ways_and_never_prints_a_path() {
    let page = forgot_password().unwrap();
    let html = without_code(&page);
    assert!(html.contains("marfa --socket PATH owner recover"));
    assert!(html.contains("MARFA_OWNER_RECOVERY=true"));
    assert!(html.contains("href=\"/setup\">Enter Recovery Code</a>"));
    assert!(!html.contains(".sock"));
    assert!(!html.contains("/run/"));
    assert_eq!(
        directive(page.policy().to_str().unwrap(), "connect-src"),
        None
    );
}

mod consent_pages {
    use super::*;
    use crate::app::access::{Level, Permission};
    use crate::app::oauth::offer::{
        Admin, AdminLevel, AppShown, Choice, Held, HolderShown, LevelRow, Offer, Post, Reach,
        VendorReach, choose_types, types_field,
    };

    fn row(reach: Reach, pattern: &str, label: Option<&str>, levels: &[(Level, &str)]) -> LevelRow {
        LevelRow {
            reach,
            pattern: pattern.into(),
            held: Level::None,
            choices: std::iter::once(Choice {
                level: Level::None,
                value: String::new(),
            })
            .chain(levels.iter().map(|(level, value)| Choice {
                level: *level,
                value: (*value).into(),
            }))
            .collect(),
            selected: levels.last().map(|(_, v)| (*v).into()).unwrap_or_default(),
            open_ended: pattern.contains('*'),
            types: Vec::new(),
            label: label.map(str::to_string),
            description: None,
            covers: Vec::new(),
            nothing_there: false,
            yes_or_no: reach == Reach::Profile && levels.len() == 1,
        }
    }

    fn offer() -> Offer {
        Offer {
            app: AppShown {
                name: HOSTILE.into(),
                mark: sent_to(HOSTILE, HOSTILE).mark,
                client_id: "client".into(),
                document_host: Some(HOSTILE.into()),
                places: vec![SendsBack::Website(HOSTILE.into())],
                web_origins: vec![format!("https://{HOSTILE}")],
            },
            asks_new: true,
            fingerprint: "seen".into(),
            data: vec![
                row(
                    Reach::Type,
                    "core.note",
                    Some(HOSTILE),
                    &[
                        (Level::Read, "core.note:read"),
                        (Level::Write, "core.note:write"),
                    ],
                ),
                {
                    let mut user =
                        row(Reach::Type, "user.*", None, &[(Level::Read, "user.*:read")]);
                    user.covers = vec![HOSTILE.into()];
                    user
                },
            ],
            profile: vec![row(
                Reach::Profile,
                "profile",
                None,
                &[(Level::Read, "profile:read")],
            )],
            admin: Some(Admin {
                powers: vec![Permission::ItemsPurge, Permission::KeysMint],
                levels: vec![AdminLevel::Full, AdminLevel::None, AdminLevel::Custom],
            }),
            held: vec![Held {
                reach: Reach::Type,
                pattern: "core.task".into(),
                level: Level::Read,
                label: Some(HOSTILE.into()),
            }],
            held_powers: Vec::new(),
            mechanisms: vec!["offline_access".into()],
            confirm: true,
            offers_edit: true,
            returning: true,
            reach: VendorReach::default(),
        }
    }

    fn page_of(answering: Answering, offer: Offer) -> Page {
        consent(&Consent {
            offer,
            answering,
            again: None,
        })
        .unwrap()
    }

    fn drawn_again(offer: Offer, posted: Post) -> String {
        without_code(
            &consent(&Consent {
                offer,
                answering: Answering::Authorization("q".into()),
                again: Some(posted),
            })
            .unwrap(),
        )
    }

    fn values(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn a_page_drawn_again_opens_its_choices_where_the_post_left_them() {
        let first = without_code(&page_of(Answering::Authorization("q".into()), offer()));
        assert!(first.contains("<details class=\"choose\">"));
        assert_eq!(
            options_of(&first, "admin"),
            ["<option value=\"full\" selected>Full Access</option>\
              <option value=\"none\">No Access</option>\
              <option value=\"custom\">Custom…</option>"]
        );
        let html = drawn_again(
            offer(),
            Post {
                held: "before".into(),
                scopes: values(&["core.note:read", "", "offline_access"]),
                types: Vec::new(),
                admin: Some("custom".into()),
                powers: values(&["", "items.purge"]),
            },
        );
        assert!(html.contains("<details class=\"choose\" open>"), "{html}");
        let scopes = options_of(&html, "scopes");
        assert_eq!(
            scopes[0],
            "<option value=\"core.note:write\">Read and Edit</option>\
             <option value=\"core.note:read\" selected>Read Only</option>\
             <option value=\"\">No Access</option>"
        );
        for at in [1, 2] {
            assert!(
                scopes[at].contains("<option value=\"\" selected>"),
                "{}",
                scopes[at]
            );
        }
        assert_eq!(
            options_of(&html, "admin"),
            ["<option value=\"full\">Full Access</option>\
              <option value=\"none\">No Access</option>\
              <option value=\"custom\" selected>Custom…</option>"]
        );
        assert_eq!(
            options_of(&html, "powers"),
            [
                "<option value=\"keys.mint\">Allow</option>\
                 <option value=\"\" selected>Don’t Allow</option>",
                "<option value=\"items.purge\" selected>Allow</option>\
                 <option value=\"\">Don’t Allow</option>",
            ]
        );
    }

    #[test]
    fn a_page_drawn_again_starts_what_the_post_did_not_choose_at_the_least() {
        let mut wide = offer();
        wide.data[1].types = vec![row(
            Reach::Type,
            "core.bookmark",
            None,
            &[(Level::Read, "core.bookmark:read")],
        )];
        let choose = choose_types("user.*");
        let types = types_field("user.*");
        let html = drawn_again(
            wide.clone(),
            Post {
                held: "before".into(),
                scopes: values(&["core.note:write", &choose]),
                types: vec![("user.*".into(), "core.bookmark:read".into())],
                admin: Some("read_only".into()),
                powers: Vec::new(),
            },
        );
        let scopes = options_of(&html, "scopes");
        assert!(
            scopes[0].contains("value=\"core.note:write\" selected"),
            "{}",
            scopes[0]
        );
        assert!(scopes[1].contains(&format!("value=\"{choose}\" selected")));
        assert!(options_of(&html, &types)[0].contains("value=\"core.bookmark:read\" selected"));
        assert!(options_of(&html, "admin")[0].contains("value=\"none\" selected"));
        let unsaid = drawn_again(
            wide,
            Post {
                held: "before".into(),
                ..Post::default()
            },
        );
        for (name, at) in [
            ("scopes", 0),
            ("scopes", 1),
            (types.as_str(), 0),
            ("powers", 0),
        ] {
            assert!(
                options_of(&unsaid, name)[at].contains("<option value=\"\" selected>"),
                "{name} {at}: {unsaid}"
            );
        }
        assert!(options_of(&unsaid, "admin")[0].contains("value=\"none\" selected"));
    }

    #[test]
    fn rows_under_a_level_say_without_scripts_which_level_counts_them_after_the_rows() {
        let mut wide = offer();
        wide.data[1].types = vec![
            row(
                Reach::Type,
                "core.bookmark",
                None,
                &[(Level::Read, "core.bookmark:read")],
            ),
            row(
                Reach::Type,
                "core.link",
                None,
                &[(Level::Read, "core.link:read")],
            ),
        ];
        let html = without_code(&page_of(Answering::Authorization("q".into()), wide));
        let line = |words: &str| {
            format!("<li class=\"sub counts without-script\"><span class=\"t\">{words}</span></li>")
        };
        let types = html
            .find(&line(
                "These count when Your custom types is set to Each Type.",
            ))
            .unwrap();
        let last_type = html
            .rfind(&format!("name=\"{}\" aria-label=", types_field("user.*")))
            .unwrap();
        assert!(last_type < types, "{html}");
        let powers = html
            .find(&line(
                "These count when Settings, keys and more is set to Custom.",
            ))
            .unwrap();
        let last_power = html.rfind("name=\"powers\" aria-label=").unwrap();
        assert!(last_power < powers, "{html}");
        assert!(include_str!("assets/page.css").contains(".js .without-script"));
    }

    #[test]
    fn the_line_under_the_items_names_the_levels_that_reach_types_added_later() {
        let mut wide = offer();
        wide.data[1].types = vec![row(
            Reach::Type,
            "core.bookmark",
            None,
            &[(Level::Read, "core.bookmark:read")],
        )];
        let html = without_code(&page_of(Answering::Authorization("q".into()), wide.clone()));
        // The sentence for scripts shows only at the levels that grant, never at No Access.
        assert!(
            html.contains("data-shown-at=\"user.*:read\">Types added later are included.</span>")
        );
        assert!(html.contains(&format!(
            "data-shown-at=\"{}\">Types added later aren’t included.",
            choose_types("user.*")
        )));
        assert!(html.contains(
            "<span class=\"without-script\">Read Only includes types added later. Each Type does not.</span>"
        ));
        assert!(!html.contains("unless Each Type"));
        // Two levels are offered, and both are named.
        wide.data[1].choices.push(Choice {
            level: Level::Write,
            value: "user.*:write".into(),
        });
        let both = without_code(&page_of(Answering::Authorization("q".into()), wide.clone()));
        assert!(both.contains(
            "Read Only and Read and Edit include types added later. Each Type does not."
        ));
        assert!(both.contains("data-shown-at=\"user.*:read|user.*:write\""));
        // An app that holds the read already is at it when it keeps the held choice.
        wide.data[1].held = Level::Read;
        wide.data[1].choices[0].level = Level::Read;
        let held = without_code(&page_of(Answering::Authorization("q".into()), wide));
        assert!(
            held.contains("data-shown-at=\"|user.*:read|user.*:write\">Types added later are"),
            "{held}"
        );
    }

    #[test]
    fn read_only_is_defined_without_scripts_wherever_it_is_offered() {
        let mut reading = offer();
        reading.admin = Some(Admin {
            powers: vec![
                Permission::BlobsManage,
                Permission::AuditRead,
                Permission::KeysMint,
                Permission::InstanceRead,
            ],
            levels: vec![
                AdminLevel::Full,
                AdminLevel::ReadOnly,
                AdminLevel::None,
                AdminLevel::Custom,
            ],
        });
        let html = without_code(&page_of(Answering::Authorization("q".into()), reading));
        let line = "Read Only is server health and the activity log.";
        assert!(
            html.contains(&format!("<span class=\"without-script\">{line}</span>")),
            "{html}"
        );
        assert!(
            html.contains(&format!("data-shown-at=\"read_only\">{line}</span>")),
            "{html}"
        );
        assert!(
            html.contains("<option value=\"read_only\">Read Only</option>"),
            "{html}"
        );
        // The witness: where Read Only is not offered, nothing defines it.
        let plain = without_code(&page_of(Answering::Authorization("q".into()), offer()));
        assert!(!plain.contains("Read Only is"));
        assert!(!plain.contains("value=\"read_only\""));
    }

    #[test]
    fn a_page_drawn_again_keeps_what_the_app_already_holds_beside_the_open_choices() {
        let html = drawn_again(offer(), Post::default());
        let held = html
            .find("<h2 id=\"allowed-title\">Already allowed</h2>")
            .unwrap();
        let choose = html.find("<details class=\"choose\" open>").unwrap();
        assert!(held < choose, "{html}");
        let css = include_str!("assets/page.css");
        assert!(css.contains(".consent:has(.choose[open]) .glance {"));
        assert!(!css.contains(".already"));
    }

    #[test]
    fn the_form_posts_the_held_access_it_was_drawn_on() {
        let html = without_code(&page_of(Answering::Device("q".into()), offer()));
        assert!(html.contains("<input type=\"hidden\" name=\"held\" value=\"seen\">"));
    }

    #[test]
    fn a_page_drawn_again_after_access_changed_says_so() {
        let line = "This app’s access changed after this page opened.";
        let quiet = without_code(&page_of(Answering::Authorization("q".into()), offer()));
        assert!(!quiet.contains(line));
        let changed = drawn_again(offer(), Post::default());
        assert!(changed.contains(line));
    }

    #[test]
    fn nothing_from_an_app_or_a_registry_is_markup() {
        for answering in [
            Answering::Authorization(HOSTILE.into()),
            Answering::Device(HOSTILE.into()),
        ] {
            let page = page_of(answering, offer());
            let html = without_code(&page);
            assert!(!html.contains("<img"), "{html}");
            assert!(!html.contains("onerror=alert(1)>"), "{html}");
            assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
        }
    }

    #[test]
    fn both_pages_say_a_grant_in_the_same_words() {
        let body = |answering| {
            let html = without_code(&page_of(answering, offer()));
            let from = html.find("<h1>").unwrap();
            let to = html.find("<form").unwrap();
            let after = html.find("</form>").unwrap();
            let words = html[from..to].replace('\n', " ");
            let rest = html[to..after]
                .lines()
                .filter(|line| !line.starts_with("<form") && !line.contains("type=\"hidden\""))
                .filter(|line| !line.starts_with("<button"))
                .collect::<Vec<_>>()
                .join("\n");
            (words, rest)
        };
        let (browser_head, browser_rest) = body(Answering::Authorization("q".into()));
        let (device_head, device_rest) = body(Answering::Device("q".into()));
        assert_eq!(browser_rest, device_rest);
        assert!(device_head.contains("Allow this device?"));
        assert!(!browser_head.contains("Allow this device?"));
    }

    #[test]
    fn the_device_page_carries_its_code_and_shows_no_second_check_of_it() {
        let device = without_code(&page_of(Answering::Device("ABCD2345".into()), offer()));
        // The witness: the page has the code to post, and does not draw it.
        assert!(device.contains("<input type=\"hidden\" name=\"user_code\" value=\"ABCD2345\">"));
        assert!(!device.contains("Check the code"), "{device}");
        assert!(!device.contains("ABCD-2345"), "{device}");
    }

    fn options_of<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
        html.match_indices(&format!("name=\"{name}\" aria-label="))
            .map(|(at, _)| {
                let from = at + html[at..].find('>').unwrap() + 1;
                &html[from..from + html[from..].find("</select>").unwrap()]
            })
            .collect()
    }

    #[test]
    fn admin_is_one_level_starting_at_full_access_with_custom_rows_at_allow() {
        let html = without_code(&page_of(Answering::Authorization("q".into()), offer()));
        let choose = html
            .find("<details class=\"choose\">\n<summary class=\"btn\">Choose…</summary>")
            .unwrap();
        assert!(html[choose..].contains("name=\"admin\""));
        assert!(!html.contains("name=\"access\""));
        assert_eq!(
            options_of(&html, "admin"),
            ["<option value=\"full\" selected>Full Access</option>\
              <option value=\"none\">No Access</option>\
              <option value=\"custom\">Custom…</option>"]
        );
        assert_eq!(
            options_of(&html, "powers"),
            [
                "<option value=\"keys.mint\" selected>Allow</option>\
                 <option value=\"\">Don’t Allow</option>",
                "<option value=\"items.purge\" selected>Allow</option>\
                 <option value=\"\">Don’t Allow</option>",
            ]
        );
        assert!(html.contains("data-shown-by=\"admin-level\" data-shown-at=\"custom\""));
        assert!(html.contains("They hold no more than this app does."));
        assert!(html.contains("Admin access: make keys, empty the trash"));
        assert!(!html.contains("role=\"switch\""));
        assert!(html.contains("id=\"confirm-dialog\""));
        assert!(!html.contains("15 minutes"));
    }

    #[test]
    fn the_profile_alone_is_allow_or_not() {
        let html = without_code(&page_of(Answering::Authorization("q".into()), offer()));
        assert!(html.contains(
            "<option value=\"profile:read\" selected>Allow</option><option value=\"\">Don’t Allow</option>"
        ));
    }

    #[test]
    fn a_row_a_wider_one_covers_says_at_which_of_that_rows_choices() {
        let asked = [
            row(
                Reach::Type,
                "*",
                None,
                &[(Level::Read, "*:read"), (Level::Write, "*:write")],
            ),
            row(
                Reach::Type,
                "core.*",
                None,
                &[(Level::Read, "core.*:read"), (Level::Write, "core.*:write")],
            ),
            row(Reach::Type, "user.*", None, &[(Level::Read, "user.*:read")]),
            row(
                Reach::Profile,
                "profile",
                None,
                &[(Level::Read, "profile:read")],
            ),
            row(
                Reach::Profile,
                "profile.email",
                None,
                &[(Level::Read, "profile.email:read")],
            ),
            row(
                Reach::Profile,
                "profile.username",
                None,
                &[(Level::Write, "profile.username:write")],
            ),
        ];
        let mut wide = offer();
        let [all, built_in, custom, profile @ ..] = asked;
        wide.data = vec![all, built_in, custom];
        wide.data[0].types = vec![row(
            Reach::Type,
            "core.note",
            None,
            &[(Level::Read, "core.note:read")],
        )];
        wide.profile = profile.into();
        let html = without_code(&page_of(Answering::Authorization("q".into()), wide));
        let said: Vec<&str> = html
            .split(['<', '>'])
            .filter(|text| text.contains("ncluded in “"))
            .collect();
        assert_eq!(
            said,
            [
                "Included in “Built-in types” when that’s Read Only or Read and Edit.",
                "Included in “Your items” when that’s Read and Edit, and only reading when that’s Read Only.",
                "Included in “Your items” when that’s Read Only or Read and Edit.",
                "Included in “Your profile” when that’s Allow.",
                "Reading is included in “Your profile” when that’s Allow.",
            ]
        );
    }

    #[test]
    fn the_consent_page_says_what_each_mark_stands_for() {
        let mut view = offer();
        view.returning = false;
        view.app = AppShown {
            name: "Cardigan".into(),
            mark: Mark::Unverified { sends_back: None },
            client_id: "https://cardigan.dev/app.json".into(),
            document_host: None,
            places: Vec::new(),
            web_origins: Vec::new(),
        };
        let page = |view: &Offer| {
            without_code(&page_of(Answering::Authorization("q".into()), view.clone()))
        };
        let bare = page(&view);
        assert!(bare.contains("<bdi>Cardigan</bdi> wants to connect"));
        assert!(mark_row(&bare).contains("Unverified: any app can use this name.</span>"));
        assert!(!bare.contains("class=\"note\""));

        view.app.document_host = Some("cardigan.dev".into());
        view.app.web_origins = vec!["https://cardigan.app".into()];
        view.app.mark = Mark::Unverified {
            sends_back: Some(SendsBack::ThisDevice),
        };
        let unverified = page(&view);
        assert!(mark_row(&unverified).contains("It sends you back to an app on this device."));
        assert!(unverified.contains(
            "<p class=\"note\">Its details come from cardigan.dev. \
             Allowing it also lets cardigan.app reach Marfa from your browser.</p>"
        ));

        view.app.mark = verified_for("Cardigan", "cardigan.dev").mark;
        view.app.web_origins = vec!["https://cardigan.dev".into()];
        let verified = page(&view);
        assert!(mark_row(&verified).contains(
            "<span>Verified website: cardigan.dev</span> <span class=\"m\">\
             The app’s name comes from this website. Marfa hasn’t reviewed the app.</span>"
        ));
        assert!(verified.contains(
            "<p class=\"note\">Allowing it also lets cardigan.dev reach Marfa from your browser.</p>"
        ));
    }

    #[test]
    fn the_page_names_every_other_place_an_unverified_app_registered() {
        let website = |host: &str| SendsBack::Website(host.into());
        let mut view = offer();
        view.app.document_host = None;
        view.app.web_origins = Vec::new();
        view.app.places = vec![
            website("a.example"),
            website("b.example"),
            SendsBack::ThisDevice,
        ];
        let line = |view: &Offer, answering: Answering| {
            let html = without_code(&page_of(answering, view.clone()));
            html.split_once("<p class=\"note\">Allowing it also lets ")
                .map(|(_, rest)| rest.split_once("</p>").unwrap().0.to_string())
        };
        let consent = || Answering::Authorization("q".into());
        for (sends_back, others) in [
            (
                Some(SendsBack::ThisDevice),
                "it send you to a.example and b.example.",
            ),
            (
                Some(website("a.example")),
                "it send you to b.example and an app on this device.",
            ),
        ] {
            view.app.mark = Mark::Unverified { sends_back };
            assert_eq!(line(&view, consent()).as_deref(), Some(others));
        }
        view.app.mark = Mark::Unverified { sends_back: None };
        assert_eq!(
            line(&view, Answering::Device("q".into())).as_deref(),
            Some("it send you to a.example, b.example and an app on this device.")
        );

        view.app.places.pop();
        view.app.web_origins = vec!["https://a.example".into(), "https://b.example".into()];
        assert_eq!(
            line(&view, consent()).as_deref(),
            Some("a.example and b.example reach Marfa from your browser.")
        );

        view.app.web_origins = Vec::new();
        view.app.places = ["a", "b", "c", "d"]
            .map(|name| website(&format!("{name}.example")))
            .to_vec();
        let listed = without_code(&page_of(consent(), view.clone()));
        assert!(listed.contains(
            "Allowing it also lets it send you to these places:</p>\n<ul class=\"holders\">\n\
             <li>a.example</li>\n<li>b.example</li>\n<li>c.example</li>\n<li>d.example</li>\n</ul>"
        ));

        view.app.places = vec![website("a.example")];
        view.app.mark = verified_for("Cardigan", "a.example").mark;
        assert_eq!(line(&view, consent()), None);
    }

    #[test]
    fn the_page_names_each_vendor_the_app_would_reach() {
        let mut view = offer();
        let none = without_code(&page_of(Answering::Authorization("q".into()), view.clone()));
        assert!(!none.contains("keeps data under"));
        view.reach.vendors = vec!["app.acme".into(), "app.cardigan".into()];
        for answering in [
            Answering::Authorization("q".into()),
            Answering::Device("K7MP2XDV".into()),
        ] {
            let html = without_code(&page_of(answering, view.clone()));
            assert!(html.contains(
                "keeps data under app.acme and app.cardigan. \
                 Allowing it also lets it reach that data.</p>"
            ));
        }
    }

    #[test]
    fn the_page_names_who_holds_a_vendor_now_and_where_each_sends_the_owner_back() {
        let mut view = offer();
        view.reach.vendors = vec!["app.acme".into()];
        let none = without_code(&page_of(Answering::Device("K7MP2XDV".into()), view.clone()));
        assert!(!none.contains(words::HOLDERS_LINE));
        let holder = |name: &str, destinations: &[&str], command_line| HolderShown {
            client_id: name.to_string(),
            name: name.to_string(),
            destinations: destinations.iter().map(|one| (*one).to_string()).collect(),
            command_line,
        };
        view.reach.holders = vec![
            holder("Reader", &["reader.example"], false),
            holder("marfa on studio", &[], true),
            holder("Acme <b>", &[], false),
        ];
        let html = without_code(&page_of(Answering::Device("K7MP2XDV".into()), view));
        assert!(html.contains(words::HOLDERS_LINE));
        for line in [
            "<li><bdi>Reader</bdi> (reader.example)</li>",
            "<li><bdi>marfa on studio</bdi> (the command line)</li>",
            "</bdi> (a device)</li>",
        ] {
            assert!(html.contains(line), "{line}");
        }
        assert!(!html.contains("Acme <b>"));
    }

    #[test]
    fn a_page_with_nothing_to_choose_offers_no_choice_of_access() {
        let mut view = offer();
        let witness = without_code(&page_of(Answering::Authorization("q".into()), offer()));
        assert!(witness.contains("<summary class=\"btn\">Choose…</summary>"));
        view.asks_new = false;
        view.admin = None;
        view.confirm = false;
        let html = without_code(&page_of(Answering::Authorization("q".into()), view));
        assert!(!html.contains("<summary class=\"btn\">Choose…</summary>"));
        assert!(!html.contains("name=\"admin\""));
        assert!(!html.contains("Confirm it’s you"));
        assert!(!html.contains("15 minutes"));
    }

    #[test]
    fn the_page_may_post_its_own_form_and_runs_no_markup_of_an_app() {
        let page = page_of(Answering::Authorization("q".into()), offer());
        let policy = page.policy().to_str().unwrap();
        assert_eq!(directive(policy, "connect-src"), Some("'self'"));
        assert_eq!(directive(policy, "img-src"), Some("data:"));
        assert_eq!(directive(policy, "form-action"), None);
    }
}

#[test]
fn only_the_page_that_opens_an_item_refreshes_to_its_link() {
    let url = "marfa://a/b";
    let opening = notice(&Notice::opening_item(url)).unwrap();
    assert!(opening.html().contains(&format!(
        "<a class=\"btn primary\" href=\"{url}\">Open in Marfa</a>"
    )));
    assert!(opening.html().contains(&format!(
        "<meta http-equiv=\"refresh\" content=\"0;url={url}\">"
    )));
    for other in [Notice::not_an_item_link(), Notice::signed_out()] {
        assert!(!notice(&other).unwrap().html().contains("http-equiv"));
    }
    let hostile = notice(&Notice::opening_item("\"><img src=x>")).unwrap();
    assert!(!hostile.html().contains("<img"));
}

fn rust_files(folder: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn no_other_file_repeats_a_message_that_messages_rs_holds() {
    let http = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/http");
    let messages_path = http.join("pages/messages.rs");
    let source = std::fs::read_to_string(&messages_path).unwrap();
    let constants = source.split("pub fn").next().unwrap();
    let messages: Vec<&str> = constants
        .split('"')
        .skip(1)
        .step_by(2)
        .filter(|text| text.len() > 8)
        .collect();
    assert!(messages.len() >= 10, "the constants were not read");
    let repeats = |text: &str, message: &str| text.contains(&format!("\"{message}\""));
    // Witness: the check finds every message in the file that holds it.
    for message in &messages {
        assert!(
            repeats(&source, message),
            "{message:?} is not found where it is written"
        );
    }
    let mut files = Vec::new();
    rust_files(&http, &mut files);
    assert!(files.len() > 10, "the files were not found");
    // The preview and the tests write made-up pages and the words a script would show, as plain text.
    let test_only = |file: &std::path::Path| {
        file.file_name()
            .is_some_and(|name| name == "preview.rs" || name == "tests.rs")
    };
    for file in files
        .iter()
        .filter(|file| **file != messages_path && !test_only(file))
    {
        let text = std::fs::read_to_string(file).unwrap();
        for message in &messages {
            assert!(
                !repeats(&text, message),
                "{} repeats {message:?}: use the constant in messages.rs",
                file.display()
            );
        }
    }
}

#[test]
fn the_remove_words_and_each_menu_action_come_from_the_passkeys_page() {
    let page = owner_passkeys(&OwnerPasskeys {
        username: "mira".into(),
        rows: vec![OwnerPasskey {
            id: "a1".into(),
            name: "Phone".into(),
            added: "Oct 21, 2026".into(),
            last_used: None,
            made_for: None,
        }],
        changed: false,
        problem: None,
    })
    .unwrap();
    let html = without_code(&page);
    for words in [
        "data-more-label=\"More for {name}\"",
        "data-menu-action=\"rename-passkey\"",
        "data-menu-action=\"remove-passkey\"",
        "data-confirm-title=\"Remove {name}?\"",
        "data-confirm-lede=\"You can’t sign in with it again.\"",
        "data-confirm-password-lede=\"Enter your password to confirm it’s you.\"",
        "data-confirm-button=\"Remove\"",
    ] {
        assert!(html.contains(words), "the page lacks {words}");
    }
    for copy in [
        "You can’t sign in",
        "confirm it’s you",
        "More for ",
        "Remove ",
    ] {
        assert!(
            !SCRIPT.contains(copy),
            "the script holds the words {copy:?}"
        );
    }
}
