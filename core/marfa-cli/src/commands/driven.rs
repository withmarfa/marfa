//! Tests that run every command in the binary, in this process, against a
//! server that answers one way: what each does when the server redirects, and
//! what each sends, held to `openapi.json`.
//!
//! Nothing here lists a command's arguments. The parser says which are
//! missing and which values it refuses, and the walk gives each the first
//! value it takes, so a command added to the tree is driven without being
//! named.

use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{Command, CommandFactory, Parser};
use serde_json::Value;

use crate::door::{Received, read_request};

const GUESSES: [&str; 4] = ["x", "1", "{}", "2026-01-01T00:00:00Z"];

/// A server on a local port that answers every request the one way it was
/// told to, and keeps what it was asked.
struct Server {
    url: String,
    asked: Arc<Mutex<Vec<Received>>>,
}

impl Server {
    fn answering(
        status: &'static str,
        extra: &'static str,
        body: &'static str,
        root_open: bool,
    ) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked: Arc<Mutex<Vec<Received>>> = Arc::default();
        let kept = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let kept = Arc::clone(&kept);
                std::thread::spawn(move || {
                    // The body too: an answer written over an unread one is a
                    // reset the caller sees instead of the answer.
                    let received = read_request(&mut stream);
                    // A write that mints is sent after the root names the
                    // contract, so the root is answered as a server answers it.
                    let (status, extra, body) = if root_open && received.path() == "/" {
                        ("200 OK", "", r#"{"name":"marfa"}"#)
                    } else {
                        (status, extra, body)
                    };
                    kept.lock().unwrap().push(received);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}{}: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        marfa_core::http::CONTRACT_HEADER,
                        marfa_core::contract::CONTRACT_VERSION,
                        body.len(),
                    );
                });
            }
        });
        Server { url, asked }
    }

    fn take(&self) -> Vec<Received> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

/// A flag of a command, with the values it takes where the parser
/// names them.
struct Flag {
    spelling: String,
    values: Vec<String>,
}

/// A command the tree holds at its leaves: the words that name it, and what
/// it takes.
struct Leaf {
    words: Vec<String>,
    flags: Vec<Flag>,
}

impl Leaf {
    fn variants(&self) -> Vec<(Vec<String>, bool)> {
        // Each flag alone, with each value the parser names, or, where
        // it takes any text, with the first of these the command accepts.
        const TEXTS: [&str; 6] = ["x", "{}", "x=x", "name=read", "1", "2026-01-01T00:00:00Z"];
        let mut variants: Vec<(Vec<String>, bool)> = vec![(Vec::new(), false)];
        for flag in &self.flags {
            if flag.values.is_empty() && !flag.spelling.contains('<') {
                variants.push((vec![flag.spelling.clone()], false));
            }
            for value in &flag.values {
                variants.push((vec![flag.spelling.clone(), value.clone()], true));
            }
            if flag.values.is_empty() && flag.spelling.contains('<') {
                for text in TEXTS {
                    variants.push((vec![flag.spelling.clone(), text.into()], false));
                }
            }
        }
        variants
    }
}

fn leaves(command: &Command, words: &mut Vec<String>, found: &mut Vec<Leaf>) {
    let subcommands: Vec<&Command> = command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
        .collect();
    if subcommands.is_empty() {
        let flags = command
            .get_arguments()
            .filter(|argument| {
                !argument.is_global_set()
                    && !argument.is_positional()
                    && argument.get_long().is_some()
                    && !matches!(argument.get_id().as_str(), "help" | "version")
            })
            .map(|argument| {
                let long = argument.get_long().unwrap();
                Flag {
                    spelling: if argument.get_action().takes_values() {
                        format!("--{long} <VALUE>")
                    } else {
                        format!("--{long}")
                    },
                    values: argument
                        .get_possible_values()
                        .iter()
                        .map(|value| value.get_name().to_string())
                        .collect(),
                }
            })
            .collect();
        found.push(Leaf {
            words: words.clone(),
            flags,
        });
        return;
    }
    for sub in subcommands {
        words.push(sub.get_name().to_string());
        leaves(sub, words, found);
        words.pop();
    }
}

fn every_leaf() -> Vec<Leaf> {
    let tree = crate::Cli::command();
    let mut found = Vec::new();
    leaves(&tree, &mut Vec::new(), &mut found);
    found
}

/// These operations have no public HTTP transport to redirect.
fn socket_only(words: &[String]) -> bool {
    words == ["setup", "status"]
        || words == ["setup", "code"]
        || words == ["setup", "open"]
        || words == ["owner", "recover"]
}

/// Where a command has no use: what is not a request to the server, what
/// writes this machine's own state, or needs a person at a terminal. Each
/// says why.
fn skipped(words: &[String]) -> bool {
    let first = words.first().map(String::as_str);
    // A working copy is the core's, and its requests are the core's own, held
    // by the fixtures in `device/`.
    first == Some("device")
        || first == Some("operations")
        // Reads the docs site, never a server.
        || first == Some("docs")
        // Runs Docker on this machine, never a request to a server; the
        // fixtures in `tests/server.rs` hold it.
        || first == Some("server")
        // Prints a definition from its arguments, or judges a folder of them, and sends nothing.
        || words == ["types", "scaffold"]
        || words == ["types", "check"]
        || matches!(words, [plugins, verb] if plugins == "plugins" && matches!(verb.as_str(), "check" | "bundle" | "index"))
        // Remote settings and health commands need no local folder. Other
        // folder commands use a working copy, driven by the device fixtures.
        || (first == Some("folders")
            && !matches!(words.get(1).map(String::as_str), Some("create" | "update" | "revoke" | "health" | "inventory" | "directories")))
        // A browser and the keychain.
        || matches!(first, Some("login" | "logout"))
        // Private transport is exercised independently of this HTTP walk.
        || socket_only(words)
        // Secret input needs a child process with its own stdin, driven below.
        || words == ["setup", "claim"]
        || words == ["owner", "password"]
        // Removes this machine's stored key and sends nothing.
        || words == ["keys", "forget"]
}

/// What a command is given beyond what the parser requires, because it
/// would otherwise read it from a terminal.
/// A command line the parser takes, for `words` with `extra` given beyond what
/// it requires: each argument the parser says is missing or refuses given the
/// first value it takes.
fn command_line(
    url: &str,
    words: &[String],
    extra: &[(String, Option<String>)],
    file: &Path,
) -> Result<Vec<String>, String> {
    let mut given: Vec<(String, usize, Option<String>)> = extra
        .iter()
        .map(|(spelling, chosen)| (spelling.clone(), 0, chosen.clone()))
        .collect();
    let line = |given: &[(String, usize, Option<String>)]| -> Vec<String> {
        let mut line: Vec<String> = ["marfa", "--json", "--url", url, "--key", "marfa_k1_x"]
            .map(String::from)
            .into();
        line.extend(words.iter().cloned());
        for (spelling, guess, chosen) in given {
            let name = spelling
                .trim_matches(|c| "<>-".contains(c))
                .to_ascii_lowercase();
            let value = match chosen {
                Some(chosen) => chosen.clone(),
                None if name.contains("file") || name.contains("path") => {
                    file.display().to_string()
                }
                // A flag that takes JSON is told so by its name: the parser takes
                // any text and the command refuses what is not JSON.
                None if *guess == 0
                    && ["json", "patch", "properties", "body"]
                        .iter()
                        .any(|word| name.contains(word)) =>
                {
                    "{}".to_string()
                }
                None => GUESSES[*guess].to_string(),
            };
            if spelling.starts_with("--") {
                line.push(spelling.split(' ').next().unwrap().to_string());
                if spelling.contains('<') {
                    line.push(value);
                }
            } else {
                line.push(value);
            }
        }
        line
    };
    for _ in 0..40 {
        let attempt = line(&given);
        let error = match crate::Cli::try_parse_from(&attempt) {
            Ok(_) => return Ok(attempt),
            Err(error) => error,
        };
        let named = |kind| match error.get(kind) {
            Some(ContextValue::Strings(names)) => names.clone(),
            Some(ContextValue::String(name)) => vec![name.clone()],
            _ => Vec::new(),
        };
        match error.kind() {
            ErrorKind::MissingRequiredArgument => {
                for name in named(ContextKind::InvalidArg) {
                    let name = if name.starts_with("<--") {
                        name.split('|')
                            .next()
                            .unwrap()
                            .trim_start_matches('<')
                            .to_string()
                    } else {
                        name
                    };
                    given.push((name, 0, None));
                }
            }
            ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
                let refused = named(ContextKind::InvalidArg);
                let Some(entry) = refused
                    .first()
                    .and_then(|refused| given.iter_mut().find(|(name, ..)| name == refused))
                else {
                    return Err(error.to_string());
                };
                // A closed set names its values, and the first is taken.
                if let Some(valid) = named(ContextKind::ValidValue).first() {
                    entry.2 = Some(valid.clone());
                } else {
                    entry.1 += 1;
                    if entry.1 >= GUESSES.len() {
                        return Err(error.to_string());
                    }
                }
            }
            _ => return Err(error.to_string()),
        }
    }
    Err("the arguments never settled".to_string())
}

/// A directory for the files the commands read.
fn fixture(label: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("marfa-driven-{label}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("bytes.bin");
    (dir, file)
}

/// What a command that takes its body from a file is given in it: the body
/// it can read and send.
fn file_body(words: &[String]) -> &'static str {
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["items", "bulk"] => r#"{"items":[]}"#,
        ["edges", "bulk"] => r#"{"edges":[]}"#,
        ["rows", "write"] => r#"{"operations":[]}"#,
        ["rows" | "items", "import"] => "Name\nx\n",
        ["connectors", "agreements", "write"] => r#"{"clear":[]}"#,
        ["types", "register"] | ["types", "normalize"] | ["edge-types", "register"] => {
            r#"{"id":"user.x"}"#
        }
        ["plugins", "mapping", "set"] => r#"{"version":0,"kinds":{}}"#,
        ["plugins", "install"] => {
            r#"{"format":1,"name":"x","title":"X","description":"X.","mark":"lucide:ticket","maker":"X","marfa":"0.0.1","version":"1.0.0","types":[],"edge_types":[]}"#
        }
        _ => "{}",
    }
}

/// What a command is given that the walk's guesses would get wrong: a name the
/// server's document must know.
fn given(words: &[String]) -> Vec<(String, Option<String>)> {
    match words.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["config", "unset"] => vec![("<NAME>".into(), Some("version_recent_days".into()))],
        // A host named by its ID is sent at once; a name is looked up first.
        ["hosts", "get" | "link" | "remove"] => vec![(
            "<HOST>".into(),
            Some("0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b".into()),
        )],
        // An item id that is not a lowercase UUIDv7 is refused before any request.
        ["items", "link"] => vec![(
            "<ID>".into(),
            Some("01a1011e-87bd-7ab7-bbab-538453d75381".into()),
        )],
        // An import reads the file by its extension, and the walk's file has none.
        ["rows", "import"] => vec![
            ("--format <FORMAT>".into(), Some("csv".into())),
            (
                "<ITEM>".into(),
                Some("01a1011e-87bd-7ab7-bbab-538453d75381".into()),
            ),
            ("<TABLE>".into(), Some("table".into())),
            ("<FILE>".into(), None),
        ],
        ["items", "import"] => vec![("--format <FORMAT>".into(), Some("csv".into()))],
        // A secret is otherwise read from standard input.
        ["plugins", "secret"] => vec![("--clear".into(), None)],
        _ => Vec::new(),
    }
}

#[test]
fn every_command_refuses_a_redirect_the_same_way() {
    use crate::error::CliError;
    let server = Server::answering(
        "302 Found",
        "Location: https://elsewhere.example/\r\n",
        "",
        false,
    );
    let (dir, file) = fixture("redirects");
    let mut driven = 0;
    let mut elsewhere = Vec::new();
    for leaf in every_leaf() {
        if skipped(&leaf.words) {
            continue;
        }
        let name = leaf.words.join(" ");
        std::fs::write(&file, file_body(&leaf.words)).unwrap();
        let argv = match command_line(&server.url, &leaf.words, &given(&leaf.words), &file) {
            Ok(argv) => argv,
            Err(error) => {
                elsewhere.push(format!(
                    "`marfa {name}`: no command line the parser takes: {error}"
                ));
                continue;
            }
        };
        let cli = crate::Cli::try_parse_from(&argv).unwrap();
        match crate::run(cli) {
            Err(CliError::Redirected {
                status: 302,
                location,
                ..
            }) => {
                assert_eq!(location.as_deref(), Some("https://elsewhere.example/"));
                driven += 1;
            }
            other => elsewhere.push(format!("`marfa {name}` answered {:?}", other.map(|_| ()))),
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(elsewhere.is_empty(), "{}", elsewhere.join("\n"));
    assert!(
        driven > 60,
        "only {driven} commands were driven, which is too few to be every command"
    );
}

#[test]
fn socket_only_commands_require_a_socket_without_sending_http() {
    let server = Server::answering(
        "302 Found",
        "Location: https://elsewhere.example/\r\n",
        "",
        false,
    );
    let (dir, file) = fixture("socket-only");
    let commands: Vec<_> = every_leaf()
        .into_iter()
        .filter(|leaf| socket_only(&leaf.words))
        .collect();
    assert_eq!(
        commands
            .iter()
            .map(|leaf| leaf.words.join(" "))
            .collect::<Vec<_>>(),
        ["setup status", "setup code", "setup open", "owner recover",]
    );
    for leaf in commands {
        let argv = command_line(&server.url, &leaf.words, &[], &file).unwrap();
        let result = crate::run(crate::Cli::try_parse_from(argv).unwrap());
        assert!(
            matches!(result, Err(crate::error::CliError::Usage(ref message)) if message.contains("requires --socket PATH"))
        );
    }
    assert!(server.take().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn remote_claim_stdin_child() {
    let Ok(url) = std::env::var("MARFA_TEST_REDIRECT_CLAIM_URL") else {
        return;
    };
    let cli = crate::Cli::try_parse_from([
        "marfa", "--json", "--url", &url, "setup", "claim", "--stdin",
    ])
    .unwrap();
    match crate::run(cli) {
        Err(crate::error::CliError::Redirected {
            status: 302,
            location,
            ..
        }) => assert_eq!(location.as_deref(), Some("https://elsewhere.example/")),
        other => panic!("remote setup claim answered {:?}", other.map(|_| ())),
    }
}

#[test]
fn remote_setup_claim_refuses_a_redirect_and_sends_the_documented_body() {
    use std::process::{Command, Stdio};
    let server = Server::answering(
        "302 Found",
        "Location: https://elsewhere.example/\r\n",
        "",
        false,
    );
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "commands::driven::remote_claim_stdin_child",
            "--nocapture",
        ])
        .env_remove("MARFA_API_KEY")
        .env_remove("MARFA_API_URL")
        .env_remove("MARFA_NO_KEYCHAIN")
        .env("MARFA_TEST_REDIRECT_CLAIM_URL", &server.url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let body = serde_json::json!({"username":"owner", "password":"test-claim-password", "code":"TEST-SETUP-CODE"});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(body.to_string().as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let requests = server.take();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method(), "POST");
    assert_eq!(requests[0].path(), "/owner");
    assert_eq!(requests[0].header("authorization"), None);
    assert_eq!(
        serde_json::from_str::<Value>(&requests[0].body).unwrap(),
        body
    );
    assert!(
        Document::read()
            .held(&requests[0], true)
            .unwrap()
            .starts_with("createOwner (")
    );
}

#[test]
fn owner_password_stdin_child() {
    let Ok(url) = std::env::var("MARFA_TEST_OWNER_PASSWORD_URL") else {
        return;
    };
    let cli = crate::Cli::try_parse_from([
        "marfa",
        "--json",
        "--url",
        &url,
        "--key",
        "marfa_k1_x",
        "owner",
        "password",
        "--stdin",
    ])
    .unwrap();
    crate::run(cli).unwrap();
}

#[test]
fn owner_password_checks_the_credential_first_and_sends_both_passwords_once() {
    use std::process::{Command, Stdio};
    let server = Server::answering("200 OK", "", r#"{"ok":true}"#, false);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "commands::driven::owner_password_stdin_child",
            "--nocapture",
        ])
        .env_remove("MARFA_API_KEY")
        .env_remove("MARFA_API_URL")
        .env_remove("MARFA_NO_KEYCHAIN")
        .env("MARFA_TEST_OWNER_PASSWORD_URL", &server.url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let body = serde_json::json!({"current_password":"the old passphrase", "new_password":"the new passphrase"});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(body.to_string().as_bytes())
        .unwrap();
    let result = child.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let requests = server.take();
    let asked: Vec<_> = requests
        .iter()
        .map(|request| format!("{} {}", request.method(), request.path()))
        .collect();
    assert_eq!(asked, ["GET /owner/passkeys", "PUT /owner/password"]);
    let put = &requests[1];
    assert_eq!(put.header("authorization"), Some("Bearer marfa_k1_x"));
    assert_eq!(serde_json::from_str::<Value>(&put.body).unwrap(), body);
    assert!(
        Document::read()
            .held(put, true)
            .unwrap()
            .starts_with("replaceOwnerPassword (")
    );
    let printed = String::from_utf8_lossy(&result.stdout);
    assert!(!printed.contains("passphrase"), "{printed}");
}

/// The document the server publishes, read as the commands are held to it.
pub(super) struct Document(Value);

impl Document {
    pub(super) fn read() -> Document {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../openapi.json");
        Document(
            serde_json::from_str(
                &std::fs::read_to_string(&path)
                    .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display())),
            )
            .unwrap(),
        )
    }

    /// The operation a request is for: the template with the most fixed
    /// segments that the path fits, so `/items/stats` is not `/items/{id}`.
    fn operation(&self, method: &str, path: &str) -> Option<(&str, &Value)> {
        let method = method.to_ascii_lowercase();
        let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
        let mut best: Option<(usize, &str, &Value)> = None;
        for (template, methods) in self.0["paths"].as_object().unwrap() {
            let Some(operation) = methods.get(&method) else {
                continue;
            };
            let fixed: Vec<&str> = template.trim_matches('/').split('/').collect();
            if fixed.len() != segments.len()
                || !fixed
                    .iter()
                    .zip(&segments)
                    .all(|(want, got)| (want.starts_with('{') && !got.is_empty()) || want == got)
            {
                continue;
            }
            let literal = fixed.iter().filter(|word| !word.starts_with('{')).count();
            if best.is_none_or(|(held, ..)| literal > held) {
                best = Some((literal, template, operation));
            }
        }
        best.map(|(_, template, operation)| (template, operation))
    }

    /// A schema with its references followed.
    fn resolved<'a>(&'a self, schema: &'a Value) -> &'a Value {
        let mut schema = schema;
        while let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
            schema = reference
                .strip_prefix("#/")
                .unwrap()
                .split('/')
                .fold(&self.0, |at, key| &at[key]);
        }
        schema
    }

    /// Whether `schema`, or a branch of its `allOf`, declares the property.
    fn declares(&self, schema: &Value, key: &str) -> bool {
        let schema = self.resolved(schema);
        schema
            .get("properties")
            .and_then(|properties| properties.get(key))
            .is_some()
            || schema
                .get("allOf")
                .and_then(Value::as_array)
                .is_some_and(|branches| branches.iter().any(|branch| self.declares(branch, key)))
    }

    /// What is wrong with `value` against `schema`: a key the schema does not
    /// declare, or a value outside an enum. Where a schema leaves a part of
    /// the value open, as `additionalProperties: {}` does, the part is not read.
    fn mismatches(&self, schema: &Value, value: &Value, at: &str, found: &mut Vec<String>) {
        let schema = self.resolved(schema);
        for combined in ["oneOf", "anyOf"] {
            if let Some(branches) = schema.get(combined).and_then(Value::as_array) {
                let passing = branches.iter().any(|branch| {
                    let mut own = Vec::new();
                    self.mismatches(branch, value, at, &mut own);
                    own.is_empty()
                });
                if !passing {
                    found.push(format!("{at}: {value} fits none of the schema's branches"));
                }
                return;
            }
        }
        if let Some(branches) = schema.get("allOf").and_then(Value::as_array) {
            for branch in branches {
                let mut own = Vec::new();
                self.mismatches(branch, value, at, &mut own);
                // A key that a branch does not declare is declared by another.
                own.retain(|line| {
                    let key = line
                        .strip_prefix(&format!("{at}: `"))
                        .and_then(|rest| rest.strip_suffix("` is not declared"));
                    key.is_none_or(|key| !self.declares(schema, key))
                });
                found.extend(own);
            }
        }
        if let Some(values) = schema.get("enum").and_then(Value::as_array)
            && !values.contains(value)
        {
            found.push(format!("{at}: {value} is not one of {values:?}"));
        }
        match value {
            Value::Object(fields) => {
                let declared = schema.get("properties").and_then(Value::as_object);
                let open = schema.get("additionalProperties");
                for (key, held) in fields {
                    match (declared.and_then(|declared| declared.get(key)), open) {
                        (Some(property), _) => {
                            self.mismatches(property, held, &format!("{at}.{key}"), found)
                        }
                        (None, Some(Value::Object(extra))) if !extra.is_empty() => self.mismatches(
                            &Value::Object(extra.clone()),
                            held,
                            &format!("{at}.{key}"),
                            found,
                        ),
                        (None, Some(Value::Object(_) | Value::Bool(true))) => {}
                        (None, _) if declared.is_none() => {}
                        (None, _) => found.push(format!("{at}: `{key}` is not declared")),
                    }
                }
            }
            Value::Array(elements) => {
                if let Some(items) = schema.get("items") {
                    for (index, element) in elements.iter().enumerate() {
                        self.mismatches(items, element, &format!("{at}[{index}]"), found);
                    }
                }
            }
            _ => {}
        }
    }

    /// What an answer is wrong with, against the response the document
    /// publishes for the status: a key it does not declare, or a value outside
    /// an enum. An answer whose status the operation does not publish is wrong.
    pub(super) fn answered(
        &self,
        request: &Received,
        status: u16,
        body: &Value,
    ) -> Result<String, String> {
        let method = request.method();
        let path = request
            .path()
            .split_once('?')
            .map_or(request.path(), |(path, _)| path);
        let (template, operation) = self
            .operation(method, path)
            .ok_or_else(|| format!("{method} {path} is no operation the document publishes"))?;
        let id = operation["operationId"].as_str().unwrap().to_string();
        let responses = &operation["responses"];
        let declared = responses
            .get(status.to_string())
            .or_else(|| responses.get("default"))
            .ok_or_else(|| format!("{id}: the document publishes no {status} answer"))?;
        let mut found = Vec::new();
        if let Some(schema) = self
            .resolved(declared)
            .get("content")
            .and_then(|content| content.get("application/json"))
            .and_then(|json| json.get("schema"))
        {
            self.mismatches(schema, body, "answer", &mut found);
        }
        if found.is_empty() {
            Ok(format!("{id} ({template}) {status}"))
        } else {
            Err(format!("{id} {status}: {}", found.join("; ")))
        }
    }

    /// What a request sent is wrong with, against the operation it is for.
    /// A value outside an enum is the command's only where the command named
    /// the value (`values_named`): a flag that takes any text leaves the
    /// refusal to the server.
    pub(super) fn held(&self, request: &Received, values_named: bool) -> Result<String, String> {
        let method = request.method();
        let (path, query) = request
            .path()
            .split_once('?')
            .unwrap_or((request.path(), ""));
        let (template, operation) = self
            .operation(method, path)
            .ok_or_else(|| format!("{method} {path} is no operation the document publishes"))?;
        let id = operation["operationId"].as_str().unwrap().to_string();
        let mut found = Vec::new();
        let parameters: Vec<&Value> = operation
            .get("parameters")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|parameter| self.resolved(parameter))
            .collect();
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            let declared = parameters
                .iter()
                .find(|parameter| parameter["in"] == "query" && parameter["name"] == name.as_ref());
            match declared {
                None => found.push(format!("query `{name}` is not declared")),
                Some(parameter) => self.mismatches(
                    &parameter["schema"],
                    &Value::String(value.to_string()),
                    &format!("query `{name}`"),
                    &mut found,
                ),
            }
        }
        let json = request
            .header("content-type")
            .is_some_and(|kind| kind.starts_with("application/json"));
        if json && !request.body.is_empty() {
            let body: Value = serde_json::from_str(&request.body)
                .map_err(|error| format!("{id}: the body is not JSON: {error}"))?;
            match operation["requestBody"]["content"]["application/json"].get("schema") {
                Some(schema) => self.mismatches(schema, &body, "body", &mut found),
                None => found.push("a JSON body the operation does not take".into()),
            }
        }
        if !values_named {
            found.retain(|line| !line.contains("is not one of") && !line.contains("fits none of"));
        }
        if found.is_empty() {
            Ok(format!("{id} ({template})"))
        } else {
            Err(format!("{id}: {}", found.join("; ")))
        }
    }
}

/// The operations no request in the walk reaches, each with its reason. The
/// walk keeps a command's first request and stops at the server's refusal, so
/// a command whose first request is another door's, and a command not driven,
/// do not reach theirs.
const MISSED: &[&str] = &[
    // `plugins sign-in --wait` reads the sign-in only once the start answers.
    "getPluginConnectorSignIn",
    // `plugins mapping preview --wait` reads the preview the answer names, and the walk's
    // answers name none. Driven by cli/plugins.test.ts.
    "getMappingPreview",
    // `keys create` reads the key it bears before it mints.
    "createKey",
    // `folders push`: needs a bound working copy, exercised by the
    // `device/folder-health.test.ts` fixtures.
    "reportFolderStatus",
    // `login` and `logout`: found by discovery, and sent once a person
    // approves the device code or a sign-in is kept.
    "registerOAuthClient",
    "requestDeviceCode",
    "exchangeToken",
    "revokeToken",
    // `owner password`: secret input is driven by the child-process fixture below.
    "replaceOwnerPassword",
    // `profile update --avatar`: the walk gives each command one option, so it
    // stops at the name's door. The avatar is driven by cli/profile.test.ts.
    "replaceProfileAvatar",
    // `apps narrow` reads the grant before sending the guarded update.
    "narrowAppGrant",
    // `setup claim`: secret input is driven by the child-process fixture above.
    "createOwner",
    // `cloud link` and `cloud unlink` read the link first, so the walk stops
    // at that read; `cloud.rs` holds both requests to the document.
    "startCloudLink",
    "unlinkCloud",
];

/// The witness for the walk's claim that nothing it sends is off the document:
/// a request that is held is let through, and each way of being off it is
/// refused.
#[test]
fn the_document_check_lets_a_held_request_through_and_refuses_each_way_off_it() {
    let document = Document::read();
    let asking = |line: &str, body: &str| Received {
        line: format!("{line} HTTP/1.1"),
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.into(),
    };
    assert!(document.held(&asking("GET /items/stats", ""), true).is_ok());
    for (what, request) in [
        ("a path", asking("GET /itemz/stats", "")),
        ("a method", asking("PUT /items/stats", "")),
        ("a query name", asking("GET /items/stats?bogus=1", "")),
        ("a body key", asking("POST /items", r#"{"bogus":1}"#)),
        ("an enum value", asking("GET /items?direction=bogus", "")),
    ] {
        assert!(
            document.held(&request, true).is_err(),
            "{what} off the document was let through"
        );
    }
}

#[test]
fn required_enum_flags_are_driven_and_held_to_the_document() {
    let leaf = every_leaf()
        .into_iter()
        .find(|leaf| leaf.words == ["items", "transition"])
        .unwrap();
    let flag = leaf
        .flags
        .iter()
        .find(|flag| flag.spelling.starts_with("--state "))
        .expect("a required enum flag was excluded from the walk");
    assert_eq!(flag.values, ["active", "archived", "trashed"]);
    let server = Server::answering("400 Bad Request", "", "{}", true);
    let (dir, file) = fixture("required-enum");
    let document = Document::read();
    let mut renamed = Document(document.0.clone());
    renamed.0["paths"]["/items/{id}/transition"]["post"]["requestBody"]["content"]["application/json"]
        ["schema"]["properties"]["state"]["enum"] = serde_json::json!(["renamed"]);
    let variants: Vec<_> = leaf
        .variants()
        .into_iter()
        .filter(|(given, _)| given.first() == Some(&flag.spelling))
        .collect();
    assert_eq!(variants.len(), flag.values.len());
    for (given, named) in variants {
        let argv = command_line(
            &server.url,
            &leaf.words,
            &[(given[0].clone(), Some(given[1].clone()))],
            &file,
        )
        .unwrap();
        let _ = crate::run(crate::Cli::try_parse_from(argv).unwrap());
        let asked = server.take();
        assert_eq!(asked.len(), 1);
        assert!(document.held(&asked[0], named).is_ok());
        assert!(renamed.held(&asked[0], named).is_err());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// A command's every request, sent in turn: the leaf by itself, and then with
/// each flag, and each value a flag names, including required flags.
#[test]
fn every_request_a_command_sends_is_one_the_document_publishes() {
    let server = Server::answering(
        "400 Bad Request",
        "",
        r#"{"error":{"code":"validation_error","message":"refused"}}"#,
        true,
    );
    let document = Document::read();
    let (dir, file) = fixture("wire");
    let mut reached: Vec<String> = Vec::new();
    let mut wrong = Vec::new();
    let mut sent = 0;
    for leaf in every_leaf() {
        if skipped(&leaf.words) {
            continue;
        }
        let name = leaf.words.join(" ");
        std::fs::write(&file, file_body(&leaf.words)).unwrap();
        let variants = leaf.variants();
        // A flag whose text a command refused before sending anything is tried
        // again with the next, so one is kept per flag.
        let mut satisfied: Vec<String> = Vec::new();
        for (flag, named) in variants {
            let spelling = flag.first().cloned().unwrap_or_default();
            if !named && flag.len() == 2 && satisfied.contains(&spelling) {
                continue;
            }
            let mut extra = given(&leaf.words);
            extra.extend(match flag.as_slice() {
                [] => Vec::new(),
                [spelling] => vec![(spelling.clone(), None)],
                [spelling, value] => vec![(spelling.clone(), Some(value.clone()))],
                _ => unreachable!(),
            });
            // A flag that cannot stand with what the leaf requires is a
            // combination the parser refuses, which is not the command's.
            let Ok(argv) = command_line(&server.url, &leaf.words, &extra, &file) else {
                continue;
            };
            let cli = crate::Cli::try_parse_from(&argv).unwrap();
            let _ = crate::run(cli);
            let asked = server.take();
            if !asked.is_empty() && !named {
                satisfied.push(spelling);
            }
            for request in asked {
                sent += 1;
                match document.held(&request, named) {
                    Ok(operation) => {
                        if !reached.contains(&operation) {
                            reached.push(operation);
                        }
                    }
                    Err(error) => {
                        let line = format!("`marfa {name} {}`: {error}", flag.join(" "));
                        if !wrong.contains(&line) {
                            wrong.push(line);
                        }
                    }
                }
            }
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // Every operation a command is named for is sent by some command, but
    // the ones whose first request is another, or that are not driven here.
    let missing: Vec<&str> = super::operations::OPERATIONS
        .iter()
        .filter(|operation| {
            !reached
                .iter()
                .any(|reached| reached.starts_with(&format!("{} (", operation.id)))
        })
        .map(|operation| operation.id)
        .collect();
    assert_eq!(
        missing,
        MISSED,
        "{sent} requests reached {} operations",
        reached.len()
    );
}

/// The paged operations whose command does not take `--limit`, `--cursor` and
/// `--all`, each with why.
const PAGES_ITSELF: &[(&str, &str)] = &[(
    "emptyTrash",
    "`items bin empty` sends each batch's cursor back itself, until the server names none",
)];

#[test]
fn every_command_for_a_paged_operation_takes_the_same_paging_options() {
    let document = Document::read();
    let leaves = every_leaf();
    let takes = |leaf: &Leaf, flag: &str| {
        leaf.flags
            .iter()
            .any(|held| held.spelling.starts_with(flag))
    };
    let mut lacking = Vec::new();
    let mut checked = 0;
    for methods in document.0["paths"].as_object().unwrap().values() {
        for operation in methods.as_object().unwrap().values() {
            let id = operation["operationId"].as_str().unwrap();
            let paged_by_query = operation["parameters"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|parameter| document.resolved(parameter))
                .any(|parameter| parameter["in"] == "query" && parameter["name"] == "cursor");
            if !paged_by_query || PAGES_ITSELF.iter().any(|(held, _)| *held == id) {
                continue;
            }
            let command = super::operations::OPERATIONS
                .iter()
                .find(|operation| operation.id == id)
                .map(|operation| operation.command);
            let Some(leaf) = command
                .and_then(|command| leaves.iter().find(|leaf| leaf.words.join(" ") == command))
            else {
                lacking.push(format!("{id}: no command is named for it"));
                continue;
            };
            checked += 1;
            for flag in ["--limit", "--cursor", "--all"] {
                if !takes(leaf, flag) {
                    lacking.push(format!(
                        "`marfa {}` for {id} takes no {flag}",
                        leaf.words.join(" ")
                    ));
                }
            }
        }
    }
    assert!(lacking.is_empty(), "{}", lacking.join("\n"));
    assert!(
        checked >= 15,
        "only {checked} paged operations were checked"
    );
}

/// What an import and an export send, as they send it: the transfer machine's
/// requests are written by hand in another crate, so the walk's one request per
/// command does not reach them.
#[test]
fn every_request_an_import_or_an_export_sends_is_one_the_document_publishes() {
    use super::transfer::standing::{Answered, Stand, TABLE, TABLE_ITEM};
    use marfa_transfer::stand_in::Row;

    let stand = Stand::start();
    let existing = serde_json::json!({ "name": "Alba", "vintage": 2018 });
    stand.with_server(|server| {
        server.rows.insert(
            format!("{TABLE_ITEM}/{TABLE}"),
            vec![Row {
                id: "01900000-0000-7000-8000-000000000001".into(),
                values: existing.as_object().unwrap().clone(),
            }],
        );
    });
    let (dir, _) = fixture("transfer");
    let path = |name: &str| dir.join(name).display().to_string();
    let say = |words: &[&str]| {
        let mut line = vec![
            "marfa",
            "--json",
            "--url",
            &stand.url,
            "--key",
            "marfa_k1_x",
        ];
        line.extend_from_slice(words);
        let cli = crate::Cli::try_parse_from(line).unwrap();
        let result = crate::run(cli);
        assert!(result.is_ok(), "{words:?}: {:?}", result.err());
    };
    std::fs::write(path("wines.csv"), "name,vintage\nAlba,2019\nBruno,2020\n").unwrap();
    say(&[
        "rows",
        "import",
        TABLE_ITEM,
        TABLE,
        &path("wines.csv"),
        "--match-key",
        "name",
        "--yes",
    ]);
    std::fs::write(
        path("books.csv"),
        "isbn,title,year,tags\n111,Dune,1965,\"fiction,classic\"\n222,Emma,1815,fiction\n",
    )
    .unwrap();
    let books = [
        "items",
        "import",
        "--type",
        "book",
        "--as",
        "shelf",
        "--match-key",
        "isbn",
    ];
    say(&[&books[..], &[&path("books.csv"), "--yes"]].concat());
    std::fs::write(path("books.csv"), "isbn,title,year,tags\n111,Dune,1966,fiction\n222,Emma,1815,fiction\n333,Persuasion,1817,\n").unwrap();
    say(&[&books[..], &[&path("books.csv"), "--yes"]].concat());
    // A new table is made and filled, and again with the answer to its
    // making lost, which is settled by asking for the table.
    std::fs::write(path("cellar.csv"), "name,vintage\nAlba,2019\n").unwrap();
    for lost in [false, true] {
        if lost {
            stand.with_server(|server| {
                let next = server.requests.len() + 1;
                server
                    .faults
                    .insert(next, marfa_transfer::stand_in::Fault::LoseAfter);
            });
        }
        say(&[
            "rows",
            "import",
            "--new-table",
            if lost { "Second cellar" } else { "Cellar" },
            &path("cellar.csv"),
            "--yes",
        ]);
    }
    // A page of items whose outcome is unknown is settled by reading them.
    std::fs::write(path("more.csv"), "isbn,title,year\n444,Villette,1853\n").unwrap();
    stand.with_server(|server| {
        // The import reads the shelf once, then writes the page.
        let next = server.requests.len() + 2;
        server
            .faults
            .insert(next, marfa_transfer::stand_in::Fault::UnknownWritten);
    });
    say(&[&books[..], &[&path("more.csv"), "--yes"]].concat());
    // Items found again by their ids are read in one question.
    let held: Vec<String> = stand.with_server(|server| {
        server
            .items
            .values()
            .filter(|item| item.type_id == "book")
            .map(|item| item.id.clone())
            .collect()
    });
    assert!(!held.is_empty(), "the book imports made no item");
    std::fs::write(
        path("ids.csv"),
        format!("id,title,year\n{},Dune,1970\n", held[0]),
    )
    .unwrap();
    say(&[
        "items",
        "import",
        "--type",
        "book",
        "--as",
        "shelf",
        "--match-id",
        "id",
        &path("ids.csv"),
        "--yes",
    ]);
    say(&[
        "items",
        "export",
        "--view",
        "01900000-0000-7000-8000-0000000000aa",
        "--output",
        &path("view.csv"),
    ]);
    say(&[
        "items",
        "export",
        "--type",
        "book",
        "--filter",
        "year > 1800",
        "--output",
        &path("type.csv"),
    ]);
    say(&[
        "rows",
        "export",
        TABLE_ITEM,
        TABLE,
        "--output",
        &path("rows.csv"),
    ]);
    std::fs::remove_dir_all(&dir).unwrap();

    let asked = stand.take();
    let document = Document::read();
    let wrong: Vec<String> = asked
        .iter()
        .filter_map(|request| {
            document
                .held(request, true)
                .err()
                .map(|error| format!("{} {}: {error}", request.method(), request.path()))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    for needed in [
        ("POST", "/items"),
        ("GET", "/items/"),
        ("POST", "/items/bulk-get"),
    ] {
        assert!(
            asked.iter().any(|request| {
                let path = request.path().split('?').next().unwrap();
                request.method() == needed.0
                    && (path == needed.1 || (needed.1.ends_with('/') && path.starts_with(needed.1)))
            }),
            "no import sent {} {}",
            needed.0,
            needed.1
        );
    }

    // What the stand-in answered is held to the document too, since the
    // import reads `results[].outcome`, `batch` and `next_cursor` from it.
    let answers = stand.take_answers();
    let unlike: Vec<String> = answers
        .iter()
        .filter(|answered| !answered.request.path().starts_with("/types/"))
        .filter_map(|answered| {
            document
                .answered(&answered.request, answered.status, &answered.body)
                .err()
        })
        .collect();
    assert!(unlike.is_empty(), "{}", unlike.join("\n"));
    let text = serde_json::to_string(&document.0).unwrap();
    for name in ["outcome", "batch", "next_cursor"] {
        let carriers: Vec<&Answered> = answers
            .iter()
            .filter(|answered| answered.body.to_string().contains(&format!("\"{name}\"")))
            .collect();
        assert!(!carriers.is_empty(), "no answer carried `{name}`");
        let renamed = Document(
            serde_json::from_str(&text.replace(&format!("\"{name}\""), &format!("\"{name}_x\"")))
                .unwrap(),
        );
        assert!(
            carriers.iter().any(|answered| renamed
                .answered(&answered.request, answered.status, &answered.body)
                .is_err()),
            "renaming `{name}` in the document did not fail an answer that carries it"
        );
    }
    // `details.write_outcome` is in the document's prose only, since a
    // refusal's details are open, so the check is that the document says it
    // and that the stand-in sent it.
    assert!(text.contains("details.write_outcome"));
    assert!(
        answers
            .iter()
            .any(|answered| answered.body.to_string().contains("\"write_outcome\"")),
        "no answer carried `write_outcome`"
    );
    // The table whose making was lost was asked for by its id.
    assert!(
        answers.iter().any(|answered| {
            answered.request.method() == "GET"
                && answered.request.path().starts_with("/items/")
                && !answered.request.path().contains(TABLE_ITEM)
                && answered.status == 200
        }),
        "no read settled the new table"
    );

    // The witness: each name the import writes is sent, and renaming it in
    // the document fails the request that carries it.
    let sent = |name: &str| -> Vec<&Received> {
        asked
            .iter()
            .filter(|request| request.body.contains(&format!("\"{name}\"")))
            .collect()
    };
    let text = serde_json::to_string(&document.0).unwrap();
    for name in ["expect", "read_tags", "version"] {
        let carriers = sent(name);
        assert!(!carriers.is_empty(), "no request carried `{name}`");
        let renamed = Document(
            serde_json::from_str(&text.replace(&format!("\"{name}\""), &format!("\"{name}_x\"")))
                .unwrap(),
        );
        assert!(
            carriers
                .iter()
                .all(|request| renamed.held(request, true).is_err()),
            "renaming `{name}` in the document did not fail the request that sends it"
        );
    }
}
