use clap::Args;
use serde_json::json;

use crate::access;
use crate::auth::{self, DeviceCode, Discovery};
use crate::cleartext;
use crate::credentials::{self, Kept};
use crate::error::CliError;
use crate::output::Printer;
use crate::remote::{Named, Remote};

/// Sign in to a server as an app, with a code the owner approves in the browser.
///
/// Under --json two records come out, one per line: the code and the page
/// to approve it on, as soon as they exist, then the outcome once the owner
/// has decided.
///
/// Where `folders autostart on` installed folder syncing, a sign-in that is
/// kept starts it again, so the folders it stopped for a sign-in that ended
/// are watched at once.
#[derive(Debug, Args)]
pub struct LoginArgs {
    /// The scopes to ask for. Defaults to everything an owner can hold that
    /// the server supports; the consent screen narrows it.
    #[arg(long, value_name = "SCOPE")]
    pub scope: Option<String>,
    /// Print the page to open rather than opening it.
    #[arg(long)]
    pub no_browser: bool,
    /// Print the token set instead of keeping it in the keychain, which this
    /// leaves unread and unchanged. The server must come from --url,
    /// MARFA_API_URL or a profile.
    #[arg(long)]
    pub print_token: bool,
    /// The client id an earlier sign-in registered, where no keychain
    /// remembers it; without one the binary registers again.
    #[arg(long, value_name = "ID")]
    pub client_id: Option<String>,
    /// The name this sign-in registers under, which is sent to the server and
    /// shown to its owner among their sign-ins. Defaults to `marfa on` and
    /// this machine's host name without its domain. Giving it registers the
    /// binary again.
    #[arg(long, value_name = "NAME", conflicts_with = "client_id")]
    pub name: Option<String>,
    /// Ask the owner to sign in again in the browser before approving, so
    /// the sign-in counts as recent for fifteen minutes: restoring an archive
    /// or a backup, moving the sign-in address, changing where backups and
    /// files are kept, changing `allow_private_addresses`, adding or
    /// relinking a connector host, and installing a newer version of a plugin
    /// that changes its connector's code or sign-in ask for one.
    #[arg(long)]
    pub fresh_sign_in: bool,
}

pub fn run(
    args: LoginArgs,
    named: &Named,
    out: &Printer,
    resume: &dyn Fn(&str),
) -> Result<(), CliError> {
    // The token set goes to stdout and nothing is kept, so the keychain has
    // no part in a sign-in that prints it: not for the server, the client id
    // or the credential it would replace.
    if args.print_token {
        credentials::turn_off();
    } else if credentials::is_off() {
        return Err(credentials::refusal(
            "pass --print-token to receive the token set on stdout instead",
        ));
    }
    let url = Remote::url_named(named)?;
    cleartext::guard(&url);
    let remote = Remote::public_at(&url)?;
    let origin = remote.origin().to_string();
    // A lock no command may use would leave an approved token nowhere to go.
    auth::with_credential_lock(&origin, || Ok(()))?;
    let discovery = auth::discover(&remote)?;

    // A replaced sign-in is left to expire, not revoked: revoking its
    // refresh token would end the grant behind it, the new set included. A
    // keychain that cannot be read is refused before the person approves a
    // token with nowhere to go.
    match credentials::read(&origin) {
        Ok(Some(Kept::Key { .. })) => {
            return Err(CliError::Invalid(format!(
                "a key is kept for {origin}; `marfa keys forget` removes it before a sign-in replaces it"
            )));
        }
        Ok(_) => {}
        Err(CliError::NoKeychain(reason)) => {
            return Err(CliError::NoKeychain(format!(
                "{reason}; pass --print-token to receive the token set on stdout instead"
            )));
        }
        Err(error) => return Err(error),
    }
    let held = match (&args.client_id, &args.name) {
        (Some(id), _) => Some(id.clone()),
        // A name belongs to a registration, so a new one is made for it.
        (None, Some(_)) => None,
        (None, None) => match credentials::client_id(&origin) {
            Ok(id) => id,
            Err(CliError::NoKeychain(_)) => None,
            Err(error) => return Err(error),
        },
    };
    let scope = match &args.scope {
        Some(scope) => scope.clone(),
        None => auth::default_scope(&discovery)?,
    };
    let (client_id, code) = match held {
        Some(client_id) => {
            match auth::device_code(&discovery, &client_id, &scope, args.fresh_sign_in) {
                Ok(code) => (client_id, code),
                Err(CliError::Refused { code, .. }) if code == "invalid_client" => {
                    register_and_ask(&discovery, &origin, &scope, &args)?
                }
                Err(error) => return Err(error),
            }
        }
        None => register_and_ask(&discovery, &origin, &scope, &args)?,
    };

    auth::pages_on_issuer(&discovery, &code)?;
    let page = code
        .verification_uri_complete
        .clone()
        .unwrap_or_else(|| code.verification_uri.clone());
    let stream = if args.print_token && !out.json {
        crate::style::Stream::Err
    } else {
        crate::style::Stream::Out
    };
    let sentence = approval_sentence(&page, &code.user_code, stream);
    if args.print_token && !out.json {
        // The token set is the one document on stdout.
        crate::errln!("{sentence}");
    } else {
        out.record(
            &json!({
                "user_code": code.user_code,
                "verification_uri": code.verification_uri,
                "verification_uri_complete": code.verification_uri_complete,
                "expires_in": code.expires_in,
                "scope": scope,
            }),
            |_| sentence.clone(),
        )?;
    }
    if !args.no_browser {
        open_browser(&page);
    }

    let token = auth::wait_for_decision(&discovery, &client_id, &code)?;
    let kept = auth::kept(&token, &client_id, &discovery);
    if args.print_token {
        return print_set(&token, &client_id, out);
    }
    let signed_in = || {
        credentials::keep(&origin, &kept)?;
        credentials::make_current(&origin)
    };
    match auth::with_credential_lock(&origin, signed_in) {
        Ok(()) => {
            let recorded = out.record(
                &json!({ "server": origin, "scope": token.scope, "kept": "keychain" }),
                |_| signed_in_text(&origin, token.scope.as_deref()),
            );
            resume(&origin);
            recorded
        }
        // The person has approved, so the set is printed rather than lost.
        Err(CliError::NoKeychain(reason)) => {
            crate::errln!(
                "marfa: the keychain did not take the token ({reason}); it is printed instead"
            );
            print_set(&token, &client_id, out)
        }
        Err(error) => Err(error),
    }
}

fn signed_in_text(origin: &str, scope: Option<&str>) -> String {
    let line = format!(
        "signed in to {origin}; the token is in the keychain, and a bare command now talks to this server"
    );
    match scope {
        Some(scope) => access::indented(&line, &access::lines_for_scope(scope)),
        None => line,
    }
}

/// The code is written as the pages write it, in two groups of four; the address keeps it as the server issued it, which the page accepts in either form.
fn approval_sentence(page: &str, user_code: &str, stream: crate::style::Stream) -> String {
    let code: String = user_code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .take(8)
        .collect();
    let shown = if code.len() > 4 {
        format!("{}-{}", &code[..4], &code[4..])
    } else {
        code
    };
    let shown = crate::style::bold(stream, &shown);
    format!(
        "Open {} and enter the code {shown}\nWaiting for the approval...",
        crate::output::printable(page)
    )
}

fn print_set(token: &auth::TokenSet, client_id: &str, out: &Printer) -> Result<(), CliError> {
    let set = json!({
        "access_token": token.access_token,
        "refresh_token": token.refresh_token,
        "expires_in": token.expires_in,
        "scope": token.scope,
        "client_id": client_id,
    });
    out.record(&set, |set| {
        serde_json::to_string_pretty(&set).unwrap_or_default()
    })
}

fn register_and_ask(
    discovery: &Discovery,
    origin: &str,
    scope: &str,
    args: &LoginArgs,
) -> Result<(String, DeviceCode), CliError> {
    let client_id = auth::register(discovery, args.name.as_deref())?;
    if !credentials::is_off() {
        match credentials::keep_client_id(origin, &client_id) {
            Ok(()) | Err(CliError::NoKeychain(_)) => {}
            Err(error) => return Err(error),
        }
    }
    let code = auth::device_code(discovery, &client_id, scope, args.fresh_sign_in)?;
    Ok((client_id, code))
}

pub(crate) fn open_browser(page: &str) {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(opener)
        .arg(page)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::door::{Answer, Door};

    fn discovery(origin: &str) -> String {
        json!({
            "issuer": origin,
            "token_endpoint": format!("{origin}/oauth/token"),
            "device_authorization_endpoint": format!("{origin}/oauth/device-authorization"),
            "registration_endpoint": format!("{origin}/oauth/register"),
            "revocation_endpoint": format!("{origin}/oauth/revoke"),
            "scopes_supported": ["offline_access", "*:read", "keys.mint"]
        })
        .to_string()
    }

    fn device_code(page_origin: &str) -> String {
        json!({
            "device_code": "dc",
            "user_code": "ABCD1234",
            "verification_uri": format!("{page_origin}/auth/device"),
            "verification_uri_complete": format!("{page_origin}/auth/device?user_code=ABCD1234"),
            "expires_in": 600,
            "interval": 1
        })
        .to_string()
    }

    fn args(print_token: bool) -> LoginArgs {
        LoginArgs {
            scope: None,
            no_browser: true,
            print_token,
            client_id: Some("client".into()),
            name: None,
            fresh_sign_in: false,
        }
    }

    fn device_form(fresh_sign_in: bool) -> String {
        let door = Door::open_at(|origin| {
            vec![
                Answer::json("200 OK", &discovery(origin)),
                Answer::json("200 OK", &device_code(origin)),
                Answer::json(
                    "200 OK",
                    r#"{"access_token":"marfa_at_1","refresh_token":"marfa_rt_1","expires_in":3600,"token_type":"Bearer","scope":"*:read"}"#,
                ),
            ]
        });
        let origin = crate::remote::Remote::public_at(&door.url)
            .unwrap()
            .origin()
            .to_string();
        let _keychain = credentials::hold(&origin);
        let named = Named {
            url: Some(door.url.clone()),
            key: None,
            profile: None,
        };
        let asked = LoginArgs {
            fresh_sign_in,
            ..args(true)
        };
        run(asked, &named, &Printer { json: true }, &|_| {}).unwrap();
        let sent = door.received();
        assert_eq!(sent[1].path(), "/oauth/device-authorization");
        sent[1].body.clone()
    }

    #[test]
    fn a_fresh_sign_in_asks_for_max_age_0_and_a_plain_one_asks_for_none() {
        assert!(device_form(true).contains("max_age=0"));
        assert!(!device_form(false).contains("max_age"));
    }

    #[test]
    fn a_given_name_registers_again_under_it() {
        let door = Door::open_at(|origin| {
            vec![
                Answer::json("200 OK", &discovery(origin)),
                Answer::json("201 Created", r#"{"client_id":"fresh"}"#),
                Answer::json("200 OK", &device_code(origin)),
                Answer::json(
                    "200 OK",
                    r#"{"access_token":"marfa_at_1","refresh_token":"marfa_rt_1","expires_in":3600,"token_type":"Bearer","scope":"*:read"}"#,
                ),
            ]
        });
        let origin = crate::remote::Remote::public_at(&door.url)
            .unwrap()
            .origin()
            .to_string();
        let _keychain = credentials::hold(&origin);
        let named = Named {
            url: Some(door.url.clone()),
            key: None,
            profile: None,
        };
        let given = LoginArgs {
            client_id: None,
            name: Some("Marfa app on the studio laptop".into()),
            ..args(true)
        };
        run(given, &named, &Printer { json: true }, &|_| {}).unwrap();
        let sent = door.received();
        assert_eq!(sent[1].path(), "/oauth/register");
        let body: serde_json::Value = serde_json::from_str(&sent[1].body).unwrap();
        assert_eq!(body["client_name"], "Marfa app on the studio laptop");
        assert!(sent[2].body.contains("client_id=fresh"), "{}", sent[2].body);
    }

    #[test]
    fn the_code_is_told_in_two_groups_of_four_and_the_address_keeps_the_issued_code() {
        let page = "https://marfa.example/auth/device?user_code=SG35FYDE";
        assert_eq!(
            approval_sentence(page, "SG35FYDE", crate::style::Stream::Out),
            "Open https://marfa.example/auth/device?user_code=SG35FYDE and enter the code SG35-FYDE\nWaiting for the approval..."
        );
        assert!(
            approval_sentence(page, "sg35fyde", crate::style::Stream::Out)
                .contains("the code SG35-FYDE\n")
        );
        assert!(
            approval_sentence(page, "SG35-FYDE", crate::style::Stream::Out)
                .contains("the code SG35-FYDE\n")
        );
    }

    #[test]
    fn a_sign_in_ends_by_saying_what_the_app_was_given() {
        assert_eq!(
            signed_in_text(
                "https://marfa.example",
                Some("offline_access core.note:write keys.mint")
            ),
            "signed in to https://marfa.example; the token is in the keychain, and a bare command now talks to this server\n  core.note  Read and Edit\n  Powers: Make keys"
        );
        assert_eq!(
            signed_in_text("https://marfa.example", None),
            "signed in to https://marfa.example; the token is in the keychain, and a bare command now talks to this server"
        );
    }

    #[test]
    fn a_name_cannot_be_given_with_a_client_id() {
        use clap::Parser;
        assert!(
            crate::Cli::try_parse_from(["marfa", "login", "--client-id", "c", "--name", "n"])
                .is_err()
        );
        assert!(crate::Cli::try_parse_from(["marfa", "login", "--name", "-dash-"]).is_err());
        assert!(crate::Cli::try_parse_from(["marfa", "login", "--name=-dash-"]).is_ok());
    }

    #[test]
    fn a_sign_in_reads_discovery_asks_for_a_code_and_polls_for_the_token() {
        let door = Door::open_at(|origin| {
            vec![
                Answer::json("200 OK", &discovery(origin)),
                Answer::json("200 OK", &device_code(origin)),
                Answer::json(
                    "200 OK",
                    r#"{"access_token":"marfa_at_1","refresh_token":"marfa_rt_1","expires_in":3600,"token_type":"Bearer","scope":"*:read"}"#,
                ),
            ]
        });
        let named = Named {
            url: Some(door.url.clone()),
            key: None,
            profile: None,
        };
        run(args(true), &named, &Printer { json: true }, &|_| {}).unwrap();
        let sent = door.received();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0].path(), "/.well-known/oauth-authorization-server");
        assert_eq!(sent[1].path(), "/oauth/device-authorization");
        assert!(
            sent[1].body.contains("client_id=client"),
            "{}",
            sent[1].body
        );
        assert!(
            sent[1]
                .body
                .contains("scope=offline_access+*%3Aread+keys.mint"),
            "{}",
            sent[1].body
        );
        assert_eq!(sent[2].path(), "/oauth/token");
        assert!(sent[2].body.contains("device_code=dc"), "{}", sent[2].body);
    }

    #[test]
    fn a_page_off_the_issuer_is_refused_before_the_poll() {
        let door = Door::open_at(|origin| {
            vec![
                Answer::json("200 OK", &discovery(origin)),
                Answer::json("200 OK", &device_code("https://elsewhere.invalid")),
            ]
        });
        let named = Named {
            url: Some(door.url.clone()),
            key: None,
            profile: None,
        };
        let outcome = run(args(true), &named, &Printer { json: true }, &|_| {});
        assert!(
            matches!(&outcome, Err(CliError::Invalid(message)) if message.contains("off the issuer")),
            "{outcome:?}"
        );
        assert_eq!(door.received().len(), 2);
    }

    #[test]
    fn a_kept_key_is_not_replaced_by_a_sign_in() {
        let door = Door::open_at(|origin| vec![Answer::json("200 OK", &discovery(origin))]);
        let origin = crate::remote::Remote::public_at(&door.url)
            .unwrap()
            .origin()
            .to_string();
        let _keychain = credentials::hold(&origin);
        credentials::keep(
            &origin,
            &Kept::Key {
                key: "marfa_k1_kept".into(),
            },
        )
        .unwrap();
        let named = Named {
            url: Some(door.url.clone()),
            key: None,
            profile: None,
        };
        let outcome = run(args(false), &named, &Printer { json: true }, &|_| {});
        assert!(
            matches!(&outcome, Err(CliError::Invalid(message)) if message.contains("a key is kept")),
            "{outcome:?}"
        );
        assert_eq!(door.received().len(), 1);
    }

    fn full_sign_in(origin: &str) -> Vec<Answer> {
        vec![
            Answer::json("200 OK", &discovery(origin)),
            Answer::json("201 Created", r#"{"client_id":"fresh"}"#),
            Answer::json("200 OK", &device_code(origin)),
            Answer::json(
                "200 OK",
                r#"{"access_token":"marfa_at_1","refresh_token":"marfa_rt_1","expires_in":3600,"token_type":"Bearer","scope":"*:read"}"#,
            ),
        ]
    }

    #[test]
    fn printing_the_token_set_never_reaches_the_keychain() {
        let door = Door::open_at(full_sign_in);
        let origin = crate::remote::Remote::public_at(&door.url)
            .unwrap()
            .origin()
            .to_string();
        let _keychain = credentials::hold(&origin);
        // A key kept for the server would stop a sign-in that kept its token,
        // and a registration kept for it would be used in place of a new one.
        credentials::keep(
            &origin,
            &Kept::Key {
                key: "marfa_k1_kept".into(),
            },
        )
        .unwrap();
        let named = Named {
            url: Some(door.url.clone()),
            key: None,
            profile: None,
        };
        let given = LoginArgs {
            client_id: None,
            ..args(true)
        };
        run(given, &named, &Printer { json: true }, &|_| {}).unwrap();
        // Every call to the keychain fails this test while it is off, so the
        // sign-in reaching its end is the proof; this checks what was left,
        // with the registration kept by the test below as its witness.
        let sent = door.received();
        assert_eq!(sent[1].path(), "/oauth/register");
        credentials::turn_on();
        assert!(matches!(
            credentials::read(&origin).unwrap(),
            Some(Kept::Key { .. })
        ));
        assert_eq!(credentials::client_id(&origin).unwrap(), None);
    }

    #[test]
    fn a_sign_in_that_keeps_its_token_keeps_the_registration_too() {
        let door = Door::open_at(full_sign_in);
        let origin = crate::remote::Remote::public_at(&door.url)
            .unwrap()
            .origin()
            .to_string();
        let _keychain = credentials::hold(&origin);
        let named = Named {
            url: Some(door.url.clone()),
            key: None,
            profile: None,
        };
        let given = LoginArgs {
            client_id: None,
            ..args(false)
        };
        let resumed = std::cell::RefCell::new(Vec::new());
        run(given, &named, &Printer { json: true }, &|origin| {
            resumed.borrow_mut().push(origin.to_string());
        })
        .unwrap();
        assert_eq!(resumed.borrow().as_slice(), std::slice::from_ref(&origin));
        door.received();
        assert_eq!(
            credentials::client_id(&origin).unwrap().as_deref(),
            Some("fresh")
        );
        assert!(credentials::read(&origin).unwrap().is_some());
    }

    #[test]
    fn a_sign_in_that_would_be_kept_is_refused_while_the_keychain_is_off() {
        credentials::turn_off();
        let door = Door::open(Vec::new());
        let named = Named {
            url: Some(door.url.clone()),
            key: None,
            profile: None,
        };
        let outcome = run(args(false), &named, &Printer { json: true }, &|_| {});
        assert!(
            matches!(&outcome, Err(CliError::Usage(message)) if message.contains("--print-token")),
            "{outcome:?}"
        );
        assert!(door.received().is_empty(), "the server was asked");
    }
}
