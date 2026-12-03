use clap::{Args, Subcommand, ValueEnum};
use serde_json::{Map, Value, json};

use super::{insert_opt, object, pairs};
use crate::access;
use crate::credentials::{self, Kept};
use crate::error::CliError;
use crate::output::{Printer, printable};
use crate::remote::Remote;
use crate::remote::request::{Body, Request};
use crate::values::Tier;

#[derive(Debug, Subcommand)]
pub enum KeysCommand {
    /// Mint a key. Needs `keys.mint` or local authority.
    ///
    /// The key holds exactly what the flags name. A permission, a map entry
    /// or a claim each names a part of what it holds, and a part left
    /// unnamed is held as nothing. `--all-access` names every permission and
    /// every map at its widest. With none named, a key sent to a server takes
    /// the caller's whole set, and through `--socket` the command is refused,
    /// since the socket's authority has no limit to take.
    ///
    /// A key made through a sign-in or a key that holds `keys.manage`, as
    /// `marfa login`'s does, is the owner's: it carries no app, so it keeps working
    /// when the app sign-in that made it is disconnected or narrowed. An
    /// app's access token passed with `--key` or `MARFA_API_KEY` makes an
    /// app's key. With `keys.manage`, `--claim` can name any source but one
    /// starting `oauth:`, `restored:`, `connector-host:` or `import:`, which
    /// the server keeps for itself.
    Create(KeyCreateArgs),
    /// List key metadata. Needs `keys.manage`, `keys.mint` (the keys within
    /// the caller's reach) or local authority.
    List,
    /// The key this call bears, without plaintext: what it holds and what it
    /// claims. Any key may read itself.
    Current,
    /// Change a key's label, tier, expiry or permission maps. Needs `keys.manage`,
    /// `keys.mint` (a key within the caller's reach) or local authority.
    ///
    /// `keys.mint` widens a key within what the caller holds and no later
    /// than the caller's own expiry. `keys.manage` without `keys.mint` only
    /// narrows what a key reaches. `keys.manage` also moves any key's expiry
    /// later, or clears it with `--no-expiry`, but never past the caller's
    /// own expiry; the key keeps its secret. A key an app made only narrows
    /// what it reaches, whoever changes it.
    Update(KeyUpdateArgs),
    /// Revoke a key; the next request bearing it is refused. Needs
    /// `keys.manage`, `keys.mint` (a key within the caller's reach) or local
    /// authority.
    Revoke {
        /// The key id.
        id: String,
    },
    /// Keep a key for this server in the operating system's keychain, and
    /// make this server the one a bare command talks to. The key is read
    /// from MARFA_API_KEY or from stdin, or from `--key`, which other users
    /// of the machine can read in the process list; never from a file. Where
    /// `folders autostart on` installed folder syncing, it starts again.
    Keep,
    /// Forget the key kept for this server.
    Forget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Permission {
    #[value(name = "schema.write")]
    SchemaWrite,
    #[value(name = "keys.mint")]
    KeysMint,
    #[value(name = "items.purge")]
    ItemsPurge,
    #[value(name = "webhooks.manage")]
    WebhooksManage,
    #[value(name = "config.manage")]
    ConfigManage,
    #[value(name = "audit.read")]
    AuditRead,
    #[value(name = "grants.manage")]
    GrantsManage,
    #[value(name = "instance.read")]
    InstanceRead,
    #[value(name = "instance.maintain")]
    InstanceMaintain,
    #[value(name = "connectors.manage")]
    ConnectorsManage,
    #[value(name = "blobs.manage")]
    BlobsManage,
    #[value(name = "backups.manage")]
    BackupsManage,
    #[value(name = "sign_ins.manage")]
    SignInsManage,
    #[value(name = "keys.manage")]
    KeysManage,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::SchemaWrite => "schema.write",
            Permission::KeysMint => "keys.mint",
            Permission::ItemsPurge => "items.purge",
            Permission::WebhooksManage => "webhooks.manage",
            Permission::ConfigManage => "config.manage",
            Permission::AuditRead => "audit.read",
            Permission::GrantsManage => "grants.manage",
            Permission::InstanceRead => "instance.read",
            Permission::InstanceMaintain => "instance.maintain",
            Permission::ConnectorsManage => "connectors.manage",
            Permission::BlobsManage => "blobs.manage",
            Permission::BackupsManage => "backups.manage",
            Permission::SignInsManage => "sign_ins.manage",
            Permission::KeysManage => "keys.manage",
        }
    }
}

/// The maps a key's reach is made of, and its permissions. On a mint,
/// naming any of them, or a claim, makes the key hold exactly what is
/// named and nothing else; naming none takes the creator's whole set. On an
/// update, only what is named changes.
#[derive(Debug, Default, Args)]
pub struct PermissionMapArgs {
    /// A permission, repeatable.
    #[arg(long = "permission", value_name = "PERMISSION")]
    pub permissions: Vec<Permission>,
    /// A type pattern and its level, `core.note=write`, repeatable.
    #[arg(long = "type-permission", value_name = "PATTERN=LEVEL")]
    pub type_permissions: Vec<String>,
    /// An extension namespace and its level, `app.cursor=write`, repeatable.
    #[arg(long = "extension-permission", value_name = "NAMESPACE=LEVEL")]
    pub extension_permissions: Vec<String>,
    /// An edge type and its level, `references=write`, repeatable.
    #[arg(long = "edge-permission", value_name = "TYPE=LEVEL")]
    pub edge_permissions: Vec<String>,
    /// A kind of registration and its level, `types=write` or
    /// `edge_types=write`, repeatable.
    #[arg(long = "metadata-permission", value_name = "NAME=LEVEL")]
    pub metadata_permissions: Vec<String>,
    /// A profile field and its level, `name=write`, repeatable. Only
    /// `username=write` lets the key change the username; `*=write` does not.
    #[arg(long = "profile-permission", value_name = "FIELD=LEVEL")]
    pub profile_permissions: Vec<String>,
    /// The enforcement override, as the JSON object the operation takes.
    #[arg(long, value_name = "JSON")]
    pub enforcement_override: Option<String>,
}

impl PermissionMapArgs {
    fn apply(&self, body: &mut Map<String, Value>) -> Result<(), CliError> {
        if !self.permissions.is_empty() {
            body.insert(
                "permissions".into(),
                json!(
                    self.permissions
                        .iter()
                        .map(|p| p.as_str())
                        .collect::<Vec<_>>()
                ),
            );
        }
        for (key, values, flag) in [
            (
                "type_permissions",
                &self.type_permissions,
                "--type-permission",
            ),
            (
                "extension_permissions",
                &self.extension_permissions,
                "--extension-permission",
            ),
            (
                "edge_permissions",
                &self.edge_permissions,
                "--edge-permission",
            ),
            (
                "metadata_permissions",
                &self.metadata_permissions,
                "--metadata-permission",
            ),
            (
                "profile_permissions",
                &self.profile_permissions,
                "--profile-permission",
            ),
        ] {
            if !values.is_empty() {
                let map = pairs(values, flag)?;
                if key == "profile_permissions"
                    && map.iter().any(|(field, level)| {
                        !matches!(
                            field.as_str(),
                            "*" | "name" | "username" | "email" | "avatar"
                        ) || !matches!(level.as_str(), Some("read" | "write"))
                    })
                {
                    return Err(CliError::Invalid(
                        "profile permissions accept *, name, username, email, or avatar at read or write"
                            .into(),
                    ));
                }
                body.insert(key.into(), Value::Object(map));
            }
        }
        if let Some(text) = &self.enforcement_override {
            body.insert(
                "enforcement_override".into(),
                Value::Object(object(text, "--enforcement-override")?),
            );
        }
        Ok(())
    }
}

#[derive(Debug, Default, Args)]
pub struct KeyCreateArgs {
    /// What the key is for.
    #[arg(long)]
    pub label: String,
    /// The key's own source, which an item written under the key is keyed by
    /// and stamped with unless the write names one the key claims.
    #[arg(long)]
    pub source: String,
    #[command(flatten)]
    pub maps: PermissionMapArgs,
    #[command(flatten)]
    pub claims: ClaimArgs,
    /// The tier a write under the key lands at when it names none.
    #[arg(long)]
    pub default_tier: Option<Tier>,
    #[command(flatten)]
    pub expiry: ExpiryArgs,

    /// A key that holds nothing at all, asked for out loud.
    #[arg(long, conflicts_with_all = ["permissions", "type_permissions", "extension_permissions", "edge_permissions", "metadata_permissions", "profile_permissions", "all_access"])]
    pub no_permissions: bool,
    /// A key that holds every permission and, in each of the five maps,
    /// `*=write`, asked for out loud.
    #[arg(long, conflicts_with_all = ["permissions", "type_permissions", "extension_permissions", "edge_permissions", "metadata_permissions", "profile_permissions", "no_permissions"])]
    pub all_access: bool,
}

impl KeyCreateArgs {
    /// Whether a flag names a part of what the key holds, which is what lets a
    /// mint stand without taking the caller's set.
    fn names_access(&self) -> bool {
        let maps = &self.maps;
        self.no_permissions
            || self.all_access
            || !maps.permissions.is_empty()
            || !maps.type_permissions.is_empty()
            || !maps.extension_permissions.is_empty()
            || !maps.edge_permissions.is_empty()
            || !maps.metadata_permissions.is_empty()
            || !maps.profile_permissions.is_empty()
            || !self.claims.claims.is_empty()
            || self.claims.no_claims
    }
}

#[derive(Debug, Default, Args)]
pub struct KeyUpdateArgs {
    /// The key id.
    pub id: String,
    /// What the key is for.
    #[arg(long)]
    pub label: Option<String>,
    #[command(flatten)]
    pub maps: PermissionMapArgs,
    /// Empty the type permission map on this update.
    #[arg(long, conflicts_with_all = ["type_permissions", "no_permissions"])]
    pub no_type_permissions: bool,
    /// Empty the extension permission map on this update.
    #[arg(long, conflicts_with_all = ["extension_permissions", "no_permissions"])]
    pub no_extension_permissions: bool,
    /// Empty the edge permission map on this update.
    #[arg(long, conflicts_with_all = ["edge_permissions", "no_permissions"])]
    pub no_edge_permissions: bool,
    /// Empty the metadata permission map on this update.
    #[arg(long, conflicts_with_all = ["metadata_permissions", "no_permissions"])]
    pub no_metadata_permissions: bool,
    /// Empty the profile permission map on this update.
    #[arg(long, conflicts_with_all = ["profile_permissions", "no_permissions"])]
    pub no_profile_permissions: bool,
    #[command(flatten)]
    pub claims: ClaimArgs,
    /// The tier a write under the key lands at when it names none.
    #[arg(long)]
    pub default_tier: Option<Tier>,
    #[command(flatten)]
    pub expiry: ExpiryArgs,
    /// Clear the key's expiry, so it never expires.
    #[arg(long, conflicts_with_all = ["expires_in", "expires_at"])]
    pub no_expiry: bool,
    /// Take every permission and every map from the key, so a key minted
    /// too wide is narrowed in place.
    #[arg(long, conflicts_with_all = ["permissions", "type_permissions", "extension_permissions", "edge_permissions", "metadata_permissions", "profile_permissions", "no_type_permissions", "no_extension_permissions", "no_edge_permissions", "no_metadata_permissions", "no_profile_permissions"])]
    pub no_permissions: bool,
}

/// Names `permissions` and every map empty, because an update changes only
/// what it names and a mint naming nothing takes the creator's whole set.
fn hold_nothing(body: &mut Map<String, Value>) {
    body.insert("permissions".into(), json!([]));
    for map in [
        "type_permissions",
        "extension_permissions",
        "edge_permissions",
        "metadata_permissions",
        "profile_permissions",
    ] {
        body.insert(map.into(), json!({}));
    }
}

/// Names every permission and `*` at `write` in each map.
fn hold_everything(body: &mut Map<String, Value>) {
    body.insert(
        "permissions".into(),
        json!(
            Permission::value_variants()
                .iter()
                .map(|permission| permission.as_str())
                .collect::<Vec<_>>()
        ),
    );
    for map in [
        "type_permissions",
        "extension_permissions",
        "edge_permissions",
        "metadata_permissions",
        "profile_permissions",
    ] {
        body.insert(map.into(), json!({ "*": "write" }));
    }
}

/// The sources a key may name on a write besides its own. Named, they are
/// all it claims; left unnamed on a mint that names no permission or map
/// either, the key takes the caller's claims, as it takes the caller's maps.
#[derive(Debug, Default, Args)]
pub struct ClaimArgs {
    /// A source a write under the key may name, so its items are keyed by it.
    /// Repeatable.
    #[arg(long = "claim", value_name = "SOURCE")]
    pub claims: Vec<String>,
    /// Claim no source besides the key's own, asked for out loud. On a mint
    /// naming no permission or map, naming the claims is naming what the
    /// key holds: it holds no map and no permission either.
    #[arg(long, conflicts_with = "claims")]
    pub no_claims: bool,
}

impl ClaimArgs {
    fn apply(&self, body: &mut Map<String, Value>) {
        if self.no_claims {
            body.insert("sources".into(), json!([]));
        } else if !self.claims.is_empty() {
            body.insert("sources".into(), json!(self.claims));
        }
    }
}

/// When a key stops working: a time from now, or a time of its own. The
/// server holds the time to the future and to the expiry of the key that
/// asks, so neither is checked here.
#[derive(Debug, Default, Args)]
pub struct ExpiryArgs {
    /// Stop the key working this long from now: a whole number and a unit,
    /// `s`, `m`, `h`, `d` or `w`, such as `90m` or `7d`. Measured on this
    /// machine's clock.
    #[arg(long, value_name = "DURATION", conflicts_with = "expires_at")]
    pub expires_in: Option<String>,
    /// Stop the key working at this time, as an RFC 3339 time such as
    /// `2030-01-31T12:00:00Z`.
    #[arg(long, value_name = "TIME")]
    pub expires_at: Option<String>,
}

impl ExpiryArgs {
    /// The `expires_at` the flags name, given the time now in seconds since
    /// the Unix epoch.
    pub fn instant(&self, now: u64) -> Result<Option<String>, CliError> {
        if let Some(text) = &self.expires_in {
            let seconds = parse_duration(text)?;
            return Ok(Some(format_instant(now, seconds)?));
        }
        Ok(self.expires_at.clone())
    }

    fn apply(&self, body: &mut Map<String, Value>) -> Result<(), CliError> {
        insert_opt(body, "expires_at", self.instant(unix_now())?);
        Ok(())
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// A whole number of seconds from a number and one unit: `s`, `m`, `h`, `d`
/// or `w`. A week is seven days, and a day twenty-four hours.
fn parse_duration(text: &str) -> Result<u64, CliError> {
    let invalid = || {
        CliError::Invalid(format!(
            "--expires-in: `{text}` is not a duration; write a whole number and a unit, \
             `s`, `m`, `h`, `d` or `w`, such as `90m` or `7d`"
        ))
    };
    let unit = text.chars().last().ok_or_else(invalid)?;
    let per_unit: u64 = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3_600,
        'd' => 86_400,
        'w' => 604_800,
        _ => return Err(invalid()),
    };
    let digits = &text[..text.len() - 1];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let count: u64 = digits.parse().map_err(|_| invalid())?;
    if count == 0 {
        return Err(CliError::Invalid(
            "--expires-in: a key cannot expire in zero time".into(),
        ));
    }
    count
        .checked_mul(per_unit)
        .ok_or_else(|| CliError::Invalid(format!("--expires-in: `{text}` is too far ahead")))
}

/// The time `after` seconds past `now`, as `2030-01-31T12:00:00Z`.
fn format_instant(now: u64, after: u64) -> Result<String, CliError> {
    // Four-digit years only, the range the server accepts.
    const LAST_SECOND_OF_9999: u64 = 253_402_300_799;
    let at = now
        .checked_add(after)
        .filter(|at| *at <= LAST_SECOND_OF_9999)
        .ok_or_else(|| CliError::Invalid("--expires-in: that is too far ahead".into()))?;
    let text = marfa_rules::time::written(at as i64 * 1000);
    Ok(format!("{}Z", &text[..19]))
}

/// `local` is a command sent through the private socket, whose authority has
/// no caller's set for a mint to take.
pub fn create_request(args: &KeyCreateArgs, local: bool) -> Result<Request, CliError> {
    if local && !args.names_access() {
        return Err(CliError::Usage(
            "keys create through --socket names no access, and local authority has no limit to take: \
             name what the key holds with --permission, --type-permission, --extension-permission, \
             --edge-permission, --metadata-permission, --profile-permission or --claim, \
             --no-permissions for a key that holds nothing, or --all-access for every permission \
             and every map at its widest"
                .into(),
        ));
    }
    let mut body = Map::new();
    body.insert("label".into(), Value::String(args.label.clone()));
    body.insert("source".into(), Value::String(args.source.clone()));
    args.maps.apply(&mut body)?;
    args.claims.apply(&mut body);
    if args.no_permissions {
        hold_nothing(&mut body);
    }
    if args.all_access {
        hold_everything(&mut body);
    }
    insert_opt(
        &mut body,
        "default_tier",
        args.default_tier.map(Tier::as_str),
    );
    args.expiry.apply(&mut body)?;
    Ok(Request::post(&["keys"]).json(Value::Object(body)).minting())
}

/// Asks for the key to be the owner's, so that it stays when an app's
/// sign-in that made it is disconnected or narrowed.
pub fn owners(mut request: Request) -> Request {
    if let Body::Json(Value::Object(body)) = &mut request.body {
        body.insert("owner_key".into(), Value::Bool(true));
    }
    request
}

/// A sign-in is an app's access token, which the server does not answer
/// as a key (`keys-and-oauth/current-key-app`); what it holds is the
/// `scope` its token answer carried.
fn reaches_every_key(remote: &Remote) -> Result<bool, CliError> {
    if let Some(Kept::Token { scope, .. }) = remote.kept() {
        return Ok(scope
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .any(|scope| scope == "keys.manage"));
    }
    match remote.json(&current_request()) {
        Ok(key) => Ok(key
            .get("permissions")
            .and_then(Value::as_array)
            .is_some_and(|held| held.iter().any(|word| word == "keys.manage"))),
        Err(CliError::Refused {
            status: 403, code, ..
        }) if code == "forbidden" => Ok(false),
        Err(error) => Err(error),
    }
}

pub fn list_request() -> Request {
    Request::get(&["keys"])
}

pub fn current_request() -> Request {
    Request::get(&["keys", "current"])
}

pub fn update_request(args: &KeyUpdateArgs) -> Result<Request, CliError> {
    let mut body = Map::new();
    insert_opt(&mut body, "label", args.label.clone());
    args.maps.apply(&mut body)?;
    for (clear, name) in [
        (args.no_type_permissions, "type_permissions"),
        (args.no_extension_permissions, "extension_permissions"),
        (args.no_edge_permissions, "edge_permissions"),
        (args.no_metadata_permissions, "metadata_permissions"),
        (args.no_profile_permissions, "profile_permissions"),
    ] {
        if clear {
            body.insert(name.into(), json!({}));
        }
    }
    args.claims.apply(&mut body);
    if args.no_permissions {
        hold_nothing(&mut body);
    }
    insert_opt(
        &mut body,
        "default_tier",
        args.default_tier.map(Tier::as_str),
    );
    args.expiry.apply(&mut body)?;
    if args.no_expiry {
        body.insert("expires_at".into(), Value::Null);
    }
    Ok(Request::patch(&["keys", &args.id]).json(Value::Object(body)))
}

pub fn revoke_request(id: &str) -> Request {
    Request::delete(&["keys", id])
}

pub fn run(
    command: KeysCommand,
    remote: &Remote,
    out: &Printer,
    resume: &dyn Fn(&str),
) -> Result<(), CliError> {
    let request = match &command {
        KeysCommand::Create(args) => {
            let mut request = create_request(args, remote.is_local())?;
            if remote.is_local() {
                request
            } else {
                // The root is held before the read that decides the body, so the mint need not hold it again.
                remote.hold_root()?;
                request.mints = false;
                if reaches_every_key(remote)? {
                    owners(request)
                } else {
                    request
                }
            }
        }
        KeysCommand::List => list_request(),
        KeysCommand::Current => current_request(),
        KeysCommand::Update(args) => update_request(args)?,
        KeysCommand::Revoke { id } => revoke_request(id),
        KeysCommand::Keep => return keep(remote, out, resume),
        KeysCommand::Forget => {
            let had = crate::auth::with_credential_lock(remote.origin(), || {
                credentials::forget(remote.origin())
            })?;
            return out.report(
                &json!({ "origin": remote.origin(), "forgotten": had }),
                |_| {
                    if had {
                        format!("forgot the key kept for {}", remote.origin())
                    } else {
                        format!("nothing was kept for {}", remote.origin())
                    }
                },
            );
        }
    };
    let answer = remote.json(&request)?;
    match &command {
        KeysCommand::Create(_) => print_minted(&answer, out),
        KeysCommand::Revoke { id } => out.report(&answer, |_| format!("revoked key {id}")),
        KeysCommand::List => out.report(&answer, listing),
        _ => out.report(&answer, key_text),
    }
}

/// One line naming a key, then what it claims and when it was made and used,
/// then what it holds in the words the pages use.
fn key_text(key: &Value) -> String {
    let field = |name: &str| key.get(name).and_then(Value::as_str);
    let text = |name: &str| printable(field(name).unwrap_or(""));
    let mut line = format!("{}  {}", text("id"), text("label"));
    if let Some(tier) = field("default_tier") {
        line.push_str(&format!("  tier {}", printable(tier)));
    }
    match field("expires_at") {
        Some(at) => line.push_str(&format!("  expires {}", printable(at))),
        None => line.push_str("  no expiry"),
    }
    let mut lines = Vec::new();
    if let Some(source) = field("source") {
        lines.push(format!("source {}", printable(source)));
    }
    if let Some(sources) = key.get("sources").and_then(Value::as_array) {
        let claimed: Vec<String> = sources
            .iter()
            .filter_map(Value::as_str)
            .map(printable)
            .collect();
        lines.push(if claimed.is_empty() {
            "claims nothing besides its own source".to_string()
        } else {
            format!("claims {}", claimed.join(", "))
        });
    }
    if let Some(app) = field("oauth_client_id") {
        lines.push(format!("made by the app {}", printable(app)));
    }
    if let Some(created) = field("created_at") {
        let used = match field("last_used_at") {
            Some(at) => format!("last used {}", printable(at)),
            None => "never used".to_string(),
        };
        lines.push(format!("created {}  {used}", printable(created)));
    }
    if let Some(over) = key.get("enforcement_override").filter(|v| !v.is_null()) {
        lines.push(format!(
            "enforcement override {}",
            printable(&over.to_string())
        ));
    }
    lines.extend(access::lines_for_key(key));
    access::indented(&line, &lines)
}

/// Each key as `key_text` writes it, one after another.
fn listing(answer: &Value) -> String {
    let keys = answer
        .get("data")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if keys.is_empty() {
        return "(none)".to_string();
    }
    keys.iter().map(key_text).collect::<Vec<_>>().join("\n")
}

/// Checked against the server first, so a wrong key fails here, not later.
/// The check is the key reading itself, which every key may do whatever it
/// holds (`keys-and-oauth/current-key`): a key that reaches no type is kept
/// as readily as one that reaches them all.
fn keep(remote: &Remote, out: &Printer, resume: &dyn Fn(&str)) -> Result<(), CliError> {
    credentials::refuse_if_off()?;
    let key = match remote.credential() {
        Some(source) if source != crate::remote::CredentialSource::Keychain => remote.bearer(),
        _ => None,
    };
    let key = match key {
        Some(key) => key,
        None => {
            read_line("no key to keep: set MARFA_API_KEY, write the key on stdin, or pass --key")?
        }
    };
    crate::auth::with_credential_lock(remote.origin(), || {
        let checked = Remote::keyed(remote.url(), &key)?;
        match checked.json(&current_request()) {
            Ok(_) => {}
            // The server refuses an app's access token this answer
            // (`keys-and-oauth/current-key-app`). It is not a key, and it
            // ends within the hour, so a keychain is no place for it.
            Err(CliError::Refused {
                status: 403, code, ..
            }) if code == "forbidden" => {
                return Err(CliError::Invalid(
                    "the server says this is not a key, so it cannot be kept; an app's access token is not a key. `marfa login` keeps a sign-in".into(),
                ));
            }
            Err(error) => return Err(error),
        }
        credentials::keep(remote.origin(), &Kept::Key { key })
    })?;
    resume(remote.origin());
    out.report(&json!({ "origin": remote.origin(), "kept": "key" }), |_| {
        format!(
            "kept a key for {} in the keychain; it is now the server a bare command talks to",
            remote.origin()
        )
    })
}

fn read_line(empty: &str) -> Result<String, CliError> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let line = line.trim().to_string();
    if line.is_empty() {
        return Err(CliError::Invalid(empty.into()));
    }
    Ok(line)
}

/// A minted key is shown once, so the plaintext leads the line.
fn print_minted(answer: &Value, out: &Printer) -> Result<(), CliError> {
    out.report(answer, minted_text)
}

fn minted_text(answer: &Value) -> String {
    let key = answer.get("key").and_then(Value::as_str).unwrap_or("");
    let id = answer.get("id").and_then(Value::as_str).unwrap_or("");
    let label = answer.get("label").and_then(Value::as_str).unwrap_or("");
    let first = format!("{key}\nkey {id} ({label}); the plaintext is shown once, keep it now");
    access::indented(&first, &access::lines_for_key(answer))
}

#[cfg(test)]
mod access_tests {
    use super::*;

    fn key() -> Value {
        json!({
            "id": "key_1",
            "label": "Reader",
            "default_tier": "library",
            "source": "reader-source",
            "sources": ["shared-a", "shared-b"],
            "created_at": "2026-10-01T09:00:00.000Z",
            "last_used_at": "2026-10-19T12:30:00.000Z",
            "expires_at": null,
            "permissions": ["audit.read"],
            "type_permissions": { "core.note": "write", "core.task": "read" },
            "extension_permissions": {},
            "edge_permissions": {},
            "metadata_permissions": {},
            "profile_permissions": {},
        })
    }

    #[test]
    fn a_key_is_named_and_then_says_what_it_holds() {
        assert_eq!(
            key_text(&key()),
            "key_1  Reader  tier library  no expiry\n  source reader-source\n  claims shared-a, shared-b\n  created 2026-10-01T09:00:00.000Z  last used 2026-10-19T12:30:00.000Z\n  core.note  Read and Edit\n  core.task  Read Only\n  Powers: Read the activity log"
        );
    }

    #[test]
    fn a_key_says_what_it_claims_when_it_claims_nothing_and_when_it_was_never_used() {
        let mut key = key();
        key["sources"] = json!([]);
        key["last_used_at"] = json!(null);
        let text = key_text(&key);
        assert!(
            text.contains("\n  claims nothing besides its own source\n"),
            "{text}"
        );
        assert!(
            text.contains("\n  created 2026-10-01T09:00:00.000Z  never used\n"),
            "{text}"
        );
    }

    #[test]
    fn a_key_an_app_made_and_an_enforcement_override_are_named() {
        let mut key = key();
        key["oauth_client_id"] = json!("client_9");
        key["enforcement_override"] = json!({ "unknown_properties": "strip" });
        let text = key_text(&key);
        assert!(text.contains("\n  made by the app client_9\n"), "{text}");
        assert!(
            text.contains("\n  enforcement override {\"unknown_properties\":\"strip\"}\n"),
            "{text}"
        );
    }

    #[test]
    fn a_key_text_escapes_a_claimed_source_that_would_forge_a_line() {
        let mut key = key();
        key["sources"] = json!(["a\n  core.note  Read and Edit"]);
        let text = key_text(&key);
        let forged = text
            .lines()
            .filter(|line| line.starts_with("  core.note  Read and Edit"))
            .count();
        assert_eq!(forged, 1, "{text}");
    }

    #[test]
    fn a_listing_gives_each_key_its_own_access() {
        let mut second = key();
        second["id"] = json!("key_2");
        second["expires_at"] = json!("2030-01-01T00:00:00Z");
        second["permissions"] = json!([]);
        second["type_permissions"] = json!({});
        let text = listing(&json!({ "data": [key(), second], "next_cursor": null }));
        assert!(text.contains("key_1  Reader  tier library  no expiry\n  source reader-source"));
        assert!(text.ends_with(
            "  created 2026-10-01T09:00:00.000Z  last used 2026-10-19T12:30:00.000Z\n  No Access"
        ));
        assert_eq!(
            listing(&json!({ "data": [], "next_cursor": null })),
            "(none)"
        );
    }

    #[test]
    fn a_minted_key_keeps_its_plaintext_line_first() {
        let mut minted = key();
        minted["key"] = json!("marfa_k1_secret");
        let printed = minted_text(&minted);
        assert!(printed.starts_with("marfa_k1_secret\nkey key_1 (Reader);"));
        assert!(printed.ends_with("\n  Powers: Read the activity log"));
    }
}

#[cfg(test)]
mod profile_permission_tests {
    use super::*;

    fn applied(values: &[&str]) -> Result<Map<String, Value>, CliError> {
        let args = PermissionMapArgs {
            profile_permissions: values.iter().map(|value| value.to_string()).collect(),
            ..PermissionMapArgs::default()
        };
        let mut body = Map::new();
        args.apply(&mut body)?;
        Ok(body)
    }

    #[test]
    fn username_write_is_asked_for_by_name_and_an_unknown_field_or_level_is_refused() {
        let body = applied(&["*=write", "username=write"]).unwrap();
        assert_eq!(
            body["profile_permissions"],
            json!({ "*": "write", "username": "write" })
        );
        for wrong in ["age=read", "username=admin"] {
            match applied(&[wrong]) {
                Err(CliError::Invalid(message)) => assert_eq!(
                    message,
                    "profile permissions accept *, name, username, email, or avatar at read or write"
                ),
                other => panic!("{wrong} gave {other:?}"),
            }
        }
    }
}

#[cfg(test)]
mod claim_help_tests {
    use clap::Subcommand;

    use super::KeysCommand;

    #[test]
    fn the_help_of_keys_create_names_every_prefix_the_server_reserves() {
        let keys = KeysCommand::augment_subcommands(clap::Command::new("keys"));
        let help = keys
            .find_subcommand("create")
            .and_then(|create| create.get_long_about())
            .expect("keys create has a long help")
            .to_string();
        let words = help.split_whitespace().collect::<Vec<_>>().join(" ");
        for prefix in marfa_rules::plugin_connector::RESERVED_SOURCE_PREFIXES {
            assert!(
                words.contains(&format!("`{prefix}`")),
                "{prefix} in {words}"
            );
        }
    }
}

#[cfg(test)]
mod keychain_off_tests {
    use super::*;

    #[test]
    fn keeping_or_forgetting_a_key_is_refused_while_the_keychain_is_off() {
        credentials::turn_off();
        let remote = Remote::keyed("https://marfa.example", "marfa_k1_key").unwrap();
        for command in [KeysCommand::Keep, KeysCommand::Forget] {
            let outcome = run(command, &remote, &Printer { json: true }, &|_| {});
            assert!(
                matches!(&outcome, Err(CliError::Usage(message)) if message.contains("MARFA_API_KEY")),
                "{outcome:?}"
            );
        }
    }
}

#[cfg(test)]
mod expiry_text_tests {
    use super::*;

    #[test]
    fn an_expiry_is_written_to_the_second_and_stops_at_the_end_of_year_9999() {
        assert_eq!(
            format_instant(1_760_000_000, 3_600).unwrap(),
            "2025-10-09T09:53:20Z"
        );
        assert_eq!(
            format_instant(253_402_300_798, 1).unwrap(),
            "9999-12-31T23:59:59Z"
        );
        assert!(matches!(
            format_instant(253_402_300_799, 1),
            Err(CliError::Invalid(_))
        ));
    }
}
