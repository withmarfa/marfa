# Connectors

A connector is a program outside the server that has a connector registration: it registers under the key a connector host minted for an installed plugin's connector, heartbeats, reports its runs, holds its registration so that one process at a time replaces its state or writes its agreements, and keeps what it needs to resume on the instance. The connector's own key is the key its registration is under, which is the last key that registered it. An app or a script that acts with a key or through OAuth but has no registration is not a connector. A plugin's connector runs on a connector host, which mints that key, as `plugins.md` says.

A connector's inbound endpoints are `inbound-webhooks.md`'s. The error envelope and the codes are `errors.md`'s, and the settings named here are `instance.md`'s.

## Registering

A source has one registration, under one key at a time, and a later key for the source takes it over when it registers. Only the key a connector host minted for an installed plugin's connector registers. Local authority and app tokens register nothing, and an owner's browser session reaches no door this chapter states. `POST /connectors` judges the credential, the body, then whether a connector host minted the key.

### `connectors/register-created`

When the key a connector host minted for an installed plugin's connector whose source has no registration sends `POST /connectors` with a `name`, the server MUST answer `201` with the registration's `id`, `key_id`, `source`, `name`, `description`, `registered_at`, `updated_at`, `last_heartbeat_at`, `read_only_types`, `last_run`, `hold_expires_at` and `host_sandbox` as `plugins/host-sandbox-current` gives it.

**Tests:** `compliance/connectors.test.ts › registers the key as a connector and lists it`.

### `connectors/register-plugin-only`

If a working key that no connector host minted for an installed plugin's connector sends `POST /connectors`, then the server MUST answer `403 plugin_install_required`.

**Reason:** a connector is a plugin's connector, which the owner installs and assigns to a connector host, so a key made by hand has no plugin to register for. The server decides it on the key's standing in the write that registers, so a host's later mint, a removed plugin or a removed host leaves no key that registers.

**Tests:** `compliance/connector-codes.test.ts › refuses a working key no connector host minted, and registers it once a host mints its plugin's key`.

### `connectors/register-plugin-only-hint`

When the server answers `403 plugin_install_required`, the server MUST say in the message that a connector registers only through a plugin install and a connector host.

**Reason:** the connector's author reads the message, and it says how to fix the call.

**Tests:** `compliance/connector-codes.test.ts › refuses a working key no connector host minted, and registers it once a host mints its plugin's key`.

### `connectors/register-key-and-source`

When the server answers a registration, the server MUST give `key_id` as the id of the key that registered and `source` as that key's source.

**Tests:** `compliance/connectors.test.ts › registers the key as a connector and lists it`.

### `connectors/register-fresh-nulls`

While a registration has had no heartbeat or no run, the server MUST answer the field of what it has not had, `last_heartbeat_at` or `last_run`, as `null`.

**Tests:** `compliance/connectors.test.ts › registers the key as a connector and lists it`, `› lists none of a removed registration's runs under the next one its key makes`, `compliance/connector-session-token.test.ts › refuses an app's session token 403 on every door that admits the connector's key`.

### `connectors/register-name-bounds`

If `POST /connectors` names a `name` outside 1 to 200 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connectors.test.ts › refuses a name or a description outside the bounds`, `compliance/connector-codes.test.ts › leaves nothing behind when local authority, a name or a description is refused`.

### `connectors/register-name-missing`

If `POST /connectors` names no `name`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/declared-refusals.test.ts › is refused 400 missing_required_field, naming the field`, `compliance/connector-codes.test.ts › leaves nothing behind when local authority, a name or a description is refused`.

### `connectors/register-description-bounds`

If `POST /connectors` names a `description` of more than 2000 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connectors.test.ts › refuses a name or a description outside the bounds`, `compliance/connector-codes.test.ts › leaves nothing behind when local authority, a name or a description is refused`.

### `connectors/register-local-refused`

If local authority sends `POST /connectors`, then the server MUST answer `403 forbidden`.

**Reason:** a connector has a stable ordinary key of its own; local authority is not a connector identity.

**Tests:** `compliance/connectors.test.ts › refuses to register local authority`.

### `connectors/owner-session-ignored`

If a request to an operation this chapter states presents an owner's browser session cookie and no other credential, then the server MUST answer `401 unauthorized`.

**Reason:** the owner acts on connectors through a key or an app's access holding `connectors.manage`, so a cookie, which a web page can send without the owner's knowing which door it reaches, is ignored on every connector door this chapter states.

**Tests:** `compliance/connectors.test.ts › answers an owner session cookie 401 on every connector door, where the private socket keeps the owner's reach`.

### `connectors/register-token-refused`

If an access token an app holds sends `POST /connectors`, then the server MUST answer `403 forbidden`.

**Reason:** an access token is renewed on every refresh, so a registration keyed to one would be orphaned by the next.

**Tests:** `compliance/declared-refusals.test.ts › cannot register a connector`, `compliance/connector-session-token.test.ts › refuses an app's session token 403 on registration, leaving nothing registered`.

### `connectors/register-refused-nothing`

If the server refuses `POST /connectors`, then the server MUST NOT register the key that sent it.

**Tests:** `compliance/connector-codes.test.ts › leaves nothing behind when local authority, a name or a description is refused`, `compliance/connector-session-token.test.ts › refuses an app's session token 403 on registration, leaving nothing registered`, `compliance/connector-read-only.test.ts › refuses a malformed type identifier and registers nothing`, `› refuses more than 1,000 read_only_types and registers nothing`.

### `connectors/register-refused-no-audit`

If the server refuses `POST /connectors`, then the server MUST NOT record a `connector.register` audit entry for it.

**Tests:** `compliance/connector-codes.test.ts › leaves nothing behind when local authority, a name or a description is refused`.

### `connectors/register-repeat`

When the key a connector host minted for a source that has a registration sends `POST /connectors`, the server MUST answer `200` with the `id` of that registration.

**Tests:** `compliance/connectors.test.ts › registers once per key, updating on repeat`, `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/register-repeat-sets`

When the key a connector host minted for a source that has a registration sends `POST /connectors` with a `name` and a `description`, the server MUST replace the registration's name and description with them.

**Tests:** `compliance/connectors.test.ts › registers once per key, updating on repeat`, `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/register-repeat-no-description`

When the key a connector host minted for a source that has a registration sends `POST /connectors` with no `description`, the server MUST clear the registration's description.

**Reason:** a repeat is the new registration in full, so an omitted description is not kept from the old one.

**Tests:** `compliance/connectors.test.ts › clears the description when a key registers again without one`, `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/read-only-types-stored`

When `POST /connectors` names `read_only_types`, the server MUST answer the registration with `read_only_types` holding each type identifier it named once, in the order first named.

**Tests:** `compliance/connector-read-only.test.ts › stores the declared types, replaces them on a repeat and clears them when left out`.

### `connectors/read-only-types-unregistered`

When `POST /connectors` names in `read_only_types` a type identifier that names no registered type, the server MUST store it.

**Reason:** a connector may register before the types it writes do, and a declared type that no item carries marks no item read only.

**Tests:** `compliance/connector-read-only.test.ts › stores the declared types, replaces them on a repeat and clears them when left out`.

### `connectors/read-only-types-malformed`

If `POST /connectors` names in `read_only_types` a value that is not a type identifier (`types/id-grammar`), then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-read-only.test.ts › refuses a malformed type identifier and registers nothing`.

### `connectors/read-only-types-bounds`

If `POST /connectors` names more than 1,000 entries in `read_only_types`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-read-only.test.ts › refuses more than 1,000 read_only_types and registers nothing`.

### `connectors/read-only-types-repeat`

When the key a connector host minted for a source that has a registration sends `POST /connectors` with `read_only_types`, the server MUST replace the registration's `read_only_types` with them.

**Tests:** `compliance/connector-read-only.test.ts › stores the declared types, replaces them on a repeat and clears them when left out`, `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/read-only-types-cleared`

When the key a connector host minted for a source that has a registration sends `POST /connectors` with no `read_only_types`, the server MUST answer the registration's `read_only_types` as `[]`.

**Reason:** a repeat is the new registration in full, so a connector that stops holding a type read only says so by leaving it out.

**Tests:** `compliance/connector-read-only.test.ts › stores the declared types, replaces them on a repeat and clears them when left out`.

### `connectors/register-repeat-registered-at`

When the key a connector host minted for a source that has a registration sends `POST /connectors`, the server MUST keep the registration's `registered_at`.

**Tests:** `compliance/connectors.test.ts › registers once per key, updating on repeat`, `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/register-repeat-updated-at`

When the key a connector host minted for a source that has a registration sends `POST /connectors`, the server MUST set the registration's `updated_at` to the time on its own clock at the write.

**Tests:** `compliance/connectors.test.ts › registers once per key, updating on repeat`, `› stamps a repeat registration's updated_at with the server's clock at the write`, `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/register-concurrent`

When one key sends `POST /connectors` twice at once and its source has no registration, the server MUST answer one `201` and one `200`, both with the same `id`.

**Tests:** `compliance/connector-races.test.ts › answers one 201 and one 200, with one id, when a key registers twice at once`.

### `connectors/register-audited`

When a key registers, whether it is the first time or a repeat, the server MUST record a `connector.register` audit entry against the registration's id whose `details` carry the registration's `name` and whether the call created it as `created`.

**Tests:** `compliance/connectors.test.ts › audits every registration and a removal, not a heartbeat or a run`, `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/register-one-per-source`

The server MUST hold at most one registration for a source.

**Reason:** a connector host mints its connector a new key for each new version of its plugin, and the owner sees one connector and everything it ran, whichever key ran it.

**Tests:** `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`, `› keeps one registration as its connector moves to another host and its host is removed, and starts another once the plugin is installed again`.

### `connectors/register-takes-over`

When the key a connector host minted for a plugin's connector registers for a source whose registration is under another key, the server MUST answer the registration with its `key_id` as the ID of the key that registered.

**Reason:** a source is unique among live keys, so the other key has ended.

**Tests:** `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/register-takes-over-keeps`

When a key takes a registration over, the server MUST keep the registration's runs and its `last_heartbeat_at`.

**Tests:** `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/register-takes-over-hold`

When a key takes a registration over, the server MUST end the hold the registration has.

**Reason:** the process that took the hold has a key that ended, so it can neither renew the hold nor write under it.

**Tests:** `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/register-takes-over-twice`

When one key sends `POST /connectors` twice at once for a source whose registration is under another key, the server MUST answer both `200` with the `id` of that registration.

**Tests:** `compliance/connector-successor.test.ts › answers 200 twice with the source's registration when its next key registers twice at once`.

### `connectors/register-source-binding-atomic`

When a key registers a connector, the server MUST make its registration, or its taking over of one, and the registration audit entry visible as one all-or-nothing result.

**Tests:** `compliance/inbound-source-continuity.test.ts › survives an interrupted successor registration and a discarded committed reply on the same database`.

### `connectors/register-standing-rechecked`

If a registration key is revoked or expired before its waiting registration operation can write, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/inbound-source-continuity.test.ts › refuses registration when its key becomes %s while the writer is held`.

### `connectors/register-standing-no-write`

If a registration key is revoked or expired before its waiting registration operation can write, then the server MUST leave its source's registration and the registration audit history as they were.

**Tests:** `compliance/inbound-source-continuity.test.ts › refuses registration when its key becomes %s while the writer is held`.

## Reading registrations

`GET /connectors/{id}/runs` is held to the same reach as `GET /connectors/{id}`.

### `connectors/list-own-key`

When an ordinary key lacking `connectors.manage` sends `GET /connectors`, the server MUST list only the registration of its own key, and none when its key has none.

**Tests:** `compliance/connectors.test.ts › keeps registrations and runs to the own key or manager`.

### `connectors/list-connectors-manage-or-local`

When a caller authorized by `connectors.manage` or local authority sends `GET /connectors`, the server MUST list every registration.

**Tests:** `compliance/connectors.test.ts › keeps registrations and runs to the own key or manager`, `› registers the key as a connector and lists it`, `compliance/management-grants.test.ts › connectors.manage grants administration to keys and apps without connector identity`.

### `connectors/list-newest-first`

When the server lists registrations, the server MUST list the newest registration first.

**Tests:** `compliance/connectors.test.ts › registers the key as a connector and lists it`.

### `connectors/list-entry-fields`

When the server lists registrations, the server MUST give each entry its `key_id`, its key's `source`, its `last_heartbeat_at`, its `last_run` and its `hold_expires_at`.

**Tests:** `compliance/connectors.test.ts › registers the key as a connector and lists it`, `› lists runs newest first and names the last on the registration`, `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`.

### `connectors/list-whole`

When a credential sends `GET /connectors`, the server MUST answer the whole list with `next_cursor` `null`.

**Reason:** the operation takes no `limit` and no `cursor`.

**Tests:** `compliance/envelope.test.ts › answers a null cursor from every door that takes none`.

### `connectors/read-registration`

When the connector's own key or a caller authorized by `connectors.manage` or local authority sends `GET /connectors/{id}`, the server MUST answer `200` with the registration, as `POST /connectors` answers it.

**Tests:** `compliance/connectors.test.ts › keeps registrations and runs to the own key or manager`, `› registers the key as a connector and lists it`, `compliance/management-grants.test.ts › connectors.manage grants administration to keys and apps without connector identity`.

### `connectors/read-hidden`

If an ordinary key that is not the connector's own and lacks `connectors.manage` sends `GET /connectors/{id}` or `GET /connectors/{id}/runs`, then the server MUST answer `404 connector_not_found`.

**Tests:** `compliance/connector-codes.test.ts › answers another connector's delivery, endpoint and registration with the code of each, and marks and retires nothing`, `compliance/connectors.test.ts › keeps registrations and runs to the own key or manager`.

### `connectors/read-hidden-as-absent`

If an ordinary key that is not the connector's own and lacks `connectors.manage` sends `GET /connectors/{id}` or `GET /connectors/{id}/runs`, then the server MUST answer it exactly as it answers an id no registration carries.

**Reason:** a key learns nothing of another key's registrations from a refusal.

**Tests:** `compliance/connectors.test.ts › keeps registrations and runs to the own key or manager`, `compliance/connector-codes.test.ts › answers another connector's delivery, endpoint and registration with the code of each, and marks and retires nothing`.

### `connectors/unknown-id`

If a request to an operation under `/connectors/{id}` whose body and query fit the operation's declaration names an id no registration carries, then the server MUST answer `404 connector_not_found`.

**Reason:** a body or query that does not fit the declaration is refused first, as `connectors/order-body-before-registration` says.

**Tests:** `compliance/connectors.test.ts › answers 404 for an unknown connector, where a registered one answers`, `compliance/connector-check-order.test.ts › answers a registration that is not there 404 before the key's 403, on every door the key reaches`.

### `connectors/no-credential`

If a request to an operation under `/connectors` carries no credential and declares no `Content-Length` over the operation's cap, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/unauthenticated.test.ts › answers 401 unauthorized on each of them`.

### `connectors/feature-named`

The server MUST name `connectors` among the `features` that `GET /` answers.

**Tests:** `compliance/instance.test.ts › describes itself at the root`.

## Removing a registration

Removing a registration removes its inbound endpoints and deliveries, as `inbound-webhooks/endpoints-go-with-it` and `inbound-webhooks/deliveries-go-with-it` say.

### `connectors/delete-answer`

When the connector's own key or a caller authorized by `connectors.manage` or local authority sends `DELETE /connectors/{id}`, the server MUST answer `200` with `ok` `true`.

**Tests:** `compliance/connectors.test.ts › removes a registration for its own key or the manager, never another`.

### `connectors/delete-removes`

When the server answers `DELETE /connectors/{id}` with `200`, the server MUST answer `GET /connectors/{id}` for that id with `404` from then on.

**Tests:** `compliance/connectors.test.ts › removes a registration for its own key or the manager, never another`.

### `connectors/delete-other-refused`

If an ordinary key that is not the connector's own and lacks `connectors.manage` sends `DELETE /connectors/{id}`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connectors.test.ts › removes a registration for its own key or the manager, never another`.

### `connectors/delete-other-keeps`

If the server refuses `DELETE /connectors/{id}` to an ordinary key that is not the connector's own and lacks `connectors.manage`, then the server MUST keep the registration.

**Tests:** `compliance/connectors.test.ts › removes a registration for its own key or the manager, never another`.

### `connectors/delete-removes-runs`

When a registration is removed and its key registers again, the server MUST list none of the old registration's runs under the new one.

**Tests:** `compliance/connectors.test.ts › lists none of a removed registration's runs under the next one its key makes`.

### `connectors/delete-removes-hold`

When a registration is removed and its key registers again, the server MUST NOT carry the old registration's hold over to the new one.

**Tests:** `compliance/connectors.test.ts › carries no hold over from a removed registration to the next one its key makes`.

### `connectors/delete-keeps-state`

When a registration is removed, the server MUST keep the state document, the agreements and the purged links of its source.

**Reason:** they belong to the source, which a later key can register under.

**Tests:** `compliance/connector-purged-links.test.ts › keeps purged links through the plugin's removal for the source's next key, adds none while it is removed, and removes them with the source's state`, `compliance/connector-state.test.ts › clears what a removed registration left, through a later registration of its source`.

### `connectors/delete-concurrent`

When two requests remove one registration at once, the server MUST answer one `200` and one `404 connector_not_found`.

**Tests:** `compliance/connector-races.test.ts › answers one 200 and one 404, and audits once, when a registration is removed twice at once`.

### `connectors/delete-audited`

When the server removes a registration, the server MUST record a `connector.delete` audit entry against the registration's id whose `details` carry the registration's `name`.

**Tests:** `compliance/connectors.test.ts › audits every registration and a removal, not a heartbeat or a run`.

### `connectors/delete-audited-once`

When two requests remove one registration at once, the server MUST record one `connector.delete` audit entry for it.

**Tests:** `compliance/connector-races.test.ts › answers one 200 and one 404, and audits once, when a registration is removed twice at once`.

## A registration that outlives its key

Revoking a key removes nothing the connector registered, and nothing supervises a registration whose process can no longer reach it.

### `connectors/revoked-registration-stays`

When a key is revoked, the server MUST keep its registration, and until another key takes it over answer it to a caller authorized by `connectors.manage` or local authority with the `key_id`, `source` and `last_heartbeat_at` it had.

**Tests:** `compliance/connectors.test.ts › keeps a registration whose key was revoked, until the manager removes it`, `compliance/connector-codes.test.ts › answers 401 unauthorized to a revoked key on every door, and leaves its runs to the manager`, `compliance/connector-successor.test.ts › moves the source's one registration to the next key, with its runs and its heartbeat, renamed and without its hold`.

### `connectors/revoked-runs-stay`

When a key is revoked, the server MUST keep the runs its connector reported, and list them to a caller authorized by `connectors.manage` or local authority.

**Tests:** `compliance/connector-codes.test.ts › answers 401 unauthorized to a revoked key on every door, and leaves its runs to the manager`.

### `connectors/revoked-unauthorized`

If a revoked key sends a request to any operation under `/connectors` that declares no `Content-Length` over the operation's cap, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/connector-codes.test.ts › answers 401 unauthorized to a revoked key on every door, and leaves its runs to the manager`, `compliance/connectors.test.ts › keeps a registration whose key was revoked, until the manager removes it`, `compliance/connector-successor.test.ts › refuses the ended key every write to the registration its successor took over, and leaves what the successor has`.

### `connectors/revoked-changes-nothing`

If a revoked key sends a request to any operation under `/connectors`, then the server MUST leave the source's registration, its hold and its state document as they were.

**Tests:** `compliance/connector-successor.test.ts › refuses the ended key every write to the registration its successor took over, and leaves what the successor has`.

### `connectors/revoked-run-not-recorded`

If a revoked key sends `POST /connectors/{id}/runs`, then the server MUST NOT record a run.

**Tests:** `compliance/connector-codes.test.ts › answers 401 unauthorized to a revoked key on every door, and leaves its runs to the manager`.

## An access token an app holds

An access token is not a key, so no registration is made under one and none is the connector's own.

### `connectors/token-refused`

If an app token lacking `connectors.manage` sends any operation under `/connectors/{id}` other than `GET /connectors/{id}` and `GET /connectors/{id}/runs`, naming a registration that exists, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-session-token.test.ts › refuses an app's session token 403 on every door that admits the connector's key`.

### `connectors/token-refused-own-key`

If an app token sends `POST /connectors/{id}/heartbeat` or `POST /connectors/{id}/runs` naming a registered connector, then the server MUST answer `403 forbidden`.

**Reason:** a heartbeat and a report of a run are made under the key a registration is under, and a token is not a key.

**Tests:** `compliance/connector-session-token.test.ts › refuses an app's session token 403 on every door that admits the connector's key`.

### `connectors/token-refused-changes-nothing`

If the server refuses an access token on an operation under `/connectors/{id}`, then the server MUST leave the registration, its hold, its state document, its agreements, its endpoints and its deliveries as they were.

**Tests:** `compliance/connector-session-token.test.ts › refuses an app's session token 403 on every door that admits the connector's key`.

### `connectors/token-list-empty`

When an app token lacking `connectors.manage` sends `GET /connectors`, the server MUST answer `200` with an empty list.

**Tests:** `compliance/connector-session-token.test.ts › lists nothing to an app's session token, and hides a registration from it`.

### `connectors/token-hidden`

If an app token lacking `connectors.manage` sends `GET /connectors/{id}` or `GET /connectors/{id}/runs` for a registration, then the server MUST answer `404 connector_not_found`, as it answers an id no registration carries.

**Tests:** `compliance/connector-session-token.test.ts › lists nothing to an app's session token, and hides a registration from it`.

## A plugin connector's settings

A plugin's connector reads its settings, its secrets opened, from its own registration, except the refresh token and client secret a sign-in holds (`connectors/settings-refresh-token-withheld`, `connectors/settings-client-secret-withheld`). The owner sets them through `PATCH /plugins/{name}/connector/settings` (`plugins/settings-set`). `GET /connectors/{id}/settings` judges the credential, the registration, the caller's key, then the plugin.

### `connectors/settings-read`

When the key a connector host minted for a plugin's connector, and which the registration is under, sends `GET /connectors/{id}/settings`, the server MUST answer `200` with `plugin`, `settings` holding an entry for each setting the connector declares, in the order it declares them, with its `name`, `kind`, `secret`, `required`, `multiline`, `value`, `set` and `unreadable`, and `missing` as `plugins/settings-missing` says, where `multiline` is as `plugins/settings-list` says.

**Tests:** `compliance/connector-settings.test.ts › answers every setting with its secret opened to the connector's own key alone, 403 to the owner, an app and another connector's key, and 401 to the host's key`, `compliance/connector-settings.test.ts › answers multiline true for a text setting that declares it and false for every other, on both settings doors, and stores a value with line breaks as written`.

### `connectors/settings-secret-opened`

When the server answers `GET /connectors/{id}/settings`, the server MUST answer a secret setting's `value` as the value set for it, or `null` while none is set, unless `connectors/settings-refresh-token-withheld` or `connectors/settings-client-secret-withheld` names the setting.

**Tests:** `compliance/connector-settings.test.ts › answers every setting with its secret opened to the connector's own key alone, 403 to the owner, an app and another connector's key, and 401 to the host's key`.

### `connectors/settings-refresh-token-withheld`

Where the plugin's connector section declares `sign_in`, when the server answers `GET /connectors/{id}/settings`, the server MUST answer the setting that `token_setting` names with `value` `null`, and with `set` and `unreadable` as it would for any secret setting.

**Reason:** a connector host that leaks its secrets leaks only an access token that expires within the hour (`connectors/access-token-answer`), never the refresh token that makes more, and `set` still tells the connector whether its owner has signed in.

**Tests:** `compliance/connector-access-token.test.ts › answers a signed-in connector's own key no refresh token and no client secret, set true beside every other secret opened, and still answers an access token`.

### `connectors/settings-client-secret-withheld`

Where the plugin's connector section declares `sign_in`, when the server answers `GET /connectors/{id}/settings`, the server MUST answer the setting that `client_secret_setting` names with `value` `null`, and with `set` and `unreadable` as it would for any secret setting.

**Reason:** a connector host that leaks its secrets leaks only an access token that expires within the hour (`connectors/access-token-answer`), never the client secret that asks the provider for one, and `set` still tells the connector the owner has set it.

**Tests:** `compliance/connector-access-token.test.ts › answers a signed-in connector's own key no refresh token and no client secret, set true beside every other secret opened, and still answers an access token`.

### `connectors/settings-unreadable`

If the server cannot open the value stored for a secret setting when it answers `GET /connectors/{id}/settings`, then the server MUST answer the setting with `value` `null`, `set` `false` and `unreadable` `true`.

**Tests:** `compliance/connector-settings.test.ts › carries the settings in an archive, names each secret without its value, and after a restore onto another machine lists the secret unreadable, on the attention list and unset to the connector`.

### `connectors/settings-other-refused`

If a caller that is not the key the registration is under, such as another connector's key, a key holding `connectors.manage`, an app token or the private socket, sends `GET /connectors/{id}/settings` naming a registered connector, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-settings.test.ts › answers every setting with its secret opened to the connector's own key alone, 403 to the owner, an app and another connector's key, and 401 to the host's key`.

### `connectors/settings-unknown-connector`

If a caller sends `GET /connectors/{id}/settings` naming an ID no connector has, then the server MUST answer `404 connector_not_found`.

**Tests:** `compliance/connector-settings.test.ts › answers every setting with its secret opened to the connector's own key alone, 403 to the owner, an app and another connector's key, and 401 to the host's key`.

### `connectors/settings-standing-rechecked`

If the key a registration is under is revoked before its waiting `GET /connectors/{id}/settings` reads the settings, then the server MUST answer `401 unauthorized`.

**Reason:** a key a fresh mint, a move to another host or the plugin's removal revoked while the request waited holds no secret any longer.

**Tests:** `compliance/connector-settings.test.ts › refuses the connector's settings 401 when its key is revoked while the read waits`.

### `connectors/secret-not-answered`

The server MUST NOT include the value of a secret setting of a plugin's connector in an answer to any request other than `GET /connectors/{id}/settings` from the key `connectors/settings-read` names, refusals included.

**Reason:** the owner, an app holding `connectors.manage`, the private socket, a connector host's key and another connector's key are not trusted with a credential the owner gave one connector. The refresh token and client secret a sign-in holds are answered to no request at all (`connectors/settings-refresh-token-withheld`, `connectors/settings-client-secret-withheld`). Only the host a connector is assigned to mints the connector's own key (`plugins/host-mint-unassigned`, `keys-and-oauth/plugin-source-held`), and only an app whose owner signed in within fifteen minutes, or the private local command, gives a machine a host's key (`plugins/host-step-up-key`, `plugins/host-step-up-challenge`) or changes the code a connector runs or its sign-in once the plugin is installed (`plugins/code-step-up-key`, `plugins/code-step-up-challenge`).

**Tests:** `compliance/connector-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds a connector's secret, where a setting that is no secret is shown`, `› answers every setting with its secret opened to the connector's own key alone, 403 to the owner, an app and another connector's key, and 401 to the host's key`.

### `connectors/secret-audit-no-value`

The server MUST NOT include the value of a secret setting of a plugin's connector in an audit entry.

**Tests:** `compliance/connector-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds a connector's secret, where a setting that is no secret is shown`.

### `connectors/secret-not-logged`

The server MUST NOT write the value of a secret setting of a plugin's connector to its log or its standard error.

**Tests:** `compliance/connector-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds a connector's secret, where a setting that is no secret is shown`.

### `connectors/secret-not-archived`

The server MUST NOT put the value of a secret setting of a plugin's connector in an archive or a backup.

**Reason:** an archive and a backup leave the machine, and the key that would open a sealed value never does, so each names the secrets that were set (`archive/archive-connector-secret-named`) and holds none.

**Tests:** `compliance/connector-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds a connector's secret, where a setting that is no secret is shown`.

## A plugin connector's access token

A plugin's connector whose section declares `sign_in` gets a short-lived access token for its provider from `POST /connectors/{id}/access-token`, made from the refresh token its sign-in stored (`plugins/sign-in-token-stored`), so the connector never holds the refresh token. The server holds an access token in memory only, one for each plugin. The server judges the credential, the registration, the caller's key, the plugin and its `sign_in`, the stored refresh token, the client settings, then a sign-in the provider refused.

### `connectors/access-token-answer`

When the key a connector host minted for a plugin's connector, and which the registration is under, sends `POST /connectors/{id}/access-token`, and the owner has signed in, the server MUST answer `200` with `access_token`, `expires_at` at least five minutes after the answer, and `scopes` holding the scopes the provider reported.

**Reason:** the connector calls the provider with the access token, and the refresh token stays on the instance.

**Tests:** `compliance/connector-access-token.test.ts › answers the connector's own key an access token made from the stored refresh token, the owner's client ID and secret, with its expiry and the provider's scopes`.

### `connectors/access-token-no-scopes`

Where the provider reports no scopes for an access token, the server MUST answer `scopes` as an empty list.

**Tests:** `compliance/connector-access-token.test.ts › answers no scopes where the provider reports none`.

### `connectors/access-token-refresh-request`

When the server asks the provider for an access token, the server MUST send the provider's token address one `POST` with the form fields `grant_type` `refresh_token`, `refresh_token` as the sign-in stored it, and `client_id` and `client_secret` as the owner set them.

**Tests:** `compliance/connector-access-token.test.ts › answers the connector's own key an access token made from the stored refresh token, the owner's client ID and secret, with its expiry and the provider's scopes`.

### `connectors/access-token-reuse`

While the server holds an access token for a plugin that has more than five minutes left, when the connector sends `POST /connectors/{id}/access-token`, the server MUST answer the token it holds and send the provider nothing.

**Reason:** the provider is asked only when a token is needed, and a token the connector is handed is good for its stated time.

**Tests:** `compliance/connector-access-token.test.ts › reuses the token it holds while it has more than five minutes left, and refreshes once it has five minutes or less`.

### `connectors/access-token-renew`

When the access token the server holds for a plugin has five minutes or less left and the connector sends `POST /connectors/{id}/access-token`, the server MUST ask the provider for another.

**Tests:** `compliance/connector-access-token.test.ts › reuses the token it holds while it has more than five minutes left, and refreshes once it has five minutes or less`.

### `connectors/access-token-one-refresh`

When callers of one plugin's connector send `POST /connectors/{id}/access-token` while the server asks the provider for its access token, the server MUST send the provider one request and answer each caller the same token.

**Tests:** `compliance/connector-access-token.test.ts › makes one refresh for callers of one plugin that arrive together, and answers each the same token`.

### `connectors/access-token-drop-on-change`

If the plugin's client secret or its refresh token changes, then the server MUST NOT answer an access token it made from the earlier value.

**Reason:** a sign-in the owner replaced must not go on serving a token the old sign-in made.

**Tests:** `compliance/connector-access-token.test.ts › holds nothing for a sign-in whose client secret changed, and refreshes with the new one`, `› answers 503 changed_since_start to a refresh that began before a new sign-in finished, storing, auditing and holding nothing it carried`.

### `connectors/access-token-drop-on-removal`

When the server removes a plugin, the server MUST drop the access token it holds for the plugin's connector, so that a plugin installed again under the same name is answered `409 connector_not_signed_in` until its owner signs in.

**Tests:** `compliance/connector-access-token.test.ts › refuses a key that is revoked, drops what a removed plugin held, and gives a plugin installed again under its name no token until its owner signs in`.

### `connectors/access-token-rotated-stored`

When the provider answers a refresh with a new `refresh_token`, the server MUST seal it into the setting `token_setting` names, and use it for the next refresh.

**Tests:** `compliance/connector-access-token.test.ts › stores a refresh token the provider answers, audits the refresh by its word, and uses the new token for the next refresh`.

### `connectors/access-token-rotated-guard`

If the stored refresh token, the client settings or the setting `token_setting` names changed after the server sent a refresh and before the provider answered it, then the server MUST NOT store the refresh token that answer carried.

**Reason:** a sign-in the owner finished in between is newer than the answer, and storing the answer would undo it. A newer version of the plugin that names another token setting, or none, would hand the connector what the earlier setting holds.

**Tests:** `compliance/connector-access-token.test.ts › answers 503 changed_since_start to a refresh that began before a new sign-in finished, storing, auditing and holding nothing it carried`, `› answers 503 changed_since_start to a refresh whose newer version declares no sign-in, or names another token setting that holds the same refresh token, while the provider answers, storing, auditing and holding nothing it carried`.

### `connectors/access-token-rotated-kept`

If the provider answers a refresh with a new `refresh_token` that the plugin's token setting takes, and the plugin's token setting, refresh token and client settings have not changed since the server sent the refresh, then the server MUST store the new refresh token even where it answers the caller `401 unauthorized`, `404 connector_not_found` or `503 connector_sign_in_unavailable` with `details.reason` `unreadable_answer`.

**Reason:** a provider that rotates refresh tokens has cancelled the old one, so dropping the new one leaves the owner to sign in again.

**Tests:** `compliance/connector-access-token.test.ts › answers 401 to a refresh whose key was replaced while the provider answered, keeping the refresh token it rotated and auditing and holding nothing, and answers the new key from that token`, `› answers 404 connector_not_found to a refresh whose registration was deleted and made again under the same key, keeping the refresh token it rotated and auditing and holding nothing`, `› keeps the refresh token a provider rotated in an answer it refuses for its life, and asks with it after the wait`.

### `connectors/access-token-rotated-refused`

If the provider answers a refresh with a new `refresh_token` that is not text the plugin's token setting takes, and the plugin's token setting, refresh token and client settings have not changed since the server sent the refresh, then the server MUST answer `503 connector_sign_in_unavailable` with `details.reason` `unreadable_answer`.

**Reason:** the provider has cancelled the refresh token the server used and the server cannot keep its replacement, so it must not tell the connector the refresh went well. `plugins/sign-in-outcome-unreadable` says the same of the sign-in's own answer.

**Tests:** `compliance/connector-access-token.test.ts › answers 503 unreadable_answer to a refresh whose new refresh token the setting does not take, holding and auditing nothing, and answers one it takes`.

### `connectors/access-token-rotated-refused-nothing`

If the server answers a refresh as `connectors/access-token-rotated-refused` says, then the server MUST NOT hold the access token that answer carried or record a `connector.token_refreshed` audit entry for it.

**Tests:** `compliance/connector-access-token.test.ts › answers 503 unreadable_answer to a refresh whose new refresh token the setting does not take, holding and auditing nothing, and answers one it takes`.

### `connectors/access-token-changed-answer`

If the plugin's refresh token, client settings or the setting `token_setting` names changed after the server sent a refresh and before the provider answered it, then the server MUST answer `503 connector_sign_in_unavailable` with `details.reason` `changed_since_start` and `Retry-After` of `1`.

**Reason:** the answer was made from a sign-in the owner has since replaced, so no part of it is the connector's to use, and the next request asks the provider again with the new one.

**Tests:** `compliance/connector-access-token.test.ts › answers 503 changed_since_start to a refresh that began before a new sign-in finished, storing, auditing and holding nothing it carried`, `› answers 503 changed_since_start to a refresh whose newer version declares no sign-in, or names another token setting that holds the same refresh token, while the provider answers, storing, auditing and holding nothing it carried`.

### `connectors/access-token-changed-nothing`

If the server answers a refresh as `connectors/access-token-changed-answer` says, then the server MUST NOT hold the access token that answer carried or record an audit entry for it.

**Tests:** `compliance/connector-access-token.test.ts › answers 503 changed_since_start to a refresh that began before a new sign-in finished, storing, auditing and holding nothing it carried`, `› answers 503 changed_since_start to a refresh whose newer version declares no sign-in, or names another token setting that holds the same refresh token, while the provider answers, storing, auditing and holding nothing it carried`.

### `connectors/access-token-ended-answer`

If the key the registration is under is revoked, or its plugin is removed, after the server sent a refresh and before the provider answered it, then the server MUST answer `401 unauthorized`, whatever the provider answered.

**Reason:** the access decision is made on the state the answer commits, so a connector that was stopped while its refresh was in flight is not handed a token, and is not told what the provider said.

**Tests:** `compliance/connector-access-token.test.ts › answers 401 to a refresh whose plugin was removed while the provider answered, and stores, audits and holds nothing from it`, `› answers 401 to a refresh whose key was replaced while the provider answered, keeping the refresh token it rotated and auditing and holding nothing, and answers the new key from that token`, `› answers 401 to a refresh the provider refused after its plugin was removed, and marks and audits nothing`, `› answers 401 to a refresh the provider refused after its key was replaced, and still marks the sign-in it refused`, `› answers 401 to a refresh whose key was replaced or plugin removed while the provider failed, whatever the provider answered`.

### `connectors/access-token-registration-gone`

If the registration is deleted after the server sent a refresh and before the provider answered it, then the server MUST answer `404 connector_not_found`.

**Reason:** the connector asked about a registration that no longer exists, and the answer is the one a request made now would get.

**Tests:** `compliance/connector-access-token.test.ts › answers 404 connector_not_found to a refresh whose registration was deleted and made again under the same key, keeping the refresh token it rotated and auditing and holding nothing`.

### `connectors/access-token-ended-nothing`

If the server answers a refresh as `connectors/access-token-ended-answer` or `connectors/access-token-registration-gone` says, then the server MUST NOT hold the access token that answer carried or record a `connector.token_refreshed` audit entry for it.

**Tests:** `compliance/connector-access-token.test.ts › answers 401 to a refresh whose plugin was removed while the provider answered, and stores, audits and holds nothing from it`, `› answers 401 to a refresh whose key was replaced while the provider answered, keeping the refresh token it rotated and auditing and holding nothing, and answers the new key from that token`, `› answers 404 connector_not_found to a refresh whose registration was deleted and made again under the same key, keeping the refresh token it rotated and auditing and holding nothing`.

### `connectors/access-token-ended-refused-marked`

If the provider refuses a refresh as `connectors/access-token-refused` says, and the key the registration is under is revoked before the provider answered, and the plugin's sign-in has not changed since the server sent the refresh, then the server MUST mark the sign-in as refused as `connectors/access-token-refused-status` says.

**Reason:** the refusal is a fact about the sign-in, whoever asked, and the owner must learn of it.

**Tests:** `compliance/connector-access-token.test.ts › answers 401 to a refresh the provider refused after its key was replaced, and still marks the sign-in it refused`.

### `connectors/access-token-audited`

When the server answers `200` with an access token a refresh gave, the server MUST record one `connector.token_refreshed` audit entry against the plugin's name with `details.outcome` `rotated` when the answer carried a refresh token that replaced the stored one, and `refreshed` otherwise.

**Tests:** `compliance/connector-access-token.test.ts › stores a refresh token the provider answers, audits the refresh by its word, and uses the new token for the next refresh`.

### `connectors/access-token-not-signed-in`

If the connector sends `POST /connectors/{id}/access-token` and the plugin's settings hold no refresh token the server can read, then the server MUST answer `409 connector_not_signed_in` and send the provider nothing.

**Tests:** `compliance/connector-access-token.test.ts › asks the provider nothing for a connector the owner has not signed in, answers 409 for one that declares no sign-in or lacks a client setting, and asks once the owner signs in`, `› refuses a key that is revoked, drops what a removed plugin held, and gives a plugin installed again under its name no token until its owner signs in`.

### `connectors/access-token-not-declared`

If the connector sends `POST /connectors/{id}/access-token` and its plugin's connector declares no `sign_in`, then the server MUST answer `409 connector_sign_in_not_declared`.

**Tests:** `compliance/connector-access-token.test.ts › asks the provider nothing for a connector the owner has not signed in, answers 409 for one that declares no sign-in or lacks a client setting, and asks once the owner signs in`.

### `connectors/access-token-settings-missing`

If the connector sends `POST /connectors/{id}/access-token` and a setting `client_id_setting` or `client_secret_setting` names holds no value the server can read, then the server MUST answer `409 connector_sign_in_settings_missing` with `details.settings` naming each such setting.

**Tests:** `compliance/connector-access-token.test.ts › asks the provider nothing for a connector the owner has not signed in, answers 409 for one that declares no sign-in or lacks a client setting, and asks once the owner signs in`.

### `connectors/access-token-other-refused`

If a caller that is not the key the registration is under, such as another connector's key, a key holding `connectors.manage`, an app token or the private socket, sends `POST /connectors/{id}/access-token` naming a registered connector, then the server MUST answer `403 forbidden` and send the provider nothing.

**Reason:** the owner, an app and a connector host's key are not trusted with a credential the owner gave one connector.

**Tests:** `compliance/connector-access-token.test.ts › answers 403 forbidden to the owner, an app, the private socket and another connector's key, 401 to the host's key, 404 to an ID no connector has, and asks the provider nothing for them`.

### `connectors/access-token-host-key`

If the connector host's own key sends `POST /connectors/{id}/access-token`, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/connector-access-token.test.ts › answers 403 forbidden to the owner, an app, the private socket and another connector's key, 401 to the host's key, 404 to an ID no connector has, and asks the provider nothing for them`.

### `connectors/access-token-unknown`

If a caller sends `POST /connectors/{id}/access-token` naming an ID no connector has, then the server MUST answer `404 connector_not_found`.

**Tests:** `compliance/connector-access-token.test.ts › answers 403 forbidden to the owner, an app, the private socket and another connector's key, 401 to the host's key, 404 to an ID no connector has, and asks the provider nothing for them`.

### `connectors/access-token-revoked-key`

If the key a registration is under is revoked, then the server MUST answer its `POST /connectors/{id}/access-token` `401 unauthorized` and send the provider nothing.

**Tests:** `compliance/connector-access-token.test.ts › refuses a key that is revoked, drops what a removed plugin held, and gives a plugin installed again under its name no token until its owner signs in`.

### `connectors/access-token-refused`

When the provider answers a refresh with the `error` `invalid_grant`, `invalid_client` or `unauthorized_client`, the server MUST answer `409 connector_sign_in_required` with `details.reason` holding that word.

**Reason:** only the owner can mend a sign-in the provider refused, so the connector is told to wait for the owner and not to try again.

**Tests:** `compliance/connector-access-token.test.ts › marks the sign-in as needing the owner when the provider answers invalid_grant, invalid_client or unauthorized_client, on its status and on the attention list, and asks the provider no more until a new sign-in finishes`, `› answers a refusal that waited behind a refresh the provider refused without asking the provider again`.

### `connectors/access-token-refused-status`

When the provider refuses a sign-in as `connectors/access-token-refused` says, the server MUST answer `refused_reason` and `refused_at` of `GET /plugins/{name}/connector/sign-in` as the word and the time of the refusal until a new sign-in finishes or an update of the plugin clears it (`plugins/update-clears-refusal`).

**Tests:** `compliance/connector-access-token.test.ts › marks the sign-in as needing the owner when the provider answers invalid_grant, invalid_client or unauthorized_client, on its status and on the attention list, and asks the provider no more until a new sign-in finishes`.

### `connectors/access-token-refused-attention`

While the provider has refused a plugin's sign-in as `connectors/access-token-refused` says, when `GET /attention` completes its checks, the server MUST include one entry of kind `setting` whose `reference` is the plugin's name followed by `/connector/sign-in`.

**Reason:** the owner learns from the attention list that the connector waits for a new sign-in.

**Tests:** `compliance/connector-access-token.test.ts › marks the sign-in as needing the owner when the provider answers invalid_grant, invalid_client or unauthorized_client, on its status and on the attention list, and asks the provider no more until a new sign-in finishes`.

### `connectors/access-token-refused-no-ask`

While the provider has refused a plugin's sign-in as `connectors/access-token-refused` says, when the connector sends `POST /connectors/{id}/access-token`, the server MUST answer `409 connector_sign_in_required` and send the provider nothing.

**Reason:** a provider that has refused a sign-in is not asked again by a connector that retries.

**Tests:** `compliance/connector-access-token.test.ts › marks the sign-in as needing the owner when the provider answers invalid_grant, invalid_client or unauthorized_client, on its status and on the attention list, and asks the provider no more until a new sign-in finishes`, `› answers a refusal that waited behind a refresh the provider refused without asking the provider again`.

### `connectors/access-token-refused-cleared`

When a sign-in finishes for a plugin whose sign-in the provider refused, the server MUST clear the refusal, so that `refused_reason` and `refused_at` are `null`, the attention entry is gone and the next request for an access token asks the provider.

**Tests:** `compliance/connector-access-token.test.ts › marks the sign-in as needing the owner when the provider answers invalid_grant, invalid_client or unauthorized_client, on its status and on the attention list, and asks the provider no more until a new sign-in finishes`.

### `connectors/access-token-refused-audited`

When the provider refuses a sign-in as `connectors/access-token-refused` says, the server MUST record one `connector.token_refresh_failed` audit entry against the plugin's name with `details.outcome` holding that word and no other detail.

**Tests:** `compliance/connector-access-token.test.ts › marks the sign-in as needing the owner when the provider answers invalid_grant, invalid_client or unauthorized_client, on its status and on the attention list, and asks the provider no more until a new sign-in finishes`.

### `connectors/access-token-unavailable`

If the provider does not answer a refresh within the bound `plugins/sign-in-provider-slow` states, answers it with a status other than `200`, answers an error that is not one `connectors/access-token-refused` names, or gives no usable access token, then the server MUST answer `503 connector_sign_in_unavailable` with `details.reason` holding an outcome word, and `Retry-After` and `details.retry_after_seconds` holding the seconds to wait.

**Reason:** the connector keeps its sign-in and tries again, since the owner has nothing to mend.

**Tests:** `compliance/connector-access-token.test.ts › answers 503 connector_sign_in_unavailable with Retry-After for a provider that does not answer in time, marks nothing, and does not ask again within its short wait`, `› answers 503 for a provider that answers 5xx or an error that is not the owner's, with its outcome word, and marks nothing`, `› answers 503 for a provider nothing answers at, and marks nothing`.

### `connectors/access-token-unavailable-unmarked`

If the server answers `503 connector_sign_in_unavailable`, then the server MUST NOT mark the sign-in as refused, record an audit entry or add an attention entry.

**Reason:** a provider that is slow or down is not a sign-in the owner must redo.

**Tests:** `compliance/connector-access-token.test.ts › answers 503 connector_sign_in_unavailable with Retry-After for a provider that does not answer in time, marks nothing, and does not ask again within its short wait`, `› answers 503 for a provider that answers 5xx or an error that is not the owner's, with its outcome word, and marks nothing`, `› answers 503 for a provider nothing answers at, and marks nothing`.

### `connectors/access-token-backoff`

While the wait that a `503 connector_sign_in_unavailable` named in `Retry-After` has not passed, when the connector sends `POST /connectors/{id}/access-token`, the server MUST answer `503 connector_sign_in_unavailable` and send the provider nothing.

**Reason:** a connector that retries at once does not turn a provider's slow answer into a request for each retry.

**Tests:** `compliance/connector-access-token.test.ts › answers 503 connector_sign_in_unavailable with Retry-After for a provider that does not answer in time, marks nothing, and does not ask again within its short wait`.

### `connectors/access-token-life`

If the provider answers a refresh with an `expires_in` that is not a number of seconds from 300 to 86400, or one that, counted from when the server sent the request, leaves five minutes or less at the instant the write that holds the answer commits, then the server MUST answer `503 connector_sign_in_unavailable` with `details.reason` `unreadable_answer`.

**Reason:** `connectors/access-token-answer` promises more than five minutes, and the server reuses a token only while it has more than five minutes left, so a token that arrives with less is of no use to the connector. A write can wait behind others, so the life is counted where the write commits.

**Tests:** `compliance/connector-access-token.test.ts › answers 503 for a provider that answers 5xx or an error that is not the owner's, with its outcome word, and marks nothing`, `› answers 503 unreadable_answer to an answer with five minutes or less of life left when it arrives, counted from when the server asked, and answers one with more`, `› answers 503 unreadable_answer to an answer whose life ran down while its write waited behind another, and answers one released at once`.

### `connectors/access-token-provider-text`

The server MUST NOT include text the provider sent in a refresh in an answer, an audit entry or its log, other than an outcome word a statement from `plugins/sign-in-outcome-token-error` to `plugins/sign-in-outcome-changed` names.

**Tests:** `compliance/connector-access-token.test.ts › marks the sign-in as needing the owner when the provider answers invalid_grant, invalid_client or unauthorized_client, on its status and on the attention list, and asks the provider no more until a new sign-in finishes`, `› shows the access token nowhere but in its own answer: no other answer, audit entry, log line, archive or backup`.

### `connectors/access-token-not-shown`

The server MUST NOT include an access token, or a refresh token a refresh answered, in any answer other than the `200` of `connectors/access-token-answer`, in an audit entry, in its log or standard error, in an archive or in a backup.

**Reason:** an access token is good at the provider until it expires, and an archive or a backup leaves the machine.

**Tests:** `compliance/connector-access-token.test.ts › shows the access token nowhere but in its own answer: no other answer, audit entry, log line, archive or backup`.

## Heartbeats

A heartbeat says only that the process was alive at the time. What a stale one means is the reader's to decide.

### `connectors/heartbeat-recorded`

When the working key a connector is registered under sends `POST /connectors/{id}/heartbeat`, the server MUST answer `200` with `last_heartbeat_at` of that registration.

**Tests:** `compliance/connectors.test.ts › takes a heartbeat from the connector's key alone`.

### `connectors/heartbeat-clock`

When the server records a heartbeat, the server MUST give `last_heartbeat_at` as the time on its own clock.

**Tests:** `compliance/connector-codes.test.ts › stamps a heartbeat, a run's report and a receipt with its own clock`, `compliance/connectors.test.ts › takes a heartbeat from the connector's key alone`.

### `connectors/heartbeat-listed`

When the server has recorded a heartbeat, the server MUST give the registration that `last_heartbeat_at` when it answers the registration.

**Tests:** `compliance/connectors.test.ts › takes a heartbeat from the connector's key alone`.

### `connectors/heartbeat-other-refused`

If a caller that is not the working key the connector is registered under, such as another key, a key holding `connectors.manage`, an app token or the private socket, sends `POST /connectors/{id}/heartbeat` naming a registered connector, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-session-token.test.ts › refuses an app's session token 403 on every door that admits the connector's key`, `compliance/connector-direct-authority.test.ts › refuses private socket 403 on every own-key read and write`.

### `connectors/heartbeat-unknown-connector`

If a caller sends `POST /connectors/{id}/heartbeat` naming an ID no connector has, then the server MUST answer `404 connector_not_found`.

**Tests:** `compliance/connectors.test.ts › takes a heartbeat from the connector's key alone`, `compliance/connector-check-order.test.ts › answers 403 forbidden to another key and to the operator, and 404 connector_not_found to an ID nothing holds`.

### `connectors/heartbeat-refused-keeps`

If the server refuses `POST /connectors/{id}/heartbeat`, then the server MUST NOT move the `last_heartbeat_at` of any registration.

**Tests:** `compliance/connectors.test.ts › takes a heartbeat from the connector's key alone`.

### `connectors/heartbeat-no-hold`

When the server records a heartbeat, the server MUST NOT take the registration's hold for any process.

**Tests:** `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`.

### `connectors/heartbeat-no-audit`

When the server records a heartbeat, the server MUST NOT record an audit entry for it.

**Tests:** `compliance/connectors.test.ts › audits every registration and a removal, not a heartbeat or a run`.

## Runs

A run is what a connector reports of one pass of its work. The server keeps the last 100 of them for each registration.

A plugin's connector also names, as `run_requested_at`, the run request it acted on, which `plugins/run-cleared` reads. The server answers it on no run.

### `connectors/run-created`

When the working key a connector is registered under sends `POST /connectors/{id}/runs` with an `outcome`, a `started_at` and a `finished_at`, the server MUST answer `201` with the run's `id`, `connector_id`, `outcome`, `started_at`, `finished_at`, `summary`, `error` and `reported_at`.

**Tests:** `compliance/connectors.test.ts › records a run from the connector's key and refuses an outcome it does not know`.

### `connectors/run-optional-null`

When the connector's own key reports a run without a `summary` or without an `error`, the server MUST answer the one it left out as `null`.

**Tests:** `compliance/connectors.test.ts › records a run from the connector's key and refuses an outcome it does not know`.

### `connectors/run-reported-at`

When the server records a run, the server MUST give `reported_at` as the time on its own clock, whatever times the run names.

**Tests:** `compliance/connector-codes.test.ts › stamps a heartbeat, a run's report and a receipt with its own clock`.

### `connectors/run-outcome-values`

If a run names an `outcome` other than `succeeded` or `failed`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connectors.test.ts › records a run from the connector's key and refuses an outcome it does not know`.

### `connectors/run-outcome-missing`

If a run names no `outcome`, then the server MUST answer `400 missing_required_field` with `details.field` `outcome`.

**Tests:** `compliance/connectors.test.ts › names a missing outcome as missing_required_field, where a wrong one is a validation_error`.

### `connectors/run-time-missing`

If a run names no `started_at` or no `finished_at`, then the server MUST answer `400 missing_required_field` naming the missing field in `details.field`.

**Tests:** `compliance/connectors.test.ts › names a missing started_at or finished_at as missing_required_field`.

### `connectors/run-time-invalid`

If a run names a `started_at` or a `finished_at` that is not an RFC 3339 timestamp, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connectors.test.ts › records a run from the connector's key and refuses an outcome it does not know`.

### `connectors/run-time-year`

If a run names a `started_at` or a `finished_at` whose UTC year is outside 0000 to 9999, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connectors.test.ts › refuses a run time whose UTC year is outside 0000 to 9999, and takes the first and last instants`.

### `connectors/run-requested-at-invalid`

If a run names a `run_requested_at` that is neither `null` nor an RFC 3339 timestamp whose UTC year is between 0000 and 9999, then the server MUST answer `400 validation_error` with `details.field` `run_requested_at`.

**Tests:** `compliance/connector-control.test.ts › refuses a run report whose run_requested_at is not a timestamp, and clears nothing`.

### `connectors/run-finish-before-start`

If a run names a `finished_at` before its `started_at`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connectors.test.ts › records a run from the connector's key and refuses an outcome it does not know`, `› stores a run's times in UTC and compares them as instants`.

### `connectors/run-text-bounds`

If a run names a `summary` or an `error` of more than 2000 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connectors.test.ts › records a run from the connector's key and refuses an outcome it does not know`.

### `connectors/run-times-utc`

When the server records a run, the server MUST answer its `started_at` and `finished_at`, on the `201` and in `GET /connectors/{id}/runs`, in UTC at millisecond precision as `YYYY-MM-DDTHH:mm:ss.sssZ`, whatever offset or fraction of a second was sent.

**Reason:** every other time Marfa answers is in this one form, so a client that sorts or compares runs by text gets time order.

**Tests:** `compliance/connectors.test.ts › stores a run's times in UTC and compares them as instants`.

### `connectors/run-times-strict`

If a run names a `started_at` or a `finished_at` that lacks a zone, a time of day, the seconds or a `T`, or that writes hour `24` or an offset without its colon, then the server MUST answer `400 validation_error`; a lowercase `t` or `z`, which RFC 3339 section 5.6 allows, is none of these faults, and the run's times are answered in uppercase.

**Reason:** a client that sends `2026` or a time with no zone means something the server cannot know, and reading it as UTC records an instant nobody reported.

**Tests:** `compliance/connectors.test.ts › refuses a run time that is not strict RFC 3339`.

### `connectors/run-times-instants`

When the server decides whether a run's `finished_at` is before its `started_at`, the server MUST compare the two as instants.

**Tests:** `compliance/connectors.test.ts › stores a run's times in UTC and compares them as instants`.

### `connectors/run-other-refused`

If a caller that is not the working key the connector is registered under, such as another key, a key holding `connectors.manage`, an app token or the private socket, sends `POST /connectors/{id}/runs` naming a registered connector, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-session-token.test.ts › refuses an app's session token 403 on every door that admits the connector's key`, `compliance/connector-direct-authority.test.ts › refuses private socket 403 on every own-key read and write`.

### `connectors/run-unknown-connector`

If a caller sends `POST /connectors/{id}/runs` naming an ID no connector has, then the server MUST answer `404 connector_not_found`.

**Tests:** `compliance/connectors.test.ts › stores a run's times in UTC and compares them as instants`, `compliance/connector-check-order.test.ts › answers 403 forbidden to another key and to the operator, and 404 connector_not_found to an ID nothing holds`.

### `connectors/run-refused-not-recorded`

If the server refuses `POST /connectors/{id}/runs`, then the server MUST NOT record a run.

**Tests:** `compliance/connectors.test.ts › records a run from the connector's key and refuses an outcome it does not know`.

### `connectors/run-no-audit`

When the server records a run, the server MUST NOT record an audit entry for it.

**Tests:** `compliance/connectors.test.ts › audits every registration and a removal, not a heartbeat or a run`.

### `connectors/runs-own-key-manage-or-local`

When the connector's own key or a caller authorized by `connectors.manage` or local authority sends `GET /connectors/{id}/runs`, the server MUST list the runs of that registration.

**Tests:** `compliance/connectors.test.ts › keeps registrations and runs to the own key or manager`, `compliance/management-grants.test.ts › connectors.manage grants administration to keys and apps without connector identity`.

### `connectors/runs-newest-first`

When the server lists runs, the server MUST list them from the one it recorded last to the one it recorded first, whatever their `reported_at`.

**Reason:** a clock that ran ahead for a moment dates a run later than the runs reported after it, and the last run is what says whether the connector works.

**Tests:** `compliance/connectors.test.ts › lists runs newest first and names the last on the registration`, `compliance/connector-attention.test.ts › keeps, lists and judges a connector's runs in the order it reported them, though a clock that ran ahead dated some later`.

### `connectors/runs-limit-default`

When `GET /connectors/{id}/runs` names no `limit`, the server MUST list at most 50 runs.

**Tests:** `compliance/connectors.test.ts › keeps the last hundred runs`.

### `connectors/runs-limit-bounds`

If `GET /connectors/{id}/runs` names a `limit` that is not a whole number of 1 to 200, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/connector-codes.test.ts › refuses a limit outside 1 to 200 with validation_error on the runs, agreements and deliveries listings, and takes both ends`, `compliance/connectors.test.ts › keeps the last hundred runs`, `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`, `› $door takes its largest page and refuses a limit past it or a fraction`.

### `connectors/runs-paged`

When a `limit` cuts the list of runs short, the server MUST answer a `next_cursor` that reaches the rest.

**Tests:** `compliance/connectors.test.ts › lists runs newest first and names the last on the registration`.

### `connectors/runs-undeclared-key`

If `GET /connectors/{id}/runs` names a query key the operation does not declare, then the server MUST answer `400 validation_error` with the key in `details.unknown_parameters`.

**Reason:** a misspelled filter would otherwise answer every run, which reads as a filter that matched them all.

**Tests:** `compliance/connectors.test.ts › refuses a query key the runs listing does not declare`.

### `connectors/runs-capped-drop-earliest`

When a registration has 100 runs and a run is reported, the server MUST drop the run reported first, in the order of `connectors/runs-newest-first`.

**Tests:** `compliance/connectors.test.ts › keeps the last hundred runs`, `compliance/connector-attention.test.ts › keeps, lists and judges a connector's runs in the order it reported them, though a clock that ran ahead dated some later`.

### `connectors/last-run`

When the server answers a registration, the server MUST give `last_run` as the run reported last, in the order of `connectors/runs-newest-first`.

**Tests:** `compliance/connectors.test.ts › lists runs newest first and names the last on the registration`, `compliance/connector-attention.test.ts › keeps, lists and judges a connector's runs in the order it reported them, though a clock that ran ahead dated some later`.

## The hold

A hold is a lock a process takes under a name it chose, renews before it lapses, and gives up. Nothing watches it, so it lapses when the process stops renewing it.

### `connectors/hold-take`

When the connector's own key sends `POST /connectors/{id}/hold` with a `process` of 1 to 100 characters and no live hold names another process, the server MUST answer `200` with `expires_at`, `ttl_seconds` and `renewed`.

**Tests:** `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`, `› refuses a process outside its bounds`.

### `connectors/hold-window`

When the server takes or renews a hold, the server MUST give `expires_at` as its own clock plus the hold window of 180 seconds.

**Tests:** `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`, `› lets another process take a hold that lapsed, and takes its writes once it holds it`, `› stamps a renewed hold's expires_at as the server's clock at the renewal plus the window`.

### `connectors/hold-ttl`

When the server takes or renews a hold, the server MUST give `ttl_seconds` as the hold window in whole seconds, rounded up.

**Reason:** a process learns how long it holds without reading the server's clock, and is never told a window shorter than the real one.

**Tests:** `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`, `› tells a process whose hold lapsed that it did not renew it`.

### `connectors/hold-renew`

When the process that holds a live hold sends `POST /connectors/{id}/hold`, the server MUST set `expires_at` to the time on its own clock at the renewal plus the hold's window, and answer `renewed` `true`.

**Tests:** `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`, `› tells a process whose hold lapsed that it did not renew it`, `› stamps a renewed hold's expires_at as the server's clock at the renewal plus the window`.

### `connectors/hold-first-not-renewed`

When a process takes a hold nothing holds, the server MUST answer `renewed` `false`.

**Tests:** `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`, `› tells a process whose hold lapsed that it did not renew it`.

### `connectors/hold-lapsed-not-renewed`

When a process takes a hold after its own hold lapsed, the server MUST answer `renewed` `false`, whether or not another process held the registration in between.

**Reason:** a process answered `renewed` `false` while it believed it held the registration may have been displaced, and re-reads its state and agreements before it writes again.

**Tests:** `compliance/connector-state.test.ts › tells a process whose hold lapsed that it did not renew it`.

### `connectors/hold-live`

While a hold is live, the server MUST answer the registration's `hold_expires_at` as that hold's `expires_at`, on the registration's own read and in the list.

**Tests:** `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`.

### `connectors/hold-none`

While no process holds a live hold, because none was taken, it was released or it lapsed, the server MUST answer the registration's `hold_expires_at` as `null`.

**Tests:** `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`, `› releases the hold for its holder alone, and answers the same when there is nothing to release`, `› lets another process take a hold that lapsed, and takes its writes once it holds it`.

### `connectors/hold-no-heartbeat`

When the server takes or renews a hold, the server MUST NOT move the registration's `last_heartbeat_at`.

**Tests:** `compliance/connector-state.test.ts › takes and renews the hold for one process, and shows it on the registration`.

### `connectors/hold-held-by-other`

If the connector's own key sends `POST /connectors/{id}/hold` for a process while another process holds a live hold, then the server MUST answer `409 connector_held` with that hold's `expires_at` in `details.expires_at`.

**Tests:** `compliance/connector-state.test.ts › refuses a second process while the hold is live`, `› lets another process take a hold that lapsed, and takes its writes once it holds it`.

### `connectors/hold-held-keeps`

If the server refuses a take because another process holds a live hold, then the server MUST NOT move that hold.

**Tests:** `compliance/connector-state.test.ts › refuses a second process while the hold is live`.

### `connectors/hold-lapsed-taken`

When a hold's `expires_at` has passed, the server MUST let any process take the hold.

**Tests:** `compliance/connector-state.test.ts › lets another process take a hold that lapsed, and takes its writes once it holds it`.

### `connectors/hold-concurrent`

When two processes take a hold nothing holds at once, the server MUST answer one `200` and one `409 connector_held`.

**Tests:** `compliance/connector-races.test.ts › gives the hold to exactly one of two processes that take it at once`.

### `connectors/hold-process-bounds`

If `POST /connectors/{id}/hold` names a `process` outside 1 to 100 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a process outside its bounds`.

### `connectors/hold-process-missing`

If `POST /connectors/{id}/hold` names no `process`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/connector-state.test.ts › refuses a process outside its bounds`.

### `connectors/undeclared-body-field`

If a request to an operation under `/connectors` that takes a body passes the operation's credential and registration checks, with a body whose declared fields fit the declaration and that carries a top-level field the operation does not declare, then the server MUST answer `400 validation_error` with the field in `details.unknown_body_fields`.

**Reason:** a misspelled field would otherwise be dropped, and the request read as something it did not say.

**Tests:** `compliance/connector-codes.test.ts › refuses a body field it does not declare, on every connector and inbound operation that takes a body`, `compliance/connector-state.test.ts › refuses a top-level body field the hold, the state and the find doors do not declare`, `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/hold-refused-keeps`

If the server refuses a take with `400`, then the server MUST NOT take or move the hold.

**Tests:** `compliance/connector-state.test.ts › refuses a process outside its bounds`, `› refuses a top-level body field the hold, the state and the find doors do not declare`.

### `connectors/hold-other-refused`

If a caller other than the connector's own key, including an app token or a key holding `connectors.manage`, sends `POST /connectors/{id}/hold`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-state.test.ts › holds for the connector's own key alone`, `compliance/connector-direct-authority.test.ts › refuses private socket 403 on every own-key read and write`.

### `connectors/hold-other-keeps`

If the server refuses a take or a release to a key that is not the connector's own, then the server MUST NOT move the hold.

**Tests:** `compliance/connector-state.test.ts › holds for the connector's own key alone`.

### `connectors/release-answer`

When the connector's own key sends `DELETE /connectors/{id}/hold` with a `process` of 1 to 100 characters, the server MUST answer `200` with `ok` `true`, whether or not that process holds the hold.

**Tests:** `compliance/connector-state.test.ts › releases the hold for its holder alone, and answers the same when there is nothing to release`.

### `connectors/release-holder`

When the process that holds a live hold is named by `DELETE /connectors/{id}/hold`, the server MUST release the hold.

**Tests:** `compliance/connector-state.test.ts › releases the hold for its holder alone, and answers the same when there is nothing to release`.

### `connectors/release-other-keeps`

When `DELETE /connectors/{id}/hold` names a process that does not hold the hold, the server MUST leave the hold of the process that does.

**Tests:** `compliance/connector-state.test.ts › releases the hold for its holder alone, and answers the same when there is nothing to release`.

### `connectors/release-process-bounds`

If `DELETE /connectors/{id}/hold` names a `process` outside 1 to 100 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a process outside its bounds`.

### `connectors/release-process-missing`

If `DELETE /connectors/{id}/hold` names no `process`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/connector-state.test.ts › refuses a process outside its bounds`.

### `connectors/release-other-refused`

If a caller other than the connector's own key, including an app token or a key holding `connectors.manage`, sends `DELETE /connectors/{id}/hold`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-state.test.ts › holds for the connector's own key alone`, `compliance/connector-direct-authority.test.ts › refuses private socket 403 on every own-key read and write`.

## The state document

A state document is the JSON object a connector keeps on the instance to resume from. It belongs to the registration's source, not to the registration or its key.

### `connectors/state-empty`

While nothing has been written to a source's state document, the server MUST answer `GET /connectors/{id}/state` with `state` `{}`, and `updated_at`, `restored_at` and `restored_event_id` `null`.

**Tests:** `compliance/connector-state.test.ts › reads an empty state, and replaces it whole`.

### `connectors/state-replace`

When the connector's own key sends `PUT /connectors/{id}/state` with a `process` that holds a live hold and a `state` that is a JSON object, the server MUST replace the source's state document with it and answer the document with its `updated_at`.

**Tests:** `compliance/connector-state.test.ts › reads an empty state, and replaces it whole`, `› fences the state and the agreements to the process that holds the registration`.

### `connectors/state-updated-at`

When the server replaces a state document, the server MUST set its `updated_at` to the time on its own clock at the write.

**Tests:** `compliance/connector-state.test.ts › stamps a replaced state's updated_at with the server's clock at the write`.

### `connectors/state-restored`

When the server answers a source's state document that a restore stored, the server MUST answer as `restored_at` the time of that restore, and as `restored_event_id` the ID of the newest event in the log once the restore had written everything, or `0` where the log then held none.

**Reason:** a connector of a restored instance must not send its service what had waited in the archive, and must send what a person did since. It resumes the event stream from that ID, and every event the stream then sends was written after the restore, by a person, an app or the server itself, such as the `item.updated` for text it has since read from a restored file, or the events of a later restore that left the state as it was (`archive/restore-connector-state`).

**Tests:** `compliance/connector-restored-state.test.ts › answers the restore's time and an event ID that every event of the restore is at or before and every later one after`, `› marks a restore that brings a state and no items, and a stream resumed there sends what follows`, `› carries no mark in an archive, and answers a restore of a restored instance's archive with its own`.

### `connectors/state-not-restored`

While no restore stored a source's state document, the server MUST answer the document with `restored_at` and `restored_event_id` `null`.

**Tests:** `compliance/connector-restored-state.test.ts › answers null for both where no restore brought the state, whether or not one was written`.

### `connectors/state-restored-kept`

When `PUT /connectors/{id}/state` replaces a state document that a restore stored, the server MUST keep the document's `restored_at` and `restored_event_id`.

**Tests:** `compliance/connector-restored-state.test.ts › keeps the mark through a write of the state, a restart and a restore that skips the source, and ends it with a clear`.

### `connectors/state-restored-cleared`

When `DELETE /connectors/{id}/state` removes a state document that a restore stored, the server MUST answer `restored_at` and `restored_event_id` `null` for the source until a restore stores its state document again.

**Tests:** `compliance/connector-restored-state.test.ts › keeps the mark through a write of the state, a restart and a restore that skips the source, and ends it with a clear`.

### `connectors/state-keys-as-sent`

When the server keeps a state document, the server MUST answer it key for key as it was sent, a top-level `__proto__` key among the rest.

**Tests:** `compliance/connector-state.test.ts › keeps a top-level __proto__ key in the state and in a record as sent`.

### `connectors/record-keys-as-sent`

When the server keeps an agreement's `record`, the server MUST answer it key for key as it was sent, a top-level `__proto__` key among the rest.

**Tests:** `compliance/connector-state.test.ts › keeps a top-level __proto__ key in the state and in a record as sent`.

### `connectors/state-over-cap`

If `PUT /connectors/{id}/state` names a `state` of more than 512 KiB serialized in a body within the request cap, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a state over its cap and takes one at it`, `compliance/connector-bounds.test.ts › takes a state body of exactly the request cap, refuses a state over its own cap inside it, and answers 413 to one byte more`.

### `connectors/state-at-cap`

When `PUT /connectors/{id}/state` names a `state` of exactly 512 KiB serialized, the server MUST take it.

**Tests:** `compliance/connector-state.test.ts › refuses a state over its cap and takes one at it`.

### `connectors/state-body-over-cap`

If a body sent to `PUT /connectors/{id}/state` is larger than the state request cap of 1049211 bytes, then the server MUST answer `413 request_too_large`.

**Reason:** a state of more than 512 KiB serialized in a body within the request cap is the state's own refusal, `connectors/state-over-cap`, and a larger body is the cap's.

**Tests:** `compliance/connector-bounds.test.ts › takes a state body of exactly the request cap, refuses a state over its own cap inside it, and answers 413 to one byte more`, `› takes an agreements batch past the request cap, and one of exactly the bulk cap, and answers 413 to one byte more`.

### `connectors/state-body-at-cap`

When a body sent to `PUT /connectors/{id}/state` is exactly the state request cap of 1049211 bytes and names a `state` within its own cap, the server MUST take it.

**Tests:** `compliance/connector-bounds.test.ts › takes a state body of exactly the request cap, refuses a state over its own cap inside it, and answers 413 to one byte more`.

### `connectors/state-not-object`

If `PUT /connectors/{id}/state` names a `state` that is not a JSON object, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › reads an empty state, and replaces it whole`.

### `connectors/state-process-bounds`

If `PUT /connectors/{id}/state` names a `process` outside 1 to 100 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › reads an empty state, and replaces it whole`.

### `connectors/state-missing-field`

If `PUT /connectors/{id}/state` names no `process` or no `state`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/connector-state.test.ts › reads an empty state, and replaces it whole`.

### `connectors/state-refusal-keeps`

If the server refuses `PUT /connectors/{id}/state`, then the server MUST leave the state document as it was.

**Tests:** `compliance/connector-state.test.ts › reads an empty state, and replaces it whole`, `› refuses a state over its cap and takes one at it`, `› refuses a top-level body field the hold, the state and the find doors do not declare`, `compliance/connector-bounds.test.ts › takes a state body of exactly the request cap, refuses a state over its own cap inside it, and answers 413 to one byte more`.

### `connectors/state-own-key-only`

If a caller other than the connector's own key, including an app token or a key holding `connectors.manage`, sends `GET /connectors/{id}/state`, `PUT /connectors/{id}/state`, `POST /connectors/{id}/agreements`, `POST /connectors/{id}/agreements/lookup`, `GET /connectors/{id}/agreements` or `GET /connectors/{id}/agreements/purged`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-state.test.ts › keeps state and agreements to the connector's own key`, `compliance/connector-purged-links.test.ts › answers a purged link to its own connector's key alone, and lets no other connector clear it`, `compliance/connector-direct-authority.test.ts › refuses private socket 403 on every own-key read and write`.

### `connectors/state-other-keeps`

If the server refuses a key that is not the connector's own on an operation that reads or writes state or agreements, then the server MUST leave the state document and the agreements as they were.

**Tests:** `compliance/connector-state.test.ts › keeps state and agreements to the connector's own key`.

## Whose state it is

A source is the label a key is minted under. The keys that register for one source, one after the other, share a state document, agreements and purged links.

### `connectors/source-successor`

When a key minted under a source registers after the key that kept state under that source was revoked, the server MUST give it the same state document, the same agreements and the same purged links, whether it takes the revoked key's registration over or that registration was removed.

**Tests:** `compliance/connector-purged-links.test.ts › keeps purged links through the plugin's removal for the source's next key, adds none while it is removed, and removes them with the source's state`, `compliance/connector-state.test.ts › hands the state and the agreements to the next key with the same source`, `› clears what a removed registration left, through a later registration of its source`.

### `connectors/source-reads-apart`

When a connector of one source reads its state document, its agreements or its purged links, the server MUST NOT answer what a connector of another source kept.

**Tests:** `compliance/connector-purged-links.test.ts › answers a purged link to its own connector's key alone, and lets no other connector clear it`, `compliance/connector-state.test.ts › keeps each source's state and agreements apart`.

### `connectors/source-writes-apart`

When a connector of one source writes or clears its state document, its agreements or its purged links, the server MUST NOT change what a connector of another source kept.

**Tests:** `compliance/connector-purged-links.test.ts › answers a purged link to its own connector's key alone, and lets no other connector clear it`, `compliance/connector-state.test.ts › keeps each source's state and agreements apart`.

### `connectors/source-records-apart`

When two connectors of different sources each write an agreement for one item, the server MUST keep a record for each and answer each its own.

**Tests:** `compliance/connector-state.test.ts › keeps each source's state and agreements apart`.

## Clearing what a source kept

`DELETE /connectors/{id}/state` is the one operation under a registration's state that a caller authorized by `connectors.manage` or local authority reaches.

### `connectors/clear-answer`

When the connector's own key or a caller authorized by `connectors.manage` or local authority sends `DELETE /connectors/{id}/state`, the server MUST answer `200` with `ok` `true`.

**Tests:** `compliance/connector-state.test.ts › clears the state and the agreements for the own key or the manager, and audits it`.

### `connectors/clear-state`

When the connector's own key or a caller authorized by `connectors.manage` or local authority clears a registration's state, the server MUST remove the source's state document.

**Tests:** `compliance/connector-state.test.ts › clears the state and the agreements for the own key or the manager, and audits it`.

### `connectors/clear-agreements`

When the connector's own key or a caller authorized by `connectors.manage` or local authority clears a registration's state, the server MUST remove every agreement of the source.

**Tests:** `compliance/connector-state.test.ts › clears the state and the agreements for the own key or the manager, and audits it`.

### `connectors/clear-purged-links`

When the connector's own key or a caller authorized by `connectors.manage` or local authority clears a registration's state, the server MUST remove every purged link of the source.

**Tests:** `compliance/connector-purged-links.test.ts › keeps purged links through the plugin's removal for the source's next key, adds none while it is removed, and removes them with the source's state`.

### `connectors/clear-unfenced`

When the connector's own key or a caller authorized by `connectors.manage` or local authority clears a registration's state while a process holds a live hold, the server MUST clear it.

**Reason:** a clear names no process, so no hold fences it.

**Tests:** `compliance/connector-state.test.ts › clears the state and the agreements for the own key or the manager, and audits it`, `› hands the state and the agreements to the next key with the same source`.

### `connectors/clear-manage-or-local-whole-source`

When a caller authorized by `connectors.manage` or local authority clears a registration's state, the server MUST remove the whole store of its source, whichever key wrote it.

**Tests:** `compliance/connector-state.test.ts › hands the state and the agreements to the next key with the same source`.

### `connectors/clear-after-removal`

When a key registers under a source whose earlier registration was removed and a caller authorized by `connectors.manage` or local authority clears through the new registration, the server MUST remove what the earlier registration left.

**Reason:** the store belongs to the source, whichever registration wrote it. Until a key registers, `DELETE /connectors/kept/{source}` clears it (`connectors/kept-clear`).

**Tests:** `compliance/connector-state.test.ts › clears what a removed registration left, through a later registration of its source`.

### `connectors/clear-other-refused`

If an ordinary key that is not the connector's own and lacks `connectors.manage` sends `DELETE /connectors/{id}/state`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-state.test.ts › clears the state and the agreements for the own key or the manager, and audits it`.

### `connectors/clear-other-keeps`

If the server refuses `DELETE /connectors/{id}/state` to an ordinary key that is not the connector's own and lacks `connectors.manage`, then the server MUST keep the state document and the agreements.

**Tests:** `compliance/connector-state.test.ts › clears the state and the agreements for the own key or the manager, and audits it`.

### `connectors/clear-audited`

When the server clears a registration's state, the server MUST record a `connector_state.delete` audit entry against the registration the request named, under the key that cleared it.

**Tests:** `compliance/connector-state.test.ts › clears the state and the agreements for the own key or the manager, and audits it`, `› hands the state and the agreements to the next key with the same source`.

### `connectors/clear-audit-details`

When the server records a `connector_state.delete` audit entry, the server MUST carry the `source`, whether a state document went as `state`, the number of agreements removed as `agreements` and the number of purged links removed as `purged_links` in its `details`.

**Tests:** `compliance/connector-purged-links.test.ts › keeps purged links through the plugin's removal for the source's next key, adds none while it is removed, and removes them with the source's state`, `compliance/connector-state.test.ts › clears the state and the agreements for the own key or the manager, and audits it`, `› goes with a purged item`.

## What a source with no registration keeps

A plugin's removal deletes its connector's registration and keeps what the connector's source holds (`plugins/remove-connector-keeps`), and a restore can bring the records of a source whose plugin the instance never had. `GET /connectors/kept` lists such sources, and `DELETE /connectors/kept/{source}` clears one.

### `connectors/kept-list`

When a caller authorized by `connectors.manage` or local authority sends `GET /connectors/kept`, the server MUST answer each source that keeps a state document, an agreement or a purged link and that no registration names, and no other source, ordered by code, in one page whose `next_cursor` is `null`.

**Reason:** an owner who removed a plugin long ago does not remember its connector's source.

**Tests:** `compliance/connector-kept.test.ts › is listed with what it keeps and cleared whole, so an archive carries none of it, and its items, its name and another source stay`, `› is listed and cleared where it keeps purged links alone, and a second clear answers 404`, `› is listed and cleared with no plugin of it here, whatever characters its code holds`, `› is refused once a connector registers between the list and the clear, naming the registration, which clears it`.

### `connectors/kept-list-entry`

When the server lists a source at `GET /connectors/kept`, the server MUST answer its `source`, `state` saying whether it keeps a state document, `agreements` counting its agreements, `purged_links` counting its purged links, and as `plugin` the name of the installed plugin whose connector holds the source, or `null` where none does.

**Tests:** `compliance/connector-kept.test.ts › is listed with what it keeps and cleared whole, so an archive carries none of it, and its items, its name and another source stay`, `› is listed and cleared where it keeps purged links alone, and a second clear answers 404`, `› is cleared while its plugin is installed and its connector has not registered, and says which plugin`.

### `connectors/kept-refused`

If a caller that `connectors.manage` or local authority does not authorize, the connector's own key among them, sends `GET /connectors/kept` or `DELETE /connectors/kept/{source}`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`.

**Reason:** the refusal is the same whether or not the source keeps anything or a registration names it, so it does not tell the caller that the source exists.

**Tests:** `compliance/connector-kept.test.ts › takes connectors.manage of a key, an app and the private socket, and refuses every other credential alike whether or not the source keeps anything`.

### `connectors/kept-source-path`

The server MUST take the source code of `DELETE /connectors/kept/{source}` from the `source` path segment, percent-decoded.

**Reason:** a valid code can hold `/`, `?` or `#`, or be `state` or `agreements`.

**Tests:** `compliance/connector-kept.test.ts › is listed and cleared with no plugin of it here, whatever characters its code holds`.

### `connectors/kept-source-code`

If a caller authorized by `connectors.manage` or local authority sends `DELETE /connectors/kept/{source}` with a code that `keys-and-oauth/source-code-length` does not admit, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-kept.test.ts › refuses 400 a code no source can have`.

### `connectors/kept-clear`

When a caller authorized by `connectors.manage` or local authority sends `DELETE /connectors/kept/{source}` for a source that keeps a state document, an agreement or a purged link and that no registration names, the server MUST remove the source's state document, every agreement of the source and every purged link of the source.

**Reason:** what a removed plugin's connector leaves can hold data from its service, and every archive that a caller with `connectors.manage` exports carries it.

**Tests:** `compliance/connector-kept.test.ts › is listed with what it keeps and cleared whole, so an archive carries none of it, and its items, its name and another source stay`, `› is listed and cleared where it keeps purged links alone, and a second clear answers 404`, `› is listed and cleared with no plugin of it here, whatever characters its code holds`.

### `connectors/kept-clear-answer`

When the server clears a source at `DELETE /connectors/kept/{source}`, the server MUST answer `200` with the source as `GET /connectors/kept` lists it, its `state`, `agreements` and `purged_links` saying what the clear removed.

**Tests:** `compliance/connector-kept.test.ts › is listed with what it keeps and cleared whole, so an archive carries none of it, and its items, its name and another source stay`, `› is listed and cleared where it keeps purged links alone, and a second clear answers 404`, `› is listed and cleared with no plugin of it here, whatever characters its code holds`, `› is cleared while its plugin is installed and its connector has not registered, and says which plugin`.

### `connectors/kept-clear-installed`

While a plugin is installed whose connector holds a source and has no registration, the server MUST clear the source at `DELETE /connectors/kept/{source}` as it clears one no installed plugin holds.

**Reason:** a connector registers only once a host runs it, so after a restore, or with no host, its plugin has no registration to clear the state through. The answer's `plugin` says that the plugin is installed.

**Tests:** `compliance/connector-kept.test.ts › is cleared while its plugin is installed and its connector has not registered, and says which plugin`.

### `connectors/kept-clear-registered`

If a caller authorized by `connectors.manage` or local authority sends `DELETE /connectors/kept/{source}` for a source that a registration names, then the server MUST answer `409 connector_source_held` with `details.source` and the registration's ID as `details.connector_id`, and remove nothing.

**Reason:** `DELETE /connectors/{id}/state` clears that source, and names the connector it stops from going on where it was.

**Tests:** `compliance/connector-kept.test.ts › is refused once a connector registers between the list and the clear, naming the registration, which clears it`, `› is decided on the state the write commits, for a clear held while a connector registers`.

### `connectors/kept-clear-committed`

When a connector registers while a `DELETE /connectors/kept/{source}` for its source waits, the server MUST decide whether a registration names the source on the state the write commits.

**Reason:** a connector that has just registered reads what its source keeps, and loses none of it to a clear asked for before it came.

**Tests:** `compliance/connector-kept.test.ts › is decided on the state the write commits, for a clear held while a connector registers`.

### `connectors/kept-clear-none`

If a caller authorized by `connectors.manage` or local authority sends `DELETE /connectors/kept/{source}` for a source that keeps no state document, no agreement and no purged link and that no registration names, then the server MUST answer `404 source_not_found`.

**Tests:** `compliance/connector-kept.test.ts › is listed and cleared where it keeps purged links alone, and a second clear answers 404`, `› takes connectors.manage of a key, an app and the private socket, and refuses every other credential alike whether or not the source keeps anything`, `› refuses 400 a code no source can have`.

### `connectors/kept-clear-keeps`

When the server clears a source at `DELETE /connectors/kept/{source}`, the server MUST keep the source's items, its name and mark, and what every other source keeps.

**Reason:** the items stay, but the source no longer keeps a connector's records, so unless a plugin or a key of a registration holds it, its items count as the owner's to another connector's mapping (`plugins/reach-owner-source`).

**Tests:** `compliance/connector-kept.test.ts › is listed with what it keeps and cleared whole, so an archive carries none of it, and its items, its name and another source stay`.

### `connectors/kept-clear-afresh`

When a connector registers under a source that was cleared at `DELETE /connectors/kept/{source}`, the server MUST answer it an empty state document with `restored_at` and `restored_event_id` `null`, and none of the agreements and purged links the source kept.

**Reason:** the connector starts from nothing, so it can send or bring in everything again.

**Tests:** `compliance/connector-kept.test.ts › starts from nothing when its plugin is installed again after the clear`.

### `connectors/kept-clear-audited`

When the server clears a source at `DELETE /connectors/kept/{source}`, the server MUST record a `connector_state.delete` audit entry whose `resource_type` is `source` and whose `resource_id` is the source, with the `details` that `connectors/clear-audit-details` states.

**Tests:** `compliance/connector-kept.test.ts › is listed with what it keeps and cleared whole, so an archive carries none of it, and its items, its name and another source stay`.

## A vendor entry a purge left a tombstone for

A tombstone records the link and the natural key of a purged item, with the `settled_at` a connector reads at `POST /items/lookup` (`items/tombstone`). The statements here say what the server does with a write for a vendor entry that a tombstone records.

### `connectors/tombstone-write-accepted`

When a key sends `POST /items` for an item that holds a link or natural key a tombstone records, the server MUST answer `201` with a new item, whatever the tombstone's `settled_at`.

**Reason:** the decision to write a vendor entry belongs to the connector, which reads the tombstone at `POST /items/lookup`. The server compares no time and refuses nothing a tombstone names, and the new item takes the place of the tombstone (`items/tombstone-cleared`).

**Tests:** `compliance/connector-tombstones.test.ts › is written as a new item, whether the tombstone's settled_at is the purge time or moved past it`.

## Writing agreements

An agreement is a connector's record of what it and its vendor last agreed about one item, one for each item and source. Beside the `record`, which the server never reads inside, it can hold a `link`: the ID of the item's record at the service, which is all the server keeps of the agreement once the item is purged. Writing one announces nothing and leaves the item alone.

### `connectors/agreements-written`

When the connector's own key sends `POST /connectors/{id}/agreements` with a `process` that holds a live hold, the server MUST answer `200` with `written`, `cleared` and `skipped`.

**Tests:** `compliance/connector-state.test.ts › writes and clears agreements, skipping an id it cannot hold`.

### `connectors/agreements-set`

When `POST /connectors/{id}/agreements` names an item in `set` with its `waiting`, its `record` and, where it holds one, its `link`, the server MUST replace that item's agreement with them, holding no link where `set` leaves `link` out or names `null`.

**Tests:** `compliance/connector-purged-links.test.ts › answers an agreement's link, and once its item is purged keeps the item's ID, the link and the time, and nothing of an agreement with no link`, `› takes a link of 1 to 16384 characters, or none, and refuses any other and one that holds a NUL, writing nothing`, `compliance/connector-state.test.ts › writes and clears agreements, skipping an id it cannot hold`.

### `connectors/agreements-clear`

When `POST /connectors/{id}/agreements` names an item in `clear`, the server MUST remove that item's agreement.

**Tests:** `compliance/connector-state.test.ts › writes and clears agreements, skipping an id it cannot hold`.

### `connectors/agreements-skip-absent`

If an id in `set` names no stored item, or an id in `clear` names neither a stored item nor one whose purged link the server keeps for the source, then the server MUST name it in `skipped`, the ids from `set` before those from `clear`, each in the order named, and not refuse the batch.

**Tests:** `compliance/connector-state.test.ts › writes and clears agreements, skipping an id it cannot hold`, `› refuses a batch over its caps and writes nothing`, `› lists skipped set ids before skipped clear ids, whatever order the body names them`.

### `connectors/agreements-skip-unreadable`

If an id in `set` or `clear` names an item whose type the key's type map does not read, other than as `plugins/reach-agreements-own`, `plugins/reach-former-agreements` or `plugins/reach-owner-read` lets it, then the server MUST skip it as it skips an id that names no stored item.

**Tests:** `compliance/connector-state.test.ts › writes and clears agreements, skipping an id it cannot hold`, `› leaves an item the key no longer reads out of its reads and its clears`, `compliance/connector-reach.test.ts › sets, looks up, lists and clears the agreement of its own item on the former target type while a rewrite is open, keeps it through its move, skips it once the request is cleared, and answers it again once the kind is mapped back`.

### `connectors/agreements-trashed`

When an id in `set` or `clear` names a trashed item, the server MUST write or clear its agreement as it does a live item's.

**Tests:** `compliance/connector-state.test.ts › writes and clears agreements, skipping an id it cannot hold`.

### `connectors/agreements-set-cap`

If `POST /connectors/{id}/agreements` names more than 500 entries in `set`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/agreements-clear-cap`

If `POST /connectors/{id}/agreements` names more than 500 ids in `clear`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/agreements-batch-at-cap`

When `POST /connectors/{id}/agreements` names 500 entries in `set` or 500 ids in `clear`, the server MUST take the batch.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/agreements-record-cap`

If an entry of `set` names a `record` of more than 16 KiB serialized, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/agreements-record-at-cap`

When an entry of `set` names a `record` of exactly 16 KiB serialized, the server MUST take it.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/agreements-record-object`

If an entry of `set` names a `record` that is not a JSON object, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/agreements-link-bounds`

If an entry of `set` names a `link` that is neither `null` nor a string of 1 to 16384 characters with no U+0000 among them, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-purged-links.test.ts › takes a link of 1 to 16384 characters, or none, and refuses any other and one that holds a NUL, writing nothing`.

### `connectors/agreements-waiting-boolean`

If an entry of `set` names a `waiting` that is not a boolean, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/agreements-named-twice`

If `POST /connectors/{id}/agreements` names one item twice, within `set` or `clear` or across the two, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/agreements-item-id-bounds`

If `POST /connectors/{id}/agreements` names an `item_id` or an id in `clear` outside 1 to 200 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses an item id outside 1 to 200 characters in a batch of agreements, and takes one at both ends`.

### `connectors/agreements-process-bounds`

If `POST /connectors/{id}/agreements` names a `process` outside 1 to 100 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a process outside 1 to 100 characters on a write of agreements, whether or not it holds the connector`.

### `connectors/agreements-missing-field`

If `POST /connectors/{id}/agreements` names no `process`, or an entry of `set` names no `item_id`, `waiting` or `record`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/agreements-refusal-keeps`

If the server refuses `POST /connectors/{id}/agreements` with `400`, then the server MUST write and clear no agreement of the batch.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`, `compliance/connector-check-order.test.ts › answers a state or a batch the door refuses 400 before the fence's 409`.

### `connectors/agreements-body-past-request-cap`

When `POST /connectors/{id}/agreements` carries a body larger than the request cap and no larger than the bulk cap, the server MUST take the batch.

**Reason:** a batch of 500 records of 16 KiB is larger than the request cap, and the bulk cap, 16777216 bytes unless `max_bulk_request_bytes` names another, is the one this operation has.

**Tests:** `compliance/connector-bounds.test.ts › takes an agreements batch past the request cap, and one of exactly the bulk cap, and answers 413 to one byte more`.

### `connectors/agreements-body-at-bulk-cap`

When `POST /connectors/{id}/agreements` carries a body of exactly the bulk cap, the server MUST take the batch.

**Tests:** `compliance/connector-bounds.test.ts › takes an agreements batch past the request cap, and one of exactly the bulk cap, and answers 413 to one byte more`.

### `connectors/agreements-body-over-bulk-cap`

If `POST /connectors/{id}/agreements` carries a body larger than the bulk cap, then the server MUST answer `413 request_too_large`.

**Tests:** `compliance/connector-bounds.test.ts › takes an agreements batch past the request cap, and one of exactly the bulk cap, and answers 413 to one byte more`.

### `connectors/agreements-silent-live`

When the server writes or clears an agreement, the server MUST NOT announce it on the event stream.

**Tests:** `compliance/connector-state.test.ts › writes an agreement without touching the item or announcing it`.

### `connectors/agreements-silent-replay`

When the server writes or clears an agreement, the server MUST NOT carry it in a replay from a cursor taken before the write.

**Tests:** `compliance/connector-state.test.ts › writes an agreement without touching the item or announcing it`.

### `connectors/agreements-keep-updated-at`

When the server writes or clears an agreement, the server MUST keep the item's `updated_at`.

**Tests:** `compliance/connector-state.test.ts › writes an agreement without touching the item or announcing it`.

### `connectors/agreements-keep-version`

When the server writes or clears an agreement, the server MUST keep the item's `version`.

**Tests:** `compliance/connector-state.test.ts › writes an agreement without touching the item or announcing it`.

### `connectors/agreements-trash-keeps`

When an item is trashed, the server MUST keep its agreement.

**Tests:** `compliance/connector-state.test.ts › goes with a purged item`.

### `connectors/agreements-purge-removes`

When an item is purged, the server MUST remove its agreement, with its `waiting` and its `record`.

**Reason:** a record is the connector's own and can hold what the item held, so nothing of it outlives the item. The `link` alone stays, as a purged link (`connectors/purged-link-kept`).

**Tests:** `compliance/connector-purged-links.test.ts › answers an agreement's link, and once its item is purged keeps the item's ID, the link and the time, and nothing of an agreement with no link`, `compliance/connector-state.test.ts › goes with a purged item`.

## Reading agreements

### `connectors/lookup-answer`

When the connector's own key sends `POST /connectors/{id}/agreements/lookup` with 1 to 500 `item_ids`, the server MUST answer `200` with `data` holding the agreement of each named item that has one.

**Tests:** `compliance/connector-state.test.ts › writes and clears agreements, skipping an id it cannot hold`, `› finds agreements by item and lists the waiting ones a page at a time`.

### `connectors/lookup-once-in-order`

When `POST /connectors/{id}/agreements/lookup` names an item more than once, the server MUST answer its agreement once, in the order the item was first named.

**Tests:** `compliance/connector-state.test.ts › answers each item a lookup names once, in the order it was first named`.

### `connectors/lookup-fields`

When the server answers an agreement, the server MUST give its `item_id`, `waiting`, `record`, `link` and `updated_at`, with `link` `null` where it holds none.

**Tests:** `compliance/connector-purged-links.test.ts › answers an agreement's link, and once its item is purged keeps the item's ID, the link and the time, and nothing of an agreement with no link`, `compliance/connector-state.test.ts › writes and clears agreements, skipping an id it cannot hold`.

### `connectors/lookup-no-cursor`

When the server answers `POST /connectors/{id}/agreements/lookup`, the server MUST answer no `next_cursor`.

**Tests:** `compliance/connector-state.test.ts › writes and clears agreements, skipping an id it cannot hold`.

### `connectors/lookup-bounds`

If `POST /connectors/{id}/agreements/lookup` names fewer than 1 or more than 500 `item_ids`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/lookup-item-id-bounds`

If `POST /connectors/{id}/agreements/lookup` names an id in `item_ids` outside 1 to 200 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › refuses an item id outside 1 to 200 characters in a lookup, and takes one at both ends`.

### `connectors/lookup-missing`

If `POST /connectors/{id}/agreements/lookup` names no `item_ids`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/connector-state.test.ts › refuses a batch over its caps and writes nothing`.

### `connectors/lookup-unreadable`

When an item's type is one the key's type map does not read, other than as `plugins/reach-agreements-own`, `plugins/reach-former-agreements` or `plugins/reach-owner-read` lets it, the server MUST leave its agreement out of `POST /connectors/{id}/agreements/lookup`.

**Tests:** `compliance/connector-state.test.ts › leaves an item the key no longer reads out of its reads and its clears`, `› writes and clears agreements, skipping an id it cannot hold`, `compliance/connector-reach.test.ts › sets, looks up, lists and clears the agreement of its own item on the former target type while a rewrite is open, keeps it through its move, skips it once the request is cleared, and answers it again once the kind is mapped back`.

### `connectors/list-agreements-order`

When the server lists agreements, the server MUST list the agreement written longest ago first.

**Tests:** `compliance/connector-state.test.ts › finds agreements by item and lists the waiting ones a page at a time`.

### `connectors/list-agreements-waiting`

When `GET /connectors/{id}/agreements` names `waiting=true`, the server MUST list only the agreements whose `waiting` is `true`.

**Tests:** `compliance/connector-state.test.ts › finds agreements by item and lists the waiting ones a page at a time`.

### `connectors/list-agreements-settled`

When `GET /connectors/{id}/agreements` names `waiting=false`, the server MUST list only the agreements whose `waiting` is `false`.

**Tests:** `compliance/connector-state.test.ts › finds agreements by item and lists the waiting ones a page at a time`.

### `connectors/list-agreements-waiting-invalid`

If `GET /connectors/{id}/agreements` names a `waiting` that is neither `true` nor `false`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-state.test.ts › finds agreements by item and lists the waiting ones a page at a time`.

### `connectors/list-agreements-limit-default`

When `GET /connectors/{id}/agreements` names no `limit`, the server MUST list at most 50 agreements.

**Tests:** `compliance/connector-codes.test.ts › lists 50 deliveries and 50 agreements unless a limit is named, and up to 200 when it is`.

### `connectors/list-agreements-limit-bounds`

If `GET /connectors/{id}/agreements` names a `limit` that is not a whole number of 1 to 200, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/connector-codes.test.ts › refuses a limit outside 1 to 200 with validation_error on the runs, agreements and deliveries listings, and takes both ends`, `compliance/connector-state.test.ts › finds agreements by item and lists the waiting ones a page at a time`, `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`, `› $door takes its largest page and refuses a limit past it or a fraction`.

### `connectors/list-agreements-paged`

When a `limit` cuts the list of agreements short, the server MUST answer a `next_cursor` that reaches the rest.

**Tests:** `compliance/connector-state.test.ts › finds agreements by item and lists the waiting ones a page at a time`.

### `connectors/list-agreements-undeclared-key`

If `GET /connectors/{id}/agreements` names a query key the operation does not declare, then the server MUST answer `400 validation_error` with the key in `details.unknown_parameters`.

**Tests:** `compliance/connector-state.test.ts › finds agreements by item and lists the waiting ones a page at a time`.

### `connectors/list-agreements-unreadable`

When an item's type is one the key's type map does not read, other than as `plugins/reach-agreements-own`, `plugins/reach-former-agreements` or `plugins/reach-owner-read` lets it, the server MUST leave its agreement out of `GET /connectors/{id}/agreements`.

**Tests:** `compliance/connector-state.test.ts › leaves an item the key no longer reads out of its reads and its clears`, `compliance/connector-reach.test.ts › sets, looks up, lists and clears the agreement of its own item on the former target type while a rewrite is open, keeps it through its move, skips it once the request is cleared, and answers it again once the kind is mapped back`.

### `connectors/list-agreements-short-page`

When a page of agreements holds agreements for items the key does not read, the server MUST answer the page without them and with a `next_cursor` that reaches the rest, so the page can be short.

**Reason:** the page is cut before the agreements for such items are left out, so a cursor never skips an agreement the key can read.

**Tests:** `compliance/connector-bounds.test.ts › answers a short page with a cursor still to follow, over items the key no longer reads`.

### `connectors/agreement-unreadable-kept`

When a key reads an item again that it could not read for a time, whether by its type map or by its plugin's mapping, the server MUST answer the agreement it kept for that item.

**Tests:** `compliance/connector-state.test.ts › leaves an item the key no longer reads out of its reads and its clears`, `compliance/connector-reach.test.ts › skips its own items of the mapped type once the kind is off, keeps their agreements, and answers them again once it is back`, `› sets, looks up, lists and clears the agreement of its own item on the former target type while a rewrite is open, keeps it through its move, skips it once the request is cleared, and answers it again once the kind is mapped back`.

## Purged links

A purged link is the `link` of an agreement whose item was purged, kept for the connector's source until the connector or the owner clears it. It proves which record at the service the connector had agreed for the item. It asks for nothing: `item.purged` says that an item was purged and carries the marks of a trash by the server or by a cascade (`items/purge-announced`), and which purges a connector carries to its service is the connector's own choice. An item removed with an app's data, and a view that is deleted, can go without having been in the bin, and its event then says `active` or `archived` and carries no such mark. The event doesn't say that the connector's own key put the item in the bin, and another item can stand for the same record by the time the connector reads the link, so a connector checks both before it deletes the record.

### `connectors/purged-link-kept`

Where the agreement's source is that of an installed plugin's connector, whether or not that connector is paused, has a connector host or holds a registration, when an item whose agreement holds a `link` is purged, by a request for it or for an item it is a part of, by a bulk `purge`, by `marfa_purge`, by `POST /trash/empty`, by the removal of an app's data (`keys-and-oauth/app-data-remove`, `keys-and-oauth/grant-revoke-remove-data`), by the deletion of a view or by the `trash-purge` job, the server MUST keep a purged link for that source, holding only the `item_id`, the `link` and, as `purged_at`, the time of the purge.

**Reason:** the connector deletes the record at its service only where it had agreed the item under that record's ID, and the item's own properties, which a person can edit, do not prove it.

**Tests:** `compliance/connector-purged-links.test.ts › answers an agreement's link, and once its item is purged keeps the item's ID, the link and the time, and nothing of an agreement with no link`, `› keeps the link by every way an owner purges: one item, a part with its host, a bulk action, the purge tool and the whole bin`, `› keeps the link of an item purged while it stands, with an app's data, with the data of an app that is ended and by a view's delete, and announces each the connector still reads as active`, `› keeps the link while the connector is paused, assigned to no host or has no registration`, `compliance/housekeeping-connector-data.test.ts › keeps a source's state document and the agreements of its items through every job, and removes an agreement with its purged item, whose link stays`.

### `connectors/purged-link-none`

When an item is purged whose agreement holds no `link`, the server MUST NOT keep a purged link for the agreement's source.

**Tests:** `compliance/connector-purged-links.test.ts › answers an agreement's link, and once its item is purged keeps the item's ID, the link and the time, and nothing of an agreement with no link`.

### `connectors/purged-link-uninstalled`

If an item is purged whose agreement's source is that of no installed plugin's connector, then the server MUST NOT keep a purged link for that source.

**Reason:** a removed plugin's agreements stay with its source (`plugins/remove-connector-keeps`). No connector can read or clear a link kept for one, every archive would carry it, and the plugin installed again could delete a record at its service by it. A purged link kept before the removal stays.

**Tests:** `compliance/connector-purged-links.test.ts › keeps purged links through the plugin's removal for the source's next key, adds none while it is removed, and removes them with the source's state`.

### `connectors/purged-link-own-purge`

When a plugin's connector key purges an item, the server MUST NOT keep a purged link for the key's own source.

**Reason:** a connector purges what its service withdrew, and `item.purged` does not say who purged. A link kept for such a purge could be taken for one a person made, and the connector would then delete a record that nobody deleted.

**Tests:** `compliance/connector-purged-links.test.ts › keeps no link for the connector whose own key purges the item, and keeps another connector's`.

### `connectors/purged-link-item-back`

When an item is created or restored under the ID of a purged link, the server MUST remove every purged link of that ID.

**Reason:** the item stands again, so a connector that carried the earlier purge would delete the record of an item its owner has.

**Tests:** `compliance/connector-purged-links.test.ts › drops the purged link once an item of that ID is created again, whose own purge keeps only what is agreed since`, `› restores one only where the instance holds neither the item nor a purged link of its own, and drops one for an item the archive brings back`.

### `connectors/purged-link-lookup`

When `POST /connectors/{id}/agreements/lookup` names an item whose purged link the server keeps for the connector's source and no restore brought, the server MUST answer it in `purged`, beside `data`, with its `item_id`, `link` and `purged_at`, once and in the order the item was first named.

**Reason:** a connector reads that an item was purged in the log and asks for it by its ID. A list of its own keeps a purged link from being taken for an agreement.

**Tests:** `compliance/connector-purged-links.test.ts › answers an agreement's link, and once its item is purged keeps the item's ID, the link and the time, and nothing of an agreement with no link`.

### `connectors/purged-link-lookup-restored`

The server MUST NOT answer in `POST /connectors/{id}/agreements/lookup` a purged link that a restore brought.

**Reason:** its item was purged on the instance that wrote the archive, or here before the archive was made, and restoring an archive asks for no delete at any service. The listing still names it (`connectors/purged-link-list`), so the connector can say that the service may hold the record, and clear it.

**Tests:** `compliance/connector-purged-links.test.ts › carries them, and restores them into another instance marked and out of the lookup, with no purge in its log`, `› restores one only where the instance holds neither the item nor a purged link of its own, and drops one for an item the archive brings back`.

### `connectors/purged-link-list`

When the connector's own key sends `GET /connectors/{id}/agreements/purged`, the server MUST list the purged links of the connector's source, the one purged longest ago first, each with its `item_id`, `link`, `purged_at` and, as `restored_at`, the time a restore stored it or `null` where no restore did.

**Reason:** a connector whose log no longer reaches a purge never reads its event, and finds and clears what it left here.

**Tests:** `compliance/connector-purged-links.test.ts › answers an agreement's link, and once its item is purged keeps the item's ID, the link and the time, and nothing of an agreement with no link`, `› lists purged links a page at a time, the one purged longest ago first`, `› carries them, and restores them into another instance marked and out of the lookup, with no purge in its log`.

### `connectors/purged-link-limit-default`

When `GET /connectors/{id}/agreements/purged` names no `limit`, the server MUST list at most 50 purged links.

**Tests:** `compliance/connector-purged-links.test.ts › lists purged links a page at a time, the one purged longest ago first`.

### `connectors/purged-link-limit-bounds`

If `GET /connectors/{id}/agreements/purged` names a `limit` that is not a whole number of 1 to 200, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`, `› $door takes its largest page and refuses a limit past it or a fraction`.

### `connectors/purged-link-paged`

When a `limit` cuts the list of purged links short, the server MUST answer a `next_cursor` that reaches the rest.

**Tests:** `compliance/connector-purged-links.test.ts › lists purged links a page at a time, the one purged longest ago first`.

### `connectors/purged-link-undeclared-key`

If `GET /connectors/{id}/agreements/purged` names a query key the operation does not declare, then the server MUST answer `400 validation_error` with the key in `details.unknown_parameters`.

**Tests:** `compliance/connector-purged-links.test.ts › lists purged links a page at a time, the one purged longest ago first`.

### `connectors/purged-link-clear`

When `POST /connectors/{id}/agreements` names in `clear` an item whose purged link the server keeps for the connector's source, the server MUST remove the purged link and count it in `cleared`.

**Tests:** `compliance/connector-purged-links.test.ts › clears a purged link by its item's ID, counts it, and skips the ID once it is gone`, `› carries them, and restores them into another instance marked and out of the lookup, with no purge in its log`.

## The fence

`PUT /connectors/{id}/state` and `POST /connectors/{id}/agreements` are written only by the process that holds the registration.

### `connectors/fence-refused`

If the connector's own key sends `PUT /connectors/{id}/state` or `POST /connectors/{id}/agreements` for a process that holds no live hold on the registration, whether no process holds it, another does, or its own hold lapsed, then the server MUST answer `409 connector_held`.

**Tests:** `compliance/connector-state.test.ts › fences the state and the agreements to the process that holds the registration`, `› lets another process take a hold that lapsed, and takes its writes once it holds it`, `› refuses a write from a process whose hold lapsed, whether its successor released the hold or let it lapse`.

### `connectors/fence-writes-nothing`

If the server refuses a write with `409 connector_held`, then the server MUST NOT write the state document or any agreement of it.

**Tests:** `compliance/connector-state.test.ts › fences the state and the agreements to the process that holds the registration`, `› lets another process take a hold that lapsed, and takes its writes once it holds it`, `› refuses a write from a process whose hold lapsed, whether its successor released the hold or let it lapse`.

### `connectors/fence-expires-at`

If the server refuses a write with `409 connector_held` while another process holds a live hold, then the server MUST carry that hold's `expires_at` in `details.expires_at`.

**Tests:** `compliance/connector-state.test.ts › fences the state and the agreements to the process that holds the registration`, `› lets another process take a hold that lapsed, and takes its writes once it holds it`, `› refuses a write from a process whose hold lapsed, whether its successor released the hold or let it lapse`.

### `connectors/fence-no-expires-at`

If the server refuses a write with `409 connector_held` while no process holds a live hold, then the server MUST NOT carry `details.expires_at`.

**Tests:** `compliance/connector-state.test.ts › fences the state and the agreements to the process that holds the registration`, `› lets another process take a hold that lapsed, and takes its writes once it holds it`, `› refuses a write from a process whose hold lapsed, whether its successor released the hold or let it lapse`.

## The order of checks

Where one request meets two refusals, each rule below names the refusal the request is told first.

### `connectors/order-cap-before-credential`

If a request to an operation under `/connectors` declares a `Content-Length` over the cap its operation takes and carries no credential, then the server MUST answer `413 request_too_large`.

**Reason:** the server checks the declared size before the credential, and neither check reads the body.

**Tests:** `compliance/connector-check-order.test.ts › answers a declared body over the cap 413 before a missing credential's 401, and a missing credential 401 before a body nested too deep`.

### `connectors/order-credential-before-body`

If a request to an operation under `/connectors` carries no credential and a body or query the operation would refuse for anything but a declared size over its cap, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/connector-check-order.test.ts › answers a missing credential 401 before a body the door would refuse`, `› answers a declared body over the cap 413 before a missing credential's 401, and a missing credential 401 before a body nested too deep`, `compliance/unauthenticated.test.ts › answers 401 unauthorized on each of them`.

### `connectors/register-local-refused-before-body`

If local authority sends `POST /connectors` with a body the operation would refuse, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-check-order.test.ts › answers local authority 403 before a registration body it would be refused for`.

### `connectors/order-app-before-body`

If an app's access token sends `POST /connectors` with a body the operation would refuse, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-session-token.test.ts › refuses an app's access token 403 before it reads the registration body`.

### `connectors/order-body-before-plugin-only`

If a working key that no connector host minted for an installed plugin's connector sends `POST /connectors` with a body the operation would refuse, then the server MUST answer `400`.

**Reason:** the server judges the body before it asks whether a connector host minted the key, so `validation_error` and `missing_required_field` come before `plugin_install_required`.

**Tests:** `compliance/connector-check-order.test.ts › answers a registration body it would refuse 400 before the 403 of a key no connector host minted`.

### `connectors/order-body-before-registration`

If a request to an operation under `/connectors/{id}` has a body field or a query parameter that is missing or does not fit the type, format, length, count or values the operation declares for it, then the server MUST answer `400`, whether the id names no registration or the registration of another key.

**Reason:** the declared fields are checked before the server looks for the registration, so `validation_error` and `missing_required_field` come before `connector_not_found` and `forbidden` for them.

**Tests:** `compliance/connector-check-order.test.ts › answers a request the door refuses 400 before the registration's 404 and the key's 403`.

### `connectors/order-key-before-handler-checks`

If a key that `PUT /connectors/{id}/state` or `POST /connectors/{id}/agreements` refuses `403 forbidden` on an existing registration sends it a state of more than 512 KiB serialized, or a batch that names an item twice or holds a record of more than 16 KiB serialized, then the server MUST answer `403 forbidden`.

**Reason:** the server makes these checks after it finds the registration and judges the key, unlike the declared shape that `connectors/order-body-before-registration` checks first. A top-level field the operation does not declare is ordered the same way, as `connectors/order-key-before-stray-field` says.

**Tests:** `compliance/connector-check-order.test.ts › answers another key's 403 before the checks its body meets once the key is the connector's own`.

### `connectors/order-registration-before-key`

If a key that an operation under `/connectors/{id}` refuses `403 forbidden` on an existing registration sends it a request whose body and query fit the operation's declaration and that names an id no registration carries, then the server MUST answer `404 connector_not_found`.

**Tests:** `compliance/connector-check-order.test.ts › answers a registration that is not there 404 before the key's 403, on every door the key reaches`.

### `connectors/order-key-before-stray-field`

If a key that an operation under `/connectors/{id}` refuses `403 forbidden` sends it a body whose declared fields fit the declaration and that carries a top-level field the operation does not declare, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-check-order.test.ts › answers the key's 403 and the registration's 404 before a field the door does not declare`.

### `connectors/order-registration-before-stray-field`

If a key sends a request to an operation under `/connectors/{id}` that names an id no registration carries, with a body whose declared fields fit the declaration and that carries a top-level field the operation does not declare, then the server MUST answer `404 connector_not_found`.

**Tests:** `compliance/connector-check-order.test.ts › answers the key's 403 and the registration's 404 before a field the door does not declare`.

### `connectors/order-registration-before-run-checks`

If a caller sends `POST /connectors/{id}/runs` naming an ID no connector has, with a body whose declared fields fit the declaration and that names a run that finishes before it starts, names a time whose UTC year is outside 0000 to 9999, or carries a top-level field the operation does not declare, then the server MUST answer `404 connector_not_found`.

**Reason:** a run is reported for the registration the key holds, and the server looks for that registration before it judges what the run says, as it does under `/connectors/{id}` for a registration the key does not hold.

**Tests:** `compliance/connector-check-order.test.ts › answers another key's 403 before the checks its body meets once the key is the connector's own`, `› answers the key's 403 and the registration's 404 before a field the door does not declare`.

### `connectors/order-stray-field-before-fence`

If the connector's own key sends `PUT /connectors/{id}/state` or `POST /connectors/{id}/agreements` for a process that holds no live hold, with a top-level body field the operation does not declare, then the server MUST answer `400 validation_error` and not `409 connector_held`.

**Tests:** `compliance/connector-check-order.test.ts › answers a field the door does not declare 400 before the fence's 409`.

### `connectors/order-body-before-fence`

If the connector's own key sends, for a process that holds no live hold, `PUT /connectors/{id}/state` with a state of more than 512 KiB, or `POST /connectors/{id}/agreements` with a batch that names an item twice or holds a record of more than 16 KiB, then the server MUST answer `400 validation_error` and not `409 connector_held`.

**Tests:** `compliance/connector-check-order.test.ts › answers a state or a batch the door refuses 400 before the fence's 409`.

## Current problems

### `connectors/problems-source`

When `GET /connectors`, `GET /connectors/{id}`, `POST /connectors` or `GET /connectors/{id}/state` returns a connector, the server MUST include the source's current `problems` as an object of string messages by opaque key, initially `{}`.

**Tests:** `compliance/connector-interfaces.test.ts › publishes source problems while keeping state private and preserves them across restart and key handover`.

### `connectors/problems-type-not-written`

While a connector's current key does not hold write on the type of one of the connector's kinds that an enabled kind lands on, when `GET /connectors`, `GET /connectors/{id}` or `POST /connectors` returns the registration that key holds, the server MUST include in `problems`, before the source's own, an entry with the key `type_not_written:` followed by the type's ID and a message that says first what the owner does to give the connector the type and then why the key does not hold it.

**Reason:** the way out depends on the cause. Where the plugin did not bring the type the instance holds, or the instance does not hold the type, the plugin has to bring it. Where the plugin did bring it, a new key holds it (`plugins/host-mint-holds`), and a host mints one after the owner revokes the key. The action comes first so that the attention list, which cuts a long problem (`instance/attention-problem-cut`), keeps it. The entry is the server's own, so the source's state document does not hold it.

**Tests:** `compliance/connector-hosts.test.ts › takes a type its plugin brought out of a connector's key when the type is deleted, so neither that key nor the next reaches the owner's type of the same ID`, `› lists a type its plugin brought that a connector's key does not hold, until the owner revokes the key and the host mints another`, `› lists no type of a connector's kinds that no enabled kind lands on`.

### `connectors/problems-state-write`

When the connector's own key sends `PUT /connectors/{id}/state` with a valid `problems` map under its process's live hold, the server MUST answer `200` and then answer both the state document and the problems it sent at `GET /connectors/{id}/state`.

**Reason:** a refused write leaves both as they were (`connectors/problems-refused-unchanged`), so a reader never finds the new problems beside the old state.

**Tests:** `compliance/connector-interfaces.test.ts › publishes source problems while keeping state private and preserves them across restart and key handover`, `› refuses a write whose key is revoked or expires while the write waits for the database`.

### `connectors/problems-omitted`

When `PUT /connectors/{id}/state` omits `problems`, the server MUST preserve the source's current problems.

**Tests:** `compliance/connector-interfaces.test.ts › publishes source problems while keeping state private and preserves them across restart and key handover`.

### `connectors/problems-clear`

When `PUT /connectors/{id}/state` carries `problems: {}`, the server MUST clear the source's current problems.

**Tests:** `compliance/connector-interfaces.test.ts › accepts independent maximum documents and rejects problem bounds without partial writes`.

### `connectors/problems-lifetime`

When a registration is repeated or deleted, its key is revoked, a successor key registers under its source, or the server restarts, the server MUST preserve the source's current problems.

**Tests:** `compliance/connector-interfaces.test.ts › publishes source problems while keeping state private and preserves them across restart and key handover`.

### `connectors/problems-unrelated-success`

When a connector sends a heartbeat or reports a succeeded run, the server MUST preserve its source's current problems.

**Tests:** `compliance/connector-interfaces.test.ts › publishes source problems while keeping state private and preserves them across restart and key handover`.

### `connectors/problems-delete-state`

When an authorized caller sends `DELETE /connectors/{id}/state`, the server MUST clear the source's current problems together with its state and agreements.

**Tests:** `compliance/connector-interfaces.test.ts › publishes source problems while keeping state private and preserves them across restart and key handover`.

### `connectors/problems-bounds`

If a `problems` map in `PUT /connectors/{id}/state` exceeds 200 entries, 500 characters in one message or 512 KiB serialized as UTF-8 within the state request cap, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-interfaces.test.ts › accepts independent maximum documents and rejects problem bounds without partial writes`.

### `connectors/problems-independent-cap`

When `PUT /connectors/{id}/state` carries a state and a problems map each within its own 512 KiB serialized UTF-8 cap, with a valid process name of at most 100 characters, the server MUST admit their combined compact JSON envelope within its state request cap of 1049211 bytes.

**Tests:** `compliance/connector-interfaces.test.ts › accepts independent maximum documents and rejects problem bounds without partial writes`.

### `connectors/problems-refused-unchanged`

If `PUT /connectors/{id}/state` is refused, then the server MUST preserve the source's current problems and state document.

**Tests:** `compliance/connector-interfaces.test.ts › publishes source problems while keeping state private and preserves them across restart and key handover`, `› accepts independent maximum documents and rejects problem bounds without partial writes`.

### `connectors/fence-current-key`

If the registration's owning key is revoked or expired when a process's write of state, problems or agreements takes effect, then the server MUST refuse the write with `401` and leave what the source holds as it was.

**Tests:** `compliance/connector-interfaces.test.ts › publishes source problems while keeping state private and preserves them across restart and key handover`, `› refuses a write whose key is revoked or expires while the write waits for the database`.

### `connectors/problems-private-state`

When a registration is returned, the server MUST omit its source's private state document.

**Tests:** `compliance/connector-interfaces.test.ts › publishes source problems while keeping state private and preserves them across restart and key handover`.
