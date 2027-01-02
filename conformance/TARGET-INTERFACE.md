# The target interface

Reference for the conformance harness: how the fixtures start, arrange and read the server and the device under test. Any server is judged by the server's half when it supplies an adapter with the same commands and output, and any device by the device's half when it supplies the binding below.

For how to run the suite, see the `run-the-contract` skill (`.agents/skills/run-the-contract/SKILL.md`). For the rules a fixture follows, see `conformance/AGENTS.md`.

## The adapter

The harness starts, stops and arranges the server under test through one
adapter command, `scripts/marfa-server.ts`. Fixtures reach the server under
test only through this adapter, HTTP and its private control socket, so any
server that supplies an adapter with the same commands and output is judged by
them. A few fixtures reach a server's own files, because the files are the
subject of what they check; "Fixtures that reach past the target interface"
lists them.

Every command takes `--state <dir>`, the directory that holds the instance's
data, log and env file. The default is `.marfa-state` in the working directory.

| Command                                                          | What it does                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| ---------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `up [--port <n>] [--env K=V ...]`                                | Boots the target with the settings, claims it, mints the fixture keys and writes the env file. Exits 0 once the target answers `/health` and the keys exist.                                                                                                                                                                                                                                                                                                                                                                                      |
| `restart [--signal TERM\|INT\|KILL] [--env K=V ...]`             | Stops the target with the signal, waits until its process group is empty, prints how it ended as `previous exit {"code":..,"signal":..,"ms":..}`, and boots it again on the same data. The URL may change.                                                                                                                                                                                                                                                                                                                                        |
| `down`                                                           | Stops the target and removes its data.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `status`                                                         | Exits 0 when the target is running, and prints its URL.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `refused [--env K=V ...]`                                        | Boots with settings the target must refuse and waits for it to end. Exits 0 when it ended; its exit record and log are in the state directory.                                                                                                                                                                                                                                                                                                                                                                                                    |
| `clock advance <ms>`                                             | Moves the target's clock forward. A negative or fractional step is refused and the exit status is 1.                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `clock pause` / `clock resume`                                   | Pauses system-time drift or resumes it, retaining explicit advances. Prints `now` and `offset_ms` as JSON.                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `fault set <name>[=<arg>]`, `fault clear [<name>]`, `fault list` | Sets or clears a named fault. `list` prints `{"faults":[{"name":..,"arg":..,"waiting":..,"fired":..}],"queued_writes":[..]}`, where `waiting` counts the callers held at a `hold` fault and `fired` the times a `fail` fault has acted, a `resolve` fault has answered or a `release` fault has released its hold. A `release` fault that has acted adds `held_when_answered`. `queued_writes` names the audit action of each write the writer has admitted and not yet started, in the order it will run, with `null` for a write that has none. |
| `image [--state <dir>] --to <dir>`                               | Copies the instance's data as it stands at one instant to `<dir>`, pausing the target while it copies and then letting it go on, as a snapshot a second target can boot from with `up --state <dir>`. The copy leaves out the target's process, log and exit records, its control directory and the harness's session file.                                                                                                                                                                                                                       |
| `log`                                                            | Prints everything the target has written: its log, then what it printed to stderr.                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `scratch`                                                        | Prints `{"files":[..]}`, the sorted names of the files in the target's own working folder (the tmp folder of the disk store, files only) now: what an upload, an export or a backup spools there while it is in flight, which the target removes once the work ends. A target with no such folder, or none in it, prints an empty list. Works while the target is stopped, to show what a stop left behind, which is why it is an adapter command and not only the test-hooks listing of the same folder over the control socket.                 |

## Configuration

| Variable                    | Description                                                                                                 |
| --------------------------- | ----------------------------------------------------------------------------------------------------------- |
| `MARFA_API_URL`             | The booted server. Unset, the run stops: there is no default target.                                        |
| `MARFA_API_KEY`             | Ordinary content/provisioning key with seven named permissions and write access in all five maps.           |
| `MARFA_MANAGEMENT_KEY`      | Ordinary management fixture key with all fourteen permissions a key can be given and empty content maps.    |
| `MARFA_FIXTURE_AUTH_SECRET` | Launcher state used to keep cookie signatures valid across restarts; it does not configure other instances. |
| `MARFA_OWNER_COOKIE`        | The owner's sign-in session, for the fixtures of the sign-in pages.                                         |
| `MARFA_CONTROL_SOCKET`      | Absolute path to the fixture server's private socket, which owner-only fixtures use.                        |
| `MARFA_DEVICE_BIN`          | The built `marfa` binary the device fixtures, scenario suite and hydration benchmark drive.                 |
| `MARFA_DEVICE_MODULE`       | The built Node module, a debug build, the binding fixtures (`binding-*.test.ts`) drive.                     |
| `MARFA_HYDRATION_ROWS`      | Rows in each set of the hydration benchmark. 2,000 when unset.                                              |
| `MARFA_TWO_DEVICES_REPORT`  | File the two-devices scenario writes its timings and load averages to.                                      |
| `MARFA_LOAD_PROFILE`        | Sizes the load suites. `smoke` when unset; `src/suites/load/profiles.ts` has the rest.                      |

`pnpm marfa:up` writes the server URL, both ordinary keys, owner cookie and private socket path. Set `MARFA_DEVICE_BIN` to the binary and `MARFA_DEVICE_MODULE` to the module you built before running `pnpm test:conformance`. Required fixture credentials, the binary and the module fail explicitly when missing; they do not skip tests. The state file contains credentials and must remain private to the test account.

`MARFA_API_KEY` delegates content access and the seven permissions `schema.write`, `keys.mint`, `items.purge`, `webhooks.manage`, `config.manage`, `audit.read` and `grants.manage`. Each test file mints its own key with a unique `source`. The server stamps each item with that source, or with one the key explicitly claims when the write names it, so each file can identify its own items. Teardown uses the management key to revoke the file's keys. Fixtures that need local authority use the private socket; neither ordinary fixture key supplies it.

Each load suite seeds its own corpus under its own credential, measures, and
deletes what it created.

## What `marfa:up` does

`pnpm marfa:up` starts the program `MARFA_SERVER_BIN` names under a small
supervisor (unset, the command stops and says how to build one), waits for `/health`, claims the owner through the private socket using the
production claim service, signs in, mints explicit ordinary fixture keys,
and writes `.marfa-state/env`. The state directory holds the
SQLite file, the disk store, the server log, what the server printed to stderr, the pid, the clock offset and the env file; pass
`--state <dir>` to put it elsewhere and `--port <n>` to choose the port.
The private socket sits in a control folder of its own, `c-XXXXXX` inside `/tmp/marfa-<uid>` (made closed to everyone but its user, and refused if it is a link or belongs to someone else), so its path stays within the 103 bytes a Mac allows whatever `TMPDIR` is. The folder holds the process ID of the supervisor in a file named `owner`. The supervisor removes the folder when the server ends, `down` removes it whichever `TMPDIR` it runs under, and each `up` removes the folders of earlier runs whose supervisor is gone.
The server listens on `127.0.0.1`. With no port given, the adapter asks the
system for a free one, starts on it, and starts again on another if a
different process took it first; the server is then reached, and signs people
in, at `http://localhost:<port>`, its sign-in address, since passkeys refuse an
IP address. On a port given with `--port` or `MARFA_PORT` it has no sign-in
address set unless the last boot of the same state had one on that port, as a
restart on the same port does. It reads the port from
this boot's readiness log record before requesting `/health`, then reaches the
server at the address the server reports as its own in
`/.well-known/oauth-authorization-server`, `localhost` or `127.0.0.1`. A restart
ignores earlier readiness records. An explicitly occupied IPv4 port fails the
boot instead of accepting another listener's health response.

`pnpm marfa:down` stops the server and removes its instance state, so every `up` is
a fresh instance. A database that outlives the bucket it was pointed at
registers a second object store beside the first, and `scripts/marfa-server.ts`
says why. `garage/` sits inside the same directory and is `garage:down`'s to
remove.

The server runs with enrichment, OCR and general request rate limiting switched off. Password sign-in throttling remains enabled. Owner fixtures share a session in a file with mode `0600`, validate its authentication time with the server, and serialize password sign-ins across workers when it needs renewal. The launcher retains its authentication secret in the protected env file so a restart can reuse a valid session.
Enrichment rewrites file items in the background, which would make
exact-property assertions on blobs depend on timing. Rate limiting is off so
that a run's own key minting and revocation, one of each per file, cannot
spend the allowance on the key operations (the tightest cap the server has, set
as `rate_limit_keys_requests` in `core/marfa-server/src/settings/registry.rs`). `marfa:up` says so outright rather than
leaving it to the boot script's default, so an ambient variable cannot flip
the instance every file shares. What that allowance is, and what a caller
past it is told, is asserted in `compliance/key-rate-limit.test.ts` against a
server booted for it; nothing in the fixtures asserts enrichment. Two of the copy rules' settings are
set for the fixtures that drive them through the housekeeping operations: the
orphan sweep's grace is zero, so the run after a report purges, and
replication's cadence is an hour, so nothing copies on a clock of its own
between an upload's wake and the fixture's runs. The env file also carries
`MARFA_BLOB_PATH`, the booted server's disk store, for the fixture that
corrupts a copy under it.

## Fixtures that reach past the target interface

These fixtures read or change something no published door or fault reaches, so
they judge only a server that keeps the same files or runs the same image. Each
stays because that thing is what it checks.

- `compliance/connector-reach.test.ts`, "keeps the key a plugin connector key
  when its stored connector does not read" and "when its stored mapping does
  not read", rewrites a plugin's stored bundle or its stored mapping so that it
  does not read, as does every test that calls its `failsClosed` or
  `readsNothing`. Installing, saving a mapping and a restore each refuse one,
  and no fault stores one.
- `compliance/bulk-job-restart.test.ts`, "fails a job whose stored request does
  not read, ends one that is canceled, and runs the next job", rewrites the
  stored request of two queued jobs so that it does not read. Only a job an
  earlier release queued could hold one, and no door or fault stores it.
- `compliance/inbound-receipt.test.ts`, "stores a delivery after the
  registration's key is purged while a successor holds the source, and answers
  404 with nothing stored when none does", counts a key's row in the database
  file before and after `credential-cleanup`, to show the key was kept and
  then removed. Every door answers a revoked key and a removed one alike, and
  the `keys.purged` audit entry names no key. Every test under "a signing
  secret that does not read" removes `marfa.settings.key` while its own server
  is stopped, because only a lost or broken disk leaves a stored signing secret
  that does not open. "rejects a held delivery whose stored headers or body do
  not read, names it in the log, still offers the others and lists every one"
  also rewrites one held delivery's stored headers so they do not read and
  removes another's stored body while the server is stopped, because no door
  or fault stores either.
- `compliance/database-file.test.ts` reads, copies or damages the database
  file and the files beside it: a stop that moves the log into the file, a copy
  taken file by file under a read transaction, credential rows removed, a file
  that is not a database, and the databases a start refuses or completes: one a
  newer build wrote, one whose tables, columns or indexes differ from the
  server's, and one a crash left holding some of its tables and no rows. Each is
  a state no door reaches, made in the file before the server starts.
- `compliance/webhook-secret.test.ts`: every test under "a signing secret that
  does not read" removes `marfa.settings.key` while the server is stopped,
  because no door or fault leaves a stored signing secret that does not open.
  Only a lost or broken disk, a database moved or restored without
  `marfa.settings.key` beside it, or a damaged key the server sets aside at
  start does. "writes no signing secret made or replaced over HTTP or MCP into
  the database file but sealed, where the webhook's URL is there as sent"
  searches the database file for each secret, because the contract is about the
  bytes at rest.
- `compliance/webhook-history.test.ts`, "leaves failed a delivery an unread
  signing secret failed once it is older than the audit retention, when the
  secret is replaced", removes `marfa.settings.key` while the server is
  stopped, for the reason `compliance/webhook-secret.test.ts` gives.
- `compliance/webhook-owner-standing.test.ts`, "settles each pending delivery as
  failed when the stored record of its key does not read, and delivers again
  once the key reads", writes a stored `expires_at` that is not a time into the
  key's row while a delivery waits on a retry, and puts it back. Minting a key
  and updating one each refuse such a value, and no fault stores one.
- `compliance/upgrade-from-release.test.ts` loads `fixtures/database-v0.0.90.sql`,
  a text dump of the database the published v0.0.90 release wrote at schema
  version 3, into a file before each start, and alters that file (a type origin
  no migration carries over, a row that refers to one the file does not hold, a
  marker row, two items in the bin together) and reads it and the files beside it afterwards. No operation
  can make an earlier release's database, and the dump is frozen so that the
  fixture holds a build to what a release wrote and not to the migrations the
  build carries. Between two starts on one file it also rewrites an item's row
  in `item_addresses` and the `address_rules_version` row of `instance`, as a
  release with other address rules would have left them: only another release
  makes that state.
- `compliance/upgrade-unknown-maker.test.ts` loads the same dump and adds rows
  to it before each start, with every column set as v0.0.90 wrote it: a key the
  working key minted and its `key.create` record, a key an app's grant minted
  and a key a grant that has ended minted, each with the minting app key's
  `key.create` record, the app's client and consent (the ended grant has only
  its `auth.grant.reused` record, as the owner's browser wrote it), and the
  app's types and items. On one server of each pair it deletes the working
  key's `key.create` record, and in one test it deletes the working key's own
  row from both. A key that outlives the record of who minted it is a state no
  operation on this build makes, and the keys, the consent and the records must
  be in the file before the upgrade reads them. The API does not name a key's
  maker, so each test holds the refusal against the same request from the same
  key with its record kept. The owner makes the owner-held vendors, the type
  with guidance and the working key's type map through the control socket after
  the start, their items through a key it mints there, and counts the items
  an app's vendor holds from its vendor data listing.
- `compliance/fingerprint-unfilled.test.ts` loads the same dump and reads
  nothing from the file after it. Versions the fill has not reached are a
  state no operation on this build makes, and the fixture writes against them
  before the fill does.
- `compliance/upgrade-fingerprint-fill.test.ts` loads the same dump and adds a
  thousand snapshots to one of its items before the start, then reads the
  fill's progress and the snapshots still without a fingerprint from the file
  between two starts. Versions written before the server kept fingerprints are
  a state no operation on this build makes, and no operation answers how far
  the fill went before a stop, which the fixture needs to show that the second
  start goes on from there.
- `compliance/device-grant.test.ts`, "is held by the server as something other
  than the code it issued", searches the database file for the issued device
  code, because the contract is about the bytes at rest. It also reads the
  log through the adapter.
- `compliance/cloud-link.test.ts`, "reports a link whose secrets no longer
  open as failed and unreadable", removes `marfa.settings.key` while the server
  is stopped, because only a lost or broken disk loses the key the link's
  secrets are sealed with. Its `bootBare` starts the program itself, for
  "refuses a start where the server has no public listener" and "starts a link
  where the public listener is not reached at 127.0.0.1", because the adapter
  fixes the listen host at `127.0.0.1` and waits for `/health` on the public
  listener, so no adapter command boots a server with none or one at `::1`.
  "ends a link Marfa Cloud ended though the sign-in address
  cannot be put back" writes an `addresses` setting that does not read, and
  "says how to move a sign-in address an end by Marfa Cloud did not put back"
  writes a `previous_sign_in_address` that is not an address, each before the
  link ends. `PUT /config` refuses the first, and no door or fault stores the
  second.
  "reports a linked link that lacks the name it shows as failed and
  unreadable" and "refuses a new link while a linked link is unreadable, and
  lets an unlink end it" clear the stored link's name while the server is
  stopped, because every approval stores one.
- `compliance/cloud-connector.test.ts` reads the file the tunnel token is in,
  because the contract is about what the connector's output, arguments,
  environment and files hold, reads the log through the adapter, and copies the server's program
  into a folder of its own to show where the server looks for the connector.
  It starts that copy itself, because the adapter runs only the program
  `MARFA_SERVER_BIN` names.
  The crash fixtures signal the server or its connector guard individually. The adapter stops a process group, which would also stop the connector under test.
  The existing-link restart fixture clears the stored socket while the server is stopped to exercise an upgrade from a link that used a port.
- `compliance/connector-access-token.test.ts`, "answers the sign-in as none
  once the server can no longer open the refresh token, where it was signed in
  and a restart alone kept it", removes `marfa.settings.key` while its own
  server is stopped, because only a lost or broken disk loses the key the
  refresh token is sealed with: a restore carries no sign-in.
- `compliance/secret-settings.test.ts` searches the database file for a secret
  setting's value, because the contract is about the bytes at rest, reads the
  log through the adapter, and removes or damages `marfa.settings.key` while the server is
  stopped, because only a lost or broken disk loses the key.
- `compliance/connector-settings.test.ts` searches the database file for a
  connector's secret, because the contract is about the bytes at rest, reads
  the log through the adapter, and copies a sealed secret to another setting's row, another
  plugin's and an earlier install's while the server is stopped, because only
  a database edited by hand moves a sealed value. It also damages one plugin
  connector's record and another's stored manifest while the server is
  stopped, because no operation stores either unreadable.
- `compliance/connector-attention.test.ts` writes times that do not read into one
  plugin connector's record while the server runs, because no operation stores
  one.
- `compliance/type-conflicts.test.ts` writes a stored type definition. Only a
  build that ships a field on a type, below which a registered type declares the
  field in another shape, holds a conflict: every door and a restore refuse one,
  and no fault ships a build.
- `compliance/type-conflicts-thumbnail.test.ts` moves registered types below
  `core.bookmark` and `core.entity` in the stored database while the server is
  stopped. Only a build that ships a thumbnail on a type, below which a
  registered type declares one of its own, holds a second thumbnail: every door
  and a restore refuse one, and no fault ships a build.
- `compliance/type-standing-conflicts.test.ts` writes the stored fields of a
  type below another. A build that ships a field, a status word or a thumbnail
  above a registered type leaves it holding what its chain refuses; every door
  refuses that, and no fault ships a build.
- `compliance/folder-directories.test.ts`, "leaves out a stored path that a write
  would refuse, and reports how many" and "reports only the damaged placements
  the credential may read and leaves out those in the bin", rewrite the `path`
  of stored `in-folder` edges while the server is stopped. A write refuses a
  `path` that is not a string or that names no file inside the folder, so no
  door stores one.
- `device/hidden-types-slice.test.ts`, "keeps a hidden item an earlier release
  held across a catch-up, and lists or finds it only where its exact type is
  named", removes a pin row from the device's store. A copy an earlier release made holds a hidden item
  that no door of this release leaves unpinned and held.
- `device/refill.test.ts`, "keeps a hidden item the copy held, at the version
  the server holds, and lets go of one the server no longer answers", removes
  the pin rows from the device's store and marks the items listed, for the same
  reason.
- `device/catalog.test.ts`, "keeps the catalog version where it was when a
  copy that held a type's creator catches up against the same catalog", adds
  `provenance.created_by` to a held type. A current hydration omits the creator,
  and no device operation or fault can put it back.
- `compliance/backup-faults.test.ts`, "a scheduled run after a backup put
  without a file", moves a blob's file out of the disk store's folder. The
  `lose:blob` fault ends at a restart, and the claim is about a file still
  gone after one.
- `compliance/export-refused-advice.test.ts`, "says what a purge costs",
  writes properties over 32 MiB into an item and an item's earlier version. No
  write takes that many, and no fault stores them.
- `compliance/hidden-types-saved-view.test.ts` rewrites the stored query of a
  view to name an app type while the server is stopped. A view door refuses a
  query that names a hidden type, so only a view saved by an earlier release
  holds one.
- `compliance/stored-filter-refused.test.ts` rewrites the stored
  `query.filter` of views and a folder to one the listing grammar refuses
  while the server is stopped. Every door refuses such a filter, so only a
  view or folder saved by an earlier release holds one.
- `compliance/views-groups-stored.test.ts` rewrites the stored `sort` of a
  view to name a field no view sorts by, and the stored properties of a note
  to a JSON array, while the server is stopped. A view door refuses such a
  sort and every item door stores properties as an object, and no fault
  stores either.
- `compliance/stored-times.test.ts` reads every column that holds a time in
  every table, and rewrites one key's `expires_at` and the browser sessions'
  `expires_at` to values that do not read. The contract is about the form a
  time has at rest, and no door or fault stores a time in another form.
- `compliance/unreadable-deletion-settings.test.ts` and
  `compliance/blob-store-settings.test.ts` write and remove rows of the
  `settings` table (`trash_retention_days`, the version maximum,
  `blob_min_copies`, `blob_cleanup_grace_seconds`) with a value outside the
  setting's bounds. `PUT /config` and the start-up settings refuse such a
  value, and no fault damages a stored setting, so only a hand edit, or a
  release that narrows a bound, leaves one.
- `compliance/housekeeping-thinning-rules.test.ts`, "keeps a snapshot whose
  stored time does not read, and counts it against no cap", rewrites the
  `created_at` of snapshots in `item_versions` to text that is not a time. Every door and the
  clock stamp a snapshot with a time that reads, so only a hand edit leaves one
  the `version-thinning` job cannot age.
- `compliance/health.test.ts`, "names a stored setting that no longer reads",
  writes one such `settings` row before a restart, for the same reason.
- `compliance/destination-settings.test.ts`, the fixtures of "a stored store
  setting that does not read", write an `object_store_region` or `backup_path`
  row that does not read before a start, for the same reason. Those that start
  or refuse over an emptied blob folder also remove, move or empty that folder
  while the server is stopped, and one moves it back while the server runs,
  because only a disk that goes away and returns does that. "starts over an
  emptied blob folder while the stored object store settings cannot make the
  store's host" writes `object_store_path_style` as `false` beside an endpoint
  at an IP address and empties the blob folder while the server is stopped,
  because `/config` refuses that combination. "attaches no object store over
  a stored endpoint whose host holds an empty label or ends in more than one
  dot" writes `object_store_bucket`, `object_store_endpoint` and
  `object_store_path_style` rows before each start, for the same reason.
- `compliance/restore-says.test.ts`, "refuses an export while the enforcement
  settings do not read, and a backup holds the items and names them", writes the `settings`
  table's `enforcement` row to a value that does not read before a restart.
  `PUT /config` refuses such a value, and no fault damages a stored setting.
- `compliance/settings-seed.test.ts`, "starts with a row the server has no
  setting for", writes a `settings` row for a setting the server does not
  have before a restart. No door stores a setting the server does not know.
- `compliance/table-rows-retention.test.ts` rewrites one row batch's stored
  time (`row_batches.at`) to a value that does not read, for the same reason
  as `stored-times`.
- `compliance/import-sources.test.ts`, "keeps an import source a key claimed
  before it was reserved for that key alone", adds rows to `api_key_sources`
  for sources under `import:`: a claim a key held before the prefix was
  reserved. No door makes one now, since a key can no longer claim such a
  source.
- `compliance/backups.test.ts` reads `sign_ins.digest`, the digest the instance
  keeps of each sign-in, and the generated secrets in `marfa.secrets`, to show
  that no backup carries them. No door answers either.
- `compliance/backup-destination.test.ts` reads backup folders and lists object
  store keys to check which destination holds each manifest. The server's own
  listing cannot independently prove where it wrote a backup.
- `compliance/durability.test.ts` runs `PRAGMA integrity_check` on a copy of
  the database files a kill left. The files' integrity is the subject. "answers
  500 for what reads them, reports the database down" overwrites the first byte
  of the page that holds the `items` table's rows while the server is stopped,
  because no door or fault damages a database file.
- `compliance/bucket-sharing.test.ts` replaces the database files with an
  image taken earlier, so a database that never recorded a backup sits on a
  bucket that holds it. No door makes a database forget a backup it took.
- `compliance/trash-purge-passed-over.test.ts` creates and drops a database
  trigger that refuses the removal of one item. No door or fault fails the
  removal of a single item, and the run must pass over that item and go on.
- `compliance/control-socket-close.test.ts` starts the server directly and
  holds a request open on its private socket through a stop, so the server is
  inside its socket cleanup with the socket already closed, where no fault can
  be set or cleared.
- `blob-store-folders` moves, empties and unmarks the disk store's folder,
  and looks inside it. A store is its folder, so the folder and its marker
  are the subject. It also rots a blob's file in place: `damage:blob` changes
  what a read returns, not the file, so only a rotted file shows that the bytes
  a strike keeps are the ones it found.
- `compliance/blob-folder-silent.test.ts` puts a named pipe in place of the
  disk store's marker while the server runs, and the marker back. A `hold`
  fault on a read of a blob holds no thread of the server, and the threads a
  silent disk keeps are the subject.
- `compliance/mcp-file-acts.test.ts` swaps the backup folder for an empty one
  at its path and back, adds entries to it, replaces its `files` folder with a
  link, takes the right to write or read from its files folder, and reads and
  writes the store's marker there. The folder that an adopt confirms, and the
  marker it writes, are the subject, and no door or fault replaces a folder or
  changes it between two calls. "refuses a preview of a files folder that
  takes no locks" removes the marker there and writes an adopt's claim.
- `compliance/mcp-restore.test.ts` writes another backup's manifest over one
  in the backup folder, moves a backup part away and back, removes a file's
  copy from the folder and puts it back, and flips a byte of a file's copy.
  A backup replaced under its name, a part gone, a file the folder lacks and a
  damaged copy of the right size are the subject, and no door or fault changes
  the folder.
- `compliance/blob-store-rebuild.test.ts` moves the disk store's folder away
  before a restart. No door or fault removes a store's folder.
- `compliance/one-server.test.ts` makes a second hard link to the database and
  opens the lock files beside the database and in the disk store's folder to
  the server's group before a restart. No door or fault links the database or
  changes a file's mode, and the files' links and modes are the subject. It
  also starts a second program on the first server's database or blob folder
  with `MARFA_DATABASE_PATH` or `MARFA_BLOB_PATH` written several ways (a
  relative path, a path through a link, a `file:` address), because the claim
  is that one server holds a folder however it is named, and no door names
  where the server keeps its data.
  Its fixtures of "a blob folder that returns to a server started without it"
  write a `backup_path` row that does not read before a start, move the blob
  folder away while the server is stopped and move it back while it runs,
  because only a disk that goes away and returns does that. One gives the
  folder's lock file a second name, which no door or fault does. "is refused
  on the database and the blob folder once their lock files are removed or
  replaced" removes and replaces those lock files while the server runs, as a
  clean-up or a restore by hand would. "a database another program has open"
  holds a read snapshot of a database in SQLite from the fixture's own process
  through a start, and "stores nothing in a blob folder put in place of the one the
  server took" moves the blob folder away while the server runs and puts a folder holding its marker
  at the path, as "strikes no copy while other folders stand in for the blob folder and the backup
  folder's files" does with both. No door or fault does either.
- `compliance/backup-folder.test.ts`, "keeps the claim of an adopt for another
  store", removes the marker from the files folder and writes an adopt's claim
  there while the server is stopped, then reads the claim's file. Only an adopt
  by another server leaves such a claim.
- `compliance/backup-folder.test.ts`, "lists in attention a files folder put
  in place of the one the server took", "fails a backup and writes no manifest
  while another folder is in the files folder's place" and "makes a removed
  lock file in the files folder again", move the files folder away while the
  server runs and put a folder holding its marker at the path, or remove its
  lock file. No door or fault does either, and the folder's device, inode and
  marker are the subject. A folder that goes away and returns while a backup
  still holds its lock could be made on macOS with a disk image, but no fixture
  does: the device number a disk gets depends on what else is mounted, so a
  fixture could not hold it reliably. The server's own tests hold what the
  server does then, and use disk images for a replacement disk.
  "gives the files folder the store an adopt recorded once its disk is back"
  moves the files folder away while the server is stopped and back while it
  runs, and reads the adopt's claim in it, because only a disk that goes away
  and returns does that.
  "says in health and attention that another server holds the folder" does the
  same, then holds the lock on the files folder from a process of its own, as a
  second server on the folder does. "keeps another process off its files
  folder until a backup ends" and "takes its folder into use again when
  backup_path names it while a backup begun there is still being written" try
  that lock from a process of their own, while a backup is held by a fault, and
  after it ends. No door or fault takes the lock of a server that is not
  running.
  "refuses a backup folder inside its data directory or its blob folder"
  builds the refused paths from the directory the database is in and from a blob
  folder it names at the start, because the claim is about where the server
  keeps its data and no door names that directory or the blob folder.
- `cli/folder.test.ts` reads the `folder_files` row of the folder's own device
  store (`.marfa/core.sqlite`), with the item's `folder_shown` record,
  read-only, before and after a pull, to show the pull left the file's recorded
  hashes and the item's record alone. It is the device's store, not
  the server's, and the command line does not print those columns.
- `device/working-copy.test.ts` and `device/folders-refused-store-live.test.ts`
  set the release a store records in its meta, or remove it, and set its schema
  version, to leave the store as another build would have: no door makes a store
  another build saved. `folders-refused-store-live.test.ts` also gives a folder's
  record of missing files the shape an earlier release made, and reads that
  record and the schema version back to show an upgrade kept every row.
  `working-copy.test.ts` also adds triggers that refuse the release record, to
  stand a store that cannot take a write: no door fills a disk.
- `device/conditional-release.test.ts` writes an unreadable payload into the
  device queue. No command can queue malformed JSON. The fixture compares
  the stored rows because the queue listing cannot decode that payload. It
  also marks a write as carried from another instance with an unreadable
  record to exercise the release diagnostic in that queue.
- `device/writer-origin-unrecorded.test.ts` uses SQLite triggers to refuse
  writes to the `writer_origin` key. The binding cannot simulate that failure
  or report the origin stored for each queued write, so the fixture reads
  the key and queue directly.
- `device/restored-at-live.test.ts` and `device/hydration.test.ts` drop a
  column from a device's store and set its schema version back, to upgrade a
  copy this build filled: no published release holds the shape yet to dump.
- `device/folders-old-buffer-edges.test.ts` sets a device's store back to
  schema 21, dropping the `folder_shown` table and moving each item's tag
  record back onto its binding, so the next push upgrades it as a store a
  release before that table saved, including while an item is in the bin: no
  command makes a store an earlier build saved. It also deletes a file's `folder_files`
  row, and the file, to end a binding while its item stays in the directory's
  query, so that a file put back is judged as the item: no door ends a binding
  that way.
- `device/folders-frontmatter.test.ts` writes a file of a folder and records its
  bytes in the `folder_files` row beside the shorter body the row already holds,
  as a build left it that read the closing fence of the file's frontmatter as
  text. No command of this build records a body its file does not hold. It also
  takes the edges of an embedded file out of the store and out of the document's
  row, and sets back the mark of the rule its embeds were read under, as a
  release left them that sent a file after the document that embeds it.
- `device/store-upgrade.test.ts` loads `fixtures/store-v*.sql`, text dumps of
  stores published releases wrote, into a device's store file, and reads that
  file's version, store id and queue before and after the device opens it. No
  command can make an earlier release's store, and the dumps are frozen so that
  the fixture holds a build to what a release wrote.
- `device/server-restored-fingerprints-live.test.ts` reads the `answer_receipts`
  and `row_receipts` tables of a device's store, which no command prints: the
  base and answer a device keeps for each write it sent. It also drops the
  fingerprint columns and tables of a store its device filled and sets the
  schema version back to 18 (`asStoreBeforeFingerprints`), so that the next
  open upgrades a copy a build before fingerprints wrote. No command can make
  an earlier schema's store.
- `device/server-restored-shown-live.test.ts`, "lets go of a row and a table an
  earlier release left set aside at the next catch-up, and sends the row write
  they held", writes the rows of a device's store that such a release left. No
  command makes them, because this build lets them go.
- `device/folders-unproven-restores.test.ts` drops the `bases` column of a
  folder's own store and sets its schema version back to 19
  (`asStoreBeforeFolderBases`), so that the next open seeds the record of
  files a build before it wrote. It also leaves a folder's store as a build
  before fingerprints wrote it, at schema 18 (`asStoreBeforeFingerprints`), so
  that the next open upgrades a store whose answers kept no content an edit
  sent. No command can make an earlier schema's store. It also writes into a
  folder's store the restore an earlier release found, or an edit it kept
  blocked `server_restored` with its recovery (`asLeftPartWay`), as a release
  that recovered a folder in place left it part way, and makes such a write of
  a link put the link back over another writer's later version
  (`asPuttingBack`). No command of this build makes any of these in a
  folder's store.
- `device/folders-second-save-live.test.ts`, "goes to a conflicted copy of its
  own, after an upgrade of a store that held no record of what the save before
  it met", takes the fields a file shows otherwise than its item out of the
  file's `bases` record and sets the store's schema version back to 31
  (`asStoreBeforeFieldBases`), so that the next open upgrades a store whose
  answers name no such field. No command can make an earlier schema's store.
- `device/table-row-versions-live.test.ts` removes the row version columns, and
  the later `restored_at` column, from a store its device filled and sets the
  schema version back to 16, so that the next open upgrades a copy a live server
  filled. No command can make an earlier schema's store, and a frozen dump names
  an instance no live server is. It also sets a held row's version behind the
  server's, a state no event corrects and no command makes.
- `device/binding-reading-handle-writes-nothing.test.ts` compares the store
  file and its write-ahead log before and after the last connection closes.
  It opens a writable SQLite connection as a control. The binding exposes
  neither the file contents nor a second writable connection.
- `device/damaged-store.test.ts` overwrites the page of a device's store that
  holds one table's rows, writes a queued write that only the store's log
  holds, as a crash leaves it, empties a store's file while its log holds every
  page, names a folder in a store's meta, puts back an index's page from before
  a write, sets a write dead and the write that depends on it refused unsent,
  and puts bytes no write names in the cache beside a store. No door or fault
  damages a store, ends a process between a write and its checkpoint, or makes
  a write dead or refused without a run of drains.
  `device/classification.test.ts` damages a store the same way to reach the
  blocked reason a set-aside gives, and `device/binding-remove-store.test.ts`
  damages a store's first page or its rows, for the same reason, as does
  `device/queue-number.test.ts` to show a set-aside carries how far the queue
  has numbered, and `device/server-restored-set-aside-live.test.ts` to show it
  carries what a kept write is sent against, which also cuts one such record
  short and deletes one, as damage that leaves the rest of the table readable
  does. `binding-remove-store.test.ts` also
  changes the body or the verdict of a queued write under the same id: no
  door changes one write's stored content and leaves the rest of the queue as
  it was.
- `device/working-copy.test.ts`, "changes no byte of a store it refuses
  wrong_schema, whichever log mode it is in", sets a store's log mode and
  schema version, and "refuses an open storage_full when the volume has no
  room for the store's index file, and store when it has" puts a link that
  leads nowhere at the name of the store's index file and names the debug
  fault `volume-full`, which stands for the volume a device finds full when
  it tries to make a file there. No door or fault makes a store of another
  build's version, and a fixture cannot fill the volume its runner writes to.
- `device/declare-replaces.test.ts`, "registers and replaces no type outside
  app.* that an earlier build stored as declared, says it refused it, and keeps
  what the copy queued", writes a declaration under `user.*` into a device's
  store. Declaring one is refused now, so no door makes the state an earlier
  build left behind. "registers and replaces no declaration naming provenance
  that an earlier build stored, says it refused it each time, and still
  registers one without the key" writes a declaration that names `provenance`
  into the store the same way, for the same reason: declaring one is refused
  now.
- `device/folders-one-mac-held.test.ts`, "holds a file an earlier release took into
  another folder that then takes it away when its item is archived, until the
  person keeps its item", records in a folder's store that the folder wrote the
  file it took in. An earlier release took a file in from another folder and
  recorded it so, which makes a query drop remove the file. This release takes
  no file in from another folder, so no operation makes that record.
- `device/folders-one-mac-gone-folders.test.ts`, "forgets through the binding only in a
  folder whose store is still the one it showed, and the next sync sends the
  delete it released", replaces the folder's `.marfa` directory with a copy
  between preview and confirmation. This preserves the stored IDs while
  replacing the database file. The binding has no operation for making that
  replacement.
- `device/folders-one-mac-gone-folders.test.ts`, "keeps a folder remembered while a copy of
  its saved state is listed at another directory, and sends no delete for a
  file moved into it once the copy is removed and forgotten", copies a
  folder's `.marfa` directory to another directory, as a person copying a
  folder by hand does. No operation copies a folder's saved state.
- `device/folders-outside-records.test.ts` writes a record of a set-aside file
  into a folder's store, and moves another so that it names a directory
  outside the folder. No operation or fault writes a record that names a
  place outside the folder; only a store an earlier release wrote holds one.
  The witnesses write the same record naming a directory in the folder.
- `device/folders-open-writer.test.ts`, "deletes a file it set aside unchanged
  a week after it could not tell whether a program writes to it", moves back
  the time a folder's store records for a file it keeps. The command line has
  no clock a fixture can move, and the bound is a week.
- `device/folders-open-writer.test.ts`, "lists a file it keeps under a record
  it cannot read, and deletes it when the owner discards it", spoils the
  record a folder's store keeps for a file it keeps. No operation or fault
  writes a record a later build cannot read.
- `device/folders-open-writer.test.ts`, "keeps a file it keeps under a record
  it cannot read when a program wrote to it, though the owner discards",
  spoils the same record, for the same reason.
- In the same file, "never deletes a kept file a program writes to as the
  owner discards it, where its record %s" and "lists through a binding a file
  kept under a record it cannot read, and discards it only %s as set aside"
  also use an unreadable record. No operation or fault produces one.
- In the same file, "lists a file a stopped discard left under a record it
  cannot read until the owner forgets the record once the file is gone"
  spoils the record a folder's store keeps of a stopped discard. No operation
  or fault writes a record a later build cannot read.
- `device/folders-unmatched.test.ts`, "settles a stopped removal whose record
  it cannot read once a scan that reads every directory finds its path empty,
  and never deletes its item" and "ends a removal record it cannot read with
  its binding, so another item written at the path is deleted as any other",
  spoil the record a folder's store keeps of a stopped removal, for the same
  reason.
- In `device/folders-open-writer.test.ts`, "holds what a program wrote to a .txt note set aside under
  a record an earlier release kept with no base, and keeps it as a copy" and
  "sends what a program wrote to a document set aside under a record an
  earlier release kept with no base as an edit of the version its line names"
  remove the base a folder's store keeps with a kept file, as a store an
  earlier release wrote holds none. This release keeps a base with every kept
  file, so no operation makes such a record.
- `compliance/mcp-sign-in-acts.test.ts`, "refuses a confirmation once a new
  approval added a destination since the preview, with a new preview", adds a
  redirect URI to an app's stored registration while the server runs. Only a
  client's metadata document offers a new one, and the server fetches that
  only from a public address over `https`, which no fixture can serve.
- `compliance/updates.test.ts`, "refuses to read or start an update while the
  stored result of the check does not read, and reads again once a check finds
  a release", damages the stored result of `release-check` on its own server.
  A failed run preserves the stored result, and no operation or fault stores
  a partial release.
- `compliance/updates-swap.test.ts` boots a copy of the run's server from a
  folder of its own, beside a stand-in `marfa`, as a service install, and
  reads and changes that folder. No door makes a server that is a service
  install with programs it may replace, so no other fixture starts an update
  that swaps. It depends on `MARFA_SERVICE` and `MARFA_INSTALL_DIR` (the
  settings `marfa server run` gives a service), on the programs folder being
  the one that holds the running server, and on how the update's stand-in
  `marfa` and `marfa-server` are asked and answer: `--version` (prints the
  program's name and the release), `--can-open <db>` (exit status 78 to
  refuse, otherwise a JSON answer) and `marfa server run --dir <dir> --check`.
  It also depends on the archive, checksum file and proof of origin the
  stand-in for GitHub serves (the two programs at the archive's top, one `<sha256>  <archive
name>` line) and on the names the server uses in the programs folder:
  `.marfa.next`, `.marfa-server.previous`, `.marfa-update-*` and
  `.marfa-update.lock`. It needs the `program` argument of `bootFreshServer`,
  which exists for it.
- `compliance/hook-free-server.test.ts` starts the release program itself, with
  `MARFA_DATABASE_PATH` and `MARFA_BLOB_PATH` naming folders it made, and reads
  and changes what the program keeps there: the modes, owners and links of the
  database, its secrets file, its blob folder and the folders on the way to
  them, and whether a refused start left anything behind. The adapter boots a
  server with test hooks, so only a program of its own shows what a release
  build does, and the files' modes and links are the subject.
- `compliance/attention-events.test.ts` moves the backup folder away and back
  while the server runs, as a disk that goes away and returns does. No door or
  fault takes a folder from under a running server.
- `compliance/backup-part-reads.test.ts` points a server's
  `object_store_endpoint` at a pass-through of its own in front of the object
  store, which fails the reads a case names, and writes two parts again in the
  bucket so a backup reads them. No store refuses or throttles the read of one
  object on request, and no door or fault makes the target's store do it.
- `compliance/archive-line-cap.test.ts` and `compliance/backup-parts.test.ts`
  name a backup folder and list, read, write or remove the files the server
  keeps in it, to show that a refused backup leaves no file and that a backup
  and its parts are the files they must be. The server's own listing cannot
  independently prove which files it wrote, as `backup-destination` does for
  where.
- `compliance/restore-faults.test.ts`, "keeps the copy the disk holds and writes
  the bytes no second time" and "replaces a disk copy that has rotted at the
  same size with the bytes the archive carries", read a blob file's identity and
  time in the disk store and overwrite its bytes in place. No door or fault
  rots a stored copy: `damage:blob` changes what a read returns, not the file.
- `compliance/destination-settings.test.ts`, the fixtures that check a blob's
  file is in the disk store (kept after a purge run over an unreadable store
  setting, or rebuilt from another store) look for that file in the folder,
  because a download can be answered from another copy and so cannot show that
  the disk holds the bytes.
- `compliance/archive-memory.test.ts` and `compliance/export-memory.test.ts`
  read the pid file the adapter keeps in its state directory, and measure the
  memory of that process group, because the claim is how much memory the
  target's process holds while it writes an archive. No door reports it.
- The fixtures that read the server's log do so through the adapter's `log`
  command, or `serverOutput`, which calls it. The log and what the server prints
  to stderr are an operator-observable surface (`spec/README.md`), so reading
  them through the adapter is not a reach past the interface and needs no
  entry. A fixture that reads the log file by its path does.
- The fixtures that check what the server holds in its working folder while
  work runs, or leaves behind once it ends (`backup-faults`, `export-faults`,
  `export-reserve`, `export-spool` and `upload-timing`), read it through the
  adapter's `scratch` command.

- `cli/server-run-updates.test.ts` runs `marfa server run` over an install
  `marfa server install` made behind stand-in service managers. It reads the
  record of the update (`pending.json`, `upgrade.json`, `last.json` and the
  `ended-<outcome>.json` a record is renamed to when its outcome cannot be
  written) and the programs, replaces `.marfa.next` and `.marfa-server.previous` to leave a swap
  half done or an old release that will not open the database, makes the server
  program or `pending.json` immutable so that a program cannot be moved or a
  settled update's record removed, puts a folder at `last.json.partial` or
  `pending.json.partial` so that writing the outcome or the record, or counting
  a start, fails as it does on a full disk, puts a
  folder where the old `marfa` is kept aside so that the new one
  cannot take its place, moves the data folder
  away and removes the log folder so that `marfa server run` makes them again,
  writes bytes that do not read over
  `pending.json` or `last.json`, and writes the database's schema version, loads
  `fixtures/database-v0.0.90.sql` in its place, makes an item of it large,
  writes the row that owes a vacuum, or holds its write lock. No door
  or fault makes an update stop in any of these states. It also
  starts a copy of the server itself on some or all of the install's paths, as a
  server that outlived its `marfa server run`. The new release's programs are
  shell scripts, and the one that stays up runs the build under test as that
  release ("The release"), writing `upgrade.json` itself where a case needs an
  upgrade that does not end.
- `cli/server-service-folder.test.ts` runs `marfa server` commands over an
  install `marfa server install` made behind stand-in service managers. It
  deletes the install's folder, copies its settings into a second folder, with a
  file for a database, as an uninstall that keeps the data leaves them, writes
  the `.env` of a Docker install beside a stand-in `docker`, and changes or
  removes the service's file. No door or fault deletes an install's folder or
  writes another's service.
- `cli/server-stop.test.ts` runs `marfa server run`, `marfa server stop` and
  `marfa server upgrade` over an install `marfa server install` made behind
  stand-in service managers. It kills `marfa server run` alone, so that its
  server is left running, finds that server by the port it listens on, and
  freezes it with `SIGSTOP`. It also replaces `marfa-server` with a script that
  ignores a stop, or that writes down the folder it was given. No door or fault
  leaves a server without its `marfa server run` or deaf to a stop, or shows
  what `marfa server run` gives a server.
- `cli/upgrade-put-back.test.ts` runs `marfa server upgrade` and `marfa server
run` over an install `marfa server install` made behind stand-in service
  managers. It replaces the install's programs as the install script does:
  shell scripts that run the build under test as an earlier release, then a
  `marfa-server` that refuses the database beside them. It keeps the earlier
  programs as `.marfa.ran.<install>` and `.marfa-server.ran.<install>`, as
  that release's `marfa server run` does, writes the earlier release beside the database, and
  reads the programs' bytes afterwards. It also writes a launchd agent for
  another install on the same programs, with the release that install last
  ran, and the record of an update of the server's own programs that is under
  way. No door or fault replaces the programs a service runs, registers another
  install or leaves an update of the programs under way without swapping them.

## The env file

`up` and `restart` write `<state>/env`, one `KEY=value` per line:
`MARFA_API_URL`, `MARFA_API_KEY`, `MARFA_MANAGEMENT_KEY`, `MARFA_CONTROL_SOCKET`,
`MARFA_OWNER_COOKIE`, `MARFA_FIXTURE_AUTH_SECRET`,
`MARFA_BLOB_PATH` and `MARFA_STATUS_LOGS`. The file is private to the test
account.

## Settings

`--env K=V` names a setting for one boot. Any start-only setting in the second
table of [`spec/instance.md`](spec/instance.md) may be passed by its name, and
any stored setting by its seed name (`MARFA_` and its key in capitals). A value
outside a rule is refused as that chapter says. The adapter sets these itself,
and a value passed for one replaces its own:

- The port, the paths of the database, the disk store and the private socket
  (`MARFA_CONTROL_SOCKET` names its path, and then its folder is the caller's),
  `MARFA_LISTEN_HOST` and `MARFA_AUTH_SECRET`. On a port the adapter picks,
  `MARFA_SIGN_IN_ADDRESS` is `http://localhost:<port>`. On a port the caller
  names, it is unset unless the last boot of the same state had it there.
  `MARFA_SIGN_IN_ADDRESS=` boots with none.
- Enrichment, OCR and the request limiter off, a blob cleanup grace of 0, and
  private addresses allowed (`allow_private_addresses`), so the fixtures can
  use a receiver and the object store on the loopback address. A release build
  without hooks takes the setting through the private socket.
- `MARFA_TEST_HOOKS` true.

## Stopping a server nobody stopped

A booted server stops by itself, with the process that supervises it, when its
state directory or its working directory no longer exists, and when no request
has reached it for 30 minutes. The supervisor checks every 30 seconds, sends the
server's process group `SIGTERM` as `down` does, and `SIGKILL` 20 seconds later
if the group is still there. These two environment variables change the limits.
Set them in the environment of the process that runs `up`, or pass them with
`--env`, since the supervisor starts with the server's environment:

| Variable                      | Default   | Meaning                                                   |
| ----------------------------- | --------- | --------------------------------------------------------- |
| `CONFORMANCE_SERVER_IDLE_MS`  | `1800000` | Time without a request before the stop. `0` turns it off. |
| `CONFORMANCE_SERVER_WATCH_MS` | `30000`   | Time between checks.                                      |

A request is a log line with a `request_id`, so the server's own background
lines do not count as activity.

## The clock

The server reads the time in one place, `core/marfa-server/src/app/clock.rs`. In a build with the `test-hooks` feature that clock carries an offset and can be paused; in a release build it is the system clock.

`clock pause` stops the system-time component at its current instant; `clock advance` still moves that paused clock by exactly the requested step. Timers and monotonic deadlines continue on real time. `clock resume` and a restart catch up with the system clock while retaining the accumulated offset. Both pause and resume print a JSON object with `now` and `offset_ms`. Pause is process-local and is not restored on restart. The private `POST /_control/test/clock` hook accepts one of `{ "advance_ms": <ms> }`, `{ "jump_ms": <ms> }` or `{ "paused": <boolean> }`. An advance is time passing, which moves the server's trusted time with it unless clean-up is held (`conformance/spec/housekeeping.md`, "A clock far from the trusted time"). `jump_ms` sets the wall clock alone, forward or back, as a host whose clock is set wrong would; the adapter has no command for it, and a restart drops it.

Retry fixtures pause before sending any delivery. A poll one millisecond before the retry deadline must send nothing; a poll at the deadline must complete the next attempt. A delayed fixture or automatic poll cannot make another retry due, because only an explicit advance changes the paused time. The fixture waits for the recorded outcome before advancing again. Its receiver uses `movedClock.now()` for arrival times and absolute `Retry-After` dates, so both sides share the paused clock.

`clock advance` adds to an offset. The clock only moves forward, because ids,
versions and cursors assume time does not go back. The adapter keeps the offset
in the state directory and passes it back as `MARFA_TEST_CLOCK_OFFSET_MS`
when the target is restarted, so a restarted target does not go back in time.

The offset may not exceed 3153600000000 ms (100 years), the largest
`MARFA_TEST_CLOCK_OFFSET_MS`, so a restart can always take the offset back. A
move past it is refused and the clock stays where it was.

The target's stored times and expiry checks follow the clock. Sessions, opaque
access and refresh tokens, authorization links and registrations are stamped
and judged by the target's clock, so a fixture that moves the clock ages them
too and writes none of those times.

Timers and elapsed-time measures stay on real time: a job's deadline, a busy
wait, a stream's heartbeat and the server's uptime do not follow the clock. A
fixture moves the clock and then runs the job it tests with
`POST /housekeeping/{name}/run`.

The model is "time passed": the target and every party the harness controls
use the stated clock. A fixture's process keeps its real clock, so clients
apply `FreshServer.clockOffsetMs` (the boot offset plus subsequent advances)
when creating or checking protocol timestamps. Client assertions, explicit
HTTP `Date` headers and signed timestamps must use that stated time.

Webhook receivers in the harness also use the stated clock. Webhook signature
timestamps, event-body timestamps, absolute `Retry-After` dates and retry
scheduling follow it, just as opaque tokens and sessions do.

The server verifies passkeys with the `webauthn-rs` crate, which does not read
the server's clock. The passkey fixtures use `none` attestation and present no
certificate.

These stay on real time:

- Requests to the object store and the links the store signs itself. Their
  stated lifetime elapses in real seconds, including when the target starts
  ahead or advances again. Links served by the target itself expire on the
  target's clock.
- OTLP export retries and PostHog transport, because a deployed telemetry
  collector is outside the harness's clock control. A fixture standing in for
  that collector uses real time for transport responses, including
  `Retry-After`.
- The timestamps of the server's log records, request records and traces,
  which read the system clock so that a moved clock cannot misplace them.
- The fixture process's automatic HTTP `Date` headers and its TLS certificate
  checks. A fixture that sends a protocol timestamp sets it from the stated
  clock rather than use an automatic header as the clock's witness.

## The contract version

The target reports a contract version in the root's `contract`, in
`X-Marfa-Contract` and as the document's `info.version`. `up` and `restart`
take `--env MARFA_TEST_CONTRACT_VERSION=<n>`, a whole number, to boot the
target onto another version for that boot alone: the boot after it is back on
the target's own. The setting is refused unless the hooks are on. A fixture
uses it to show what a change of contract does to what the target kept, such as
the answer stored for a repeated request.

## The release

The target reports the release it runs as the root's `version`. `up` and
`restart` take `--env MARFA_TEST_RELEASE=<major.minor.patch>` to boot the
target as that release for that boot alone, with the hooks on. The setting
changes the release the target names as the root's `version`, the overview's
`instance.version`, the metrics' `process.version`, the update status's
`release` and the MCP `serverInfo` version, and the release a plugin's `marfa`
and a newer update are judged against (an update must also be newer than the
build). It is also the release the target takes as its own when it settles an
update, and when it marks the database upgrade of one, so that a fixture can
run the build as the release an update moves to. The build, the release an
update it starts moves from, its upgrade log, what it writes into an archive and
what it sends are the target's own. It is refused unless the hooks
are on. A fixture uses it to reach what only a release gives, such as the
refusal of a plugin that needs a newer Marfa, since a development build takes
any.

## The file system

The target reads which file system a folder is on, and takes its locks there,
before its control socket listens, so no fault reaches either. `up` and
`restart` take `--env MARFA_TEST_NO_LOCKS=<folder>` and
`--env MARFA_TEST_NETWORK_SHARE=<folder>`, each an absolute path, to boot the
target with that folder, and everything under it, as on another file system for
that boot alone, with the hooks on. Under the first, every lock the target tries
on a file or folder there, except an update's lock beside the programs, fails as
on a file system that takes no locks. Under the second, the target finds a
folder there to be on a network file system, `nfs`. Each is refused unless the
hooks are on. A fixture uses them for what a backup or blob folder on such a
file system gives, which CI's disks cannot.

`--env MARFA_TEST_MACOS_ACCESS=<file>`, an absolute path, boots the target with macOS's
answers about access read from that file, on every system. Each line is
`asking <folder>`, `refused <folder>` or `allowed <folder>`, for that folder and
everything in it, which is then where macOS asks before a program may use a folder,
and the target reads the file again each time it opens a folder, so a fixture
changes or removes a line to answer for the owner. A folder under `asking` does
not open while the line stands, and one under `refused` fails to open. One
under `allowed` opens. It is refused unless the hooks are on.

## The command line's time limits

A debug build of `marfa`, which the `device` and `cli` projects drive, reads
`MARFA_TEST_TRIAL_LIMIT_MS`, `MARFA_TEST_UPGRADE_LIMIT_MS`,
`MARFA_TEST_LET_GO_MS` and `MARFA_TEST_STOP_GRACE_MS` in place of the 10 minutes
`marfa server run` gives a start of a new release to settle, the 2 hours it
gives that start's database upgrade, the 30 seconds it waits for the last run of
the install, or for a server that run left, and the 15 seconds it gives a server
to end after a stop. It
reads `MARFA_TEST_SERVER_END_MS` in place of the 15 seconds a stop or a restart
waits for a server its service left running, `MARFA_TEST_MACOS_ANSWER_MS` in
place of the 2 minutes a command at a terminal waits for the owner to answer
macOS, and `MARFA_TEST_LAUNCHER_GRACE_MS`, in whole seconds, in place of the 20
seconds the copy of `marfa` that launchd starts gives its program to end after a
stop. A release build reads none of them. A fixture that sets one tests the
bound, not the figure it replaces.

## Faults

A fault is named for where it acts, lives in the target's memory, and is gone
when the target starts. `FreshServer.stop()` clears the faults a fixture set.
A name is `hold:<point>`, `fail:<point>`, `refuse:<point>`, `release:<point>`, `deadline:<job>`, `free:<volume>`, `limit:<lane>`,
`unreadable:<stored>`, `lose:blob`, `damage:blob`, `damage:blob-unreadable`, `hide:event`, `hide:webhook-position`, `release-feed`,
`release-proof`, `sign-in-provider`, `sign-in-deadline`, `unfold-deadline`, `store-check-deadline`, `interfaces`, `resolve:<hostname>` or `trust:<hostname>`. The supported names are listed below: the target refuses any other name, an argument a point does
not take, and a job it has not registered. A refused fault is never armed, so a
typo cannot pass for one. A fault set again under the same name starts again.

A `hold` fault makes the target wait at the point until the fault is cleared.
A stop on `SIGTERM` or `SIGINT` clears every fault first, which lets the held
callers go, so a run held at a point is one the stop's wait for work in flight
can end rather than one it waits on for good. A restart on `SIGKILL` leaves a
hold where it stood, for the new process to start without. A hold inside a
write, such as `hold:bulk-job:in-chunk`, keeps the write lock while it waits, so
another write waits with it.

A `refuse:<point>` fault takes no argument. The target refuses what it is asked at the
point every time, and `fired` counts the refusals, until the fault is cleared.

A `release:<point>` fault clears `hold:<point>` when the target admits its next
`GET /health`, before it reads anything for that request, and acts once. When
that request has its answer, the fault records `held_when_answered`: the `hold`
faults with a caller waiting at that moment. The health request is already in
the target when the held work resumes, and the order of the answer and a later
hold comes from the target itself, not from when the fixture's requests arrive.
`fired` is 1 once the fault has acted. A `<point>` is any hold point below.

Write holds act before admission because SQLite admits only one writer at a time. Holding a write between its checks and commit would block the competing write, so it would not reproduce a check made against stale state. A fixture arms the hold, starts its first request, waits for `waitForHold`, commits the competing request, and clears the hold. The delayed request then checks the committed state. Export holds leave the writer free between pages. These counted holds act once per arming; uncounted holds continue to hold every caller. Literal `<action>` and `<n>` placeholders are refused.

| Name                                   | What it does                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| -------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `hold:housekeeping:<job>`              | A run of the job waits at its start until the fault is cleared.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `hold:version-thinning:item`           | The `version-thinning` job waits, for each item it has chosen to thin, before it removes anything from the item.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `hold:webhook:connected`               | A webhook delivery waits once its connection to the receiver is ready, after the TLS handshake for `https`, and before the server reads the key's standing and sends the request, so a fixture can change what the delivery's key may do at that point.                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `hold:webhook:response`                | A webhook delivery waits after its HTTP attempt returns and before recording its outcome. Shutdown releases this hold so the delivery can finish its record.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `hold:bulk-job:selected`               | A `POST /items/bulk-actions` request waits, once it has gathered its matches and before the last check of its credential and the selection, until the fault is cleared.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `hold:bulk-job:claimed`                | The worker waits, once it has taken a job and before it writes the job's first chunk, so a job queued behind stays queued.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `hold:bulk-job:in-chunk`               | The worker waits, once a chunk's items are written and before the chunk is committed with its checkpoint.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `hold:bulk-job:between-chunks[=<n>]`   | The worker waits, once a chunk is committed and the job has more, before it begins the next. With no argument it waits every time; with `=<n>` only the nth time after the fault is set.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `hold:bulk-job:finishing`              | The worker waits, once every chunk of a job is committed and before the job's last step: a type move's settings and the job's end.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `hold:transfer:claimed`                | The transfer runner waits, once it has taken a transfer and before it reads the file or writes, so a transfer queued behind stays queued.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `hold:transfer:between-writes[=<n>]`   | The transfer runner waits before it sends each write, before it looks the credential up again, so a fixture can revoke the credential, cancel or stop the server at that point.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `hold:transfer:between-pages[=<n>]`    | The transfer runner waits before it reads each page of an export, before it looks the credential up again, so a fixture can revoke the credential, cancel, remove what the export reads or stop the server at that point. With no argument it waits every time; with `=<n>` only the nth time after the fault is set.                                                                                                                                                                                                                                                                                                                                                                                  |
| `hold:transfer:progress[=<n>]`         | The transfer runner waits inside the transaction that saves its progress before each write, after that save has checked for a cancel, so a fixture can queue a cancel or a revocation behind the save.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `hold:update-start`                    | A `POST /update` request waits, once its credential has been checked and before the server reads its standing again and decides whether the update starts.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `hold:bulk-page[=<n>]`                 | A request of `POST /items/bulk` or `POST /edges/bulk` waits before an entry of its page until the fault is cleared, keeping its write open meanwhile. With no argument it waits every time; with `=<n>` only the nth time after the fault is set.                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `deadline:<job>=<ms>`                  | Shortens the run deadline of the job. The deadline of `backup` bounds the time it goes without progress.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `hold:blob-orphans:purge`              | A run of `blob-orphans` waits, for each blob it has chosen to purge, before it purges the blob.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `hold:stores-record`                   | Before each write of the stores record that a change of the store beside the disk makes, or that an adopt of the backup folder makes. The change, or the adopt, holds the stores in use while it waits, so another waits behind it.                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `hold:stores-swap`                     | After a change of the store beside the disk has written the stores record, before the target uses the store it recorded, or after an adopt of the backup folder has written its record, before the folder takes the new store's marker.                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `hold:folder-claim`                    | After an adopt of the backup folder has made its claim in the files folder, before it reads the folder again and before it records anything. The adopt answers once its deadline passes, and gives the claim up when the hold is cleared.                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `hold:folder-marker`                   | After an adopt of the backup folder has written its record, while the folder holds the adopt's claim and before the claim becomes the new store's marker. The adopt answers once its deadline passes, and the folder takes the marker when the hold is cleared.                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `hold:folder-settle`                   | Before the target settles a claim an adopt left in the backup folder against the record: as the adopt answers when the outcome of its record is unknown, or as it follows the stores record while that is in doubt. The adopt keeps the folder locked while it waits.                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `hold:adopt-confirmed`                 | A call to `marfa_adopt_backup_folder` with a `confirm` token waits once the token alone has been judged to hold, before the adopt looks at the folder or takes any lock.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `hold:restore:settings`                | A restore waits, with other requests' writes refused, before it judges the settings it would store, until the fault is cleared.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `hold:restore:item[=<n>]`              | A restore waits, before it writes an item, once its blobs are placed. With no argument it waits every time; with `=<n>` only the nth time after the fault is set.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `hold:restore:before-commit`           | A restore waits with every record written and the bytes placed, before it commits.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `hold:backup:read`                     | A backup waits once it has read its lines from the database, before it copies the files they name or sends a part, until the fault is cleared.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `hold:backup:put`                      | A backup waits as it sends its parts, once more than 16 MiB of them is in hand; or else with all of the last part it stores in hand, before the destination has that part whole; or else, when it stores no part, before it writes its manifest. It waits until the fault is cleared, once in each backup.                                                                                                                                                                                                                                                                                                                                                                                             |
| `hold:restore:refused-list`            | A restore of a backup this instance took waits, holding the backup lock, before it reads which of its backups were refused after they were put, until the fault is cleared.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `hold:connector-write`                 | A write of a connector's state or agreements, or a clear of a kept source, waits after the target has admitted its key and before the write reads that key's standing, so a fixture ends the key while the write waits. A hold on the write itself keeps no write lock.                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `hold:connector-settings`              | A read of a plugin connector's settings by its own key waits after the target has admitted the key and before the read reads that key's standing, so a fixture ends the key while the read waits.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `hold:inbound-reserved[=<n>]`          | A delivery to an inbound endpoint waits once the bytes it declared are counted among the bytes in flight and before its body is read. With no argument it waits every time; with `=<n>` only the nth time after the fault is set.                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `hold:attention=<check>`               | The named check of `GET /attention` waits until the fault is cleared, so it runs out of its time and the answer carries an `unavailable` item naming it. `<check>` is as for `fail:attention`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `hold:disk-probe`                      | The free-space read and the blob folder check of `GET /health` wait until the fault is cleared, so each runs out of its two seconds and its component answers `degraded`, while the other requests are served.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `hold:backup-folder-judge`             | The look at where the links of a `backup_path` being set lead waits until the fault is cleared, so the write runs out of its five seconds.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `hold:metrics`                         | The counting of `GET /metrics` waits inside its read snapshot until the fault is cleared, holding one read connection.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `hold:folder-status-read`              | A request for `GET /folders/{id}/status` waits before it reads anything, until the fault is cleared.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `limit:device-owner-instance=<n>`      | The owner lane that counts every device-code lookup an owner session makes across the instance allows `<n>` attempts a window in place of 100. The count stays in the database, so a restart keeps it and the fault is set again after one. One owner reaches its own ten-attempt cap first, so no run of requests reaches the aggregate. No fixture asserts the default of 100 that the statements name: each runs at the lowered count.                                                                                                                                                                                                                                                              |
| `limit:archive-line=<n>`               | An export or a backup holds one archive line to `<n>` bytes in place of 67108864, and a restore reads no line longer than `<n>` bytes. The writer refuses a line past it as it would one past the full limit.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `limit:mcp-restore-wait=<n>`           | A confirmed `marfa_restore_backup` waits `<n>` milliseconds for its restore in place of 25 seconds before it answers `running`. No fixture asserts the default of 25 seconds that the statements name.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `unreadable:type-definition=<type id>` | A read of the type with that ID finds its stored definition damaged and answers `409 type_chain_unresolvable`, and a replacement of the type is still accepted, until the fault is cleared or set again.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `free:<volume>=<bytes>`                | The target reads that many bytes of free space on the volume, `database`, `blobs` or `backups`, until the fault is cleared. With `unknown` in place of a number it cannot read the volume's free space.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `size:<volume>=<bytes>`                | The target reads that many bytes as the whole size of the volume, `database`, `blobs` or `backups`, until the fault is cleared. With `unknown` in place of a number it cannot read the size. A size at or below the disk reserve makes the reserve one the volume can never meet.                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `hold:stream-open`                     | A request for `GET /events` waits at the door of the stream, after it was authenticated and its reach checked, and before the target has read anything for it.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `hold:stream-head`                     | The stream waits once it has read the log's head, before it announces it or reads any page. There is no bound on the wait.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `hold:stream-replay`                   | A stream resumed from a cursor waits once, after it announced its position and before it reads the first page of its replay.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `hold:stream-drain`                    | A copy stream waits once its replay has read to the end of the log, before it reads what was written since and announces `stream_live`. A plain stream announces `stream_live` without reading to the end first, so it never waits here.                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `hold:read-snapshot`                   | A conditional read, one that names `X-Marfa-Reach`, waits inside the snapshot it reads from, after the target has judged the reach and before the door reads. The snapshot's own bound, five seconds, still runs.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `unfold-deadline=<check>`              | Expires each series at the numbered deadline check, starting at 1. A check comes every N candidates, where N is the server's own cadence. A fixture names a check number, not a candidate count, so expiry does not depend on that cadence or machine speed.                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `hold:webhook-schedule`                | Each time the server wakes to queue and send webhook deliveries, it waits before reading the event log until the hold is cleared, so nothing is queued or newly sent meanwhile.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `hold:webhook-schedule:queued`         | The server waits inside the transaction that queues webhook deliveries, after queuing them and advancing its position, before either change commits.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `resolve:<hostname>=<answers>`         | Scripts every DNS lookup the target makes for an outbound request, such as a webhook, a file fetch, a client ID metadata document, the release check and download, or the object store. Where private addresses are allowed, the object store, the heartbeat and the telemetry requests leave the lookup to their HTTP client, which this fault does not reach. With `stall:<ms>` for `<answers>`, every lookup of the name takes that many milliseconds and keeps its thread meanwhile.                                                                                                                                                                                                               |
| `interfaces=<address>/<prefix>,...`    | The target judges whether an address is in its machine's own IPv6 network (`events/address-own-network`) by these addresses, IPv4 or IPv6, in place of the ones its network interfaces hold, from the next address it judges.                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `trust:<hostname>=<certificate>`       | The fetch of a client ID metadata document from `<hostname>` accepts only a server whose own certificate is, byte for byte, the PEM certificate named, in place of the default trust roots; a certificate it signed is refused, and it must still be valid for `<hostname>`, within its validity period, not a CA, and for server use. Any other host, and every other outbound request, is unchanged. A fixture pairs it with `resolve:<hostname>=<public address>><reached address>` so the fixture's own `https` server answers. The target refuses any argument but one PEM `CERTIFICATE` section with only whitespace around it, and lists the certificate alone.                                 |
| `hold:read-hydration`                  | An item, metadata, extension, history, lookup, list, occurrence or export read waits after selecting or authorizing items and before hydrating related data; an edge list waits between reading its edges and checking their sources. The five-second snapshot bound applies except to archive export pages, whose snapshots end with their page or on cancellation.                                                                                                                                                                                                                                                                                                                                   |
| `hold:write=<action>@<n>`              | The nth attempted write for that audit action waits before it acquires the writer lock or checks mutable state. Later writes can commit while it waits. A bare action means its first attempt; a bare number counts all outer audited transactions. Fixed audit entries name their action directly; result-dependent entries declare it in advance for `item.create`, `item.update`, `item.delete`, `item.purge`, `item.transition`, `items.bulk`, `type.register`, `edge.create`, `edge.update`, `edge.delete`, and a grant's revocation, `auth.grant.revoked`, or its retirement, `auth.grant.retired`. `POST /items` declares `item.create` even when it updates a row. Refused attempts count too. |
| `hold:export-page=<n>`                 | An archive export waits after its nth complete item or edge page has been spooled, and an NDJSON export after its nth item or edge page has been handed to the response, before it reads the next page or section. Item pages count first, then edge pages, including the last page of each section. The count starts when the fault is armed, across exports on that target.                                                                                                                                                                                                                                                                                                                          |
| `hold:export-check[=<n>]`              | An export whose response has begun waits before each check of its credential, until the fault is cleared: an NDJSON export before each page after the first, and an archive export, or a backup as it sends its archive, before its first byte, before each segment of a line file and before each megabyte of a blob. The check that follows reads the credential as it stands once the export goes on. With no argument it waits every time; with `=<n>` only the nth time after the fault is set.                                                                                                                                                                                                   |
| `hold:blob-has`                        | A store waits before it answers whether it holds a blob, until the fault is cleared or the target gives the request up. The object store gives a request up when it is cancelled, and so does the disk store under this fault.                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `hold:blob-read[=<n>]`                 | A read of a blob's bytes from a store waits before it opens the bytes, until the fault is cleared or the target gives the request up. With no argument every read waits; with `=<n>` only the nth read after the fault is set does.                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `hold:blob-write`                      | A store waits before it places a blob's bytes, until the fault is cleared. The target can stop waiting for the write, but the write carries on once the fault is cleared, as a store's can after its caller stops waiting.                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `hold:blob-sync`                       | A restore waits before it syncs a file it received to the disk store, on the thread that syncs it, until the fault is cleared, as a slow disk holds it. The target can give the sync up, as a timeout, by a bound that grows with the file.                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `hold:blob-delete`                     | A store waits before it deletes a blob's bytes, until the fault is cleared. The target can stop waiting for the deletion, but the deletion carries on once the fault is cleared, as a store's can after its caller stops waiting.                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `lose:blob=<hashes>`                   | The disk store answers that each named blob is absent, from now until it deletes that blob or places it again, or the fault is cleared or set again. `<hashes>` is a list of `sha256:` names separated by `,`. The bytes are not touched, so clearing the fault gives the store back what it held.                                                                                                                                                                                                                                                                                                                                                                                                     |
| `damage:blob=<hashes>`                 | The disk store returns each named blob with its first byte changed and the same length, until it deletes that blob or places it again, or the fault is cleared or set again. `<hashes>` is as for `lose:blob`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `damage:blob-unreadable=<hashes>`      | A read of each named blob from the disk store, and a question whether the disk store holds it, fail with `EIO`, until the store deletes that blob or the fault is cleared or set again. `<hashes>` is as for `lose:blob`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `hide:event=<first>[-<last>]`          | The server reads the events with ids from `<first>` to `<last>` (one id when `-<last>` is left out) as absent when it queues webhook deliveries, until the fault is cleared or set again. The server's own checks of its place in the log then meet the gap. Nothing is stored, so the fault ends with the clear.                                                                                                                                                                                                                                                                                                                                                                                      |
| `hide:webhook-position`                | The server reads the place it keeps in the event log for webhooks as absent, until the fault is cleared. Nothing is stored, so the fault ends with the clear.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `release-feed=<address>`               | The release check asks the http or https address named, in place of GitHub, and may reach one on this machine. But an address on `api.github.com`, `github.com` or `release-assets.githubusercontent.com` it reaches only at a public one, as it reaches GitHub. A target with test hooks asks nobody for a release until this fault is armed. The check keeps what the address answers, as `GET /update` reads it. The address's origin stands in for GitHub's hosts: a redirect is followed only on that origin, and a release's files are named and fetched only at `<origin>/withmarfa/marfa/releases/download/v<version>/<name>`.                                                                 |
| `release-proof=stand-in`               | A release's proof of origin is read as a stand-in states it, in place of being verified with Sigstore: the proof file is a JSON object of `claims` (`identity`, `issuer`, `repository`, `repository_id`, `owner_id`, `build_signer`, `build_config`, `source_ref`, `trigger`, `runner`) and the in-toto `statement`, with no signature. Every other check of the proof is the same. A target without test hooks has no such fault (`updates/swap-proof-signed`).                                                                                                                                                                                                                                       |
| `store-check-deadline=<ms>`            | Shortens the 15,000 ms the target waits for a store to answer whether it holds a blob, to open its bytes, or to delete them, and the 15,000 ms a write waits before the time it allows for the blob's size, so a fixture shows what a store that does not answer does without waiting out the 15 seconds. It tests the bound, not the 15,000 ms.                                                                                                                                                                                                                                                                                                                                                       |
| `sign-in-provider=<origin>`            | A connector's sign-in uses `<origin>/authorize` as the provider's authorization address and `<origin>/token` as its token address, in place of the provider's own, and may reach one on this machine, for the token request that finishes a sign-in and the one that refreshes an access token. A target with test hooks sends a token request nowhere until this fault is armed, and answers the callback and the refresh as for a provider that does not answer. A target without test hooks has no such fault (`plugins/sign-in-google-address`).                                                                                                                                                   |
| `sign-in-deadline=<ms>`                | Shortens the 15,000 ms the target waits for a provider to answer a token request, so a fixture shows what a provider that does not answer does without waiting out the 15 seconds. It tests the bound, not the 15,000 ms.                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |

For `resolve`, separate successive answers with `;` and addresses within one answer with `,`. The last answer repeats, and `fired` counts the lookups answered. An address can use the form `<checked>><connected>`: the address check evaluates `<checked>`, and the socket connects to `<connected>`. Without `>`, both use the same address. This lets a fixture check a public address and connect to a loopback receiver without sending a packet off the machine. Scripted answers replace only the underlying DNS resolver: every call to it consumes one answer, including an erroneous second lookup after the address check. The normal address check applies unchanged. The socket translates a returned checked address to its connected address without resolving or consuming another answer. The mapping remains necessary to exercise the public-address check with a loopback receiver.

A `free` fault makes the target read the free space it says on one volume, for
the reserve uploads, restores, and archive exports keep (`blobs`) and for the `disk` component
of `GET /health` (both volumes). Setting it again while a body streams in
changes what the next look at the volume finds, which is how a fixture fills a
volume as the bytes arrive. The check interval is half the reserve, bounded
to 64 KiB through 4 MiB; the target checks when a chunk reaches that interval.
A reserve of zero disables these checks. `<bytes>` is a decimal integer from
0 through 9007199254740991. A `size` fault sets the size the reserve is judged against, so a fixture
can make the disk reserve larger than the volume without a small disk.

A bare number in `hold:write` counts every outer audited transaction the target
makes, the housekeeping jobs' own included. Those first run seconds after boot
and again on their cadences, so a bare number can be taken by a job instead of
the request a fixture means. A fixture that means one request's write names its
action.

Every caller selected by a hold waits, and `waiting` in the fault's
listing counts them. An uncounted hold selects every caller. A hold does not suspend a stream's head-read budget or
a read snapshot's lifetime. A target told to stop releases its faults as the
stop begins, so a request held at `hold:stream-open` resumes after the stop
has begun. Fixtures use this to open a stream during shutdown.

A `fail` fault makes the target fail at the point, once. It acts on the nth
time the point is reached after the fault was set, the first unless the
argument says another: `fail:lock=3` acts on the third write. It then stays
listed with the number of times it acted (`fired`), so a fixture can tell that
it acted, and a fault that never acted is not mistaken for a pass. A fault
that has acted does not act again until it is set again. The statement points (`audit`, `inbound-receipt`, `inbound-cleanup`, `export-read`, `housekeeping:<job>` and `job-row`) count only a statement that failed: a run that reaches the point and runs no statement, such as a job with nothing to do, leaves `fired` at 0 and the fault waiting for a reach that can fail.

`<n>` is a decimal integer from 1 through 1000000, without leading zeros.
`<ms>` is a whole number from 1 through 86400000, a day. `<check>` takes the same range as `<n>`. An action argument
starts with a lowercase ASCII letter and contains only lowercase ASCII
letters, digits, underscores, periods, or hyphens. The target validates this
syntax; an action that no write records never fires.

A _write_ is one change made for a caller: a request that changes stored
state. A bulk page is one write, whatever its `atomic` says. A write that
records an audit entry names it by the entry's `action`
([The audit log](spec/events.md#the-audit-log)), and a write point may take that action in its
argument as `<action>`, for the first such write, or `<action>@<n>`, so a
request that makes other writes first does not shift the count. The writes
that announce entries in what needs the owner's attention record no audit
entry, and a write point names them `attention.check`. `fail:audit`
also counts each entry of a page under `atomic: false` that is written or
skipped, and then the page's commit: `fail:audit=items.bulk@2` fails the
second entry, and its page writes the others. A write point
without an action counts every write. A `fail` fault at a write point may take `<action>@always`
instead, and then acts on every such write until it is cleared, as a fault
that does not clear would.

`fail:lock` counts only writes made for a caller. The target's own writes, such
as a bulk-action job's chunks and the housekeeping jobs', are not counted, so a
job that commits between setting the fault and the caller's request cannot take
it.

| Name                               | Reached                                                                                                                                                                                                          | What it does                                                                                                                                                                                                                                                                       |
| ---------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `fail:lock[=<n>]`                  | At the start of each write, before it does any work.                                                                                                                                                             | The write meets the write lock held by something else for longer than the target waits for it, and is refused as `write_contention`. Nothing of the write is done.                                                                                                                 |
| `fail:audit[=<write>]`             | When a write records its audit entry.                                                                                                                                                                            | The statement that stores the entry fails with `SQLITE_IOERR`, as a database fails a statement, so the write and its events roll back. The failure carries the statement and the values it was bound to, as a real one does.                                                       |
| `fail:commit[=<write>]`            | When a write with an action commits.                                                                                                                                                                             | The database refuses the commit with `SQLITE_IOERR` and has ended the transaction, so the target cannot prove whether the commit landed. Nothing did land. The write's outcome is unknown, and the audit entry, which the target reads to settle it, is absent.                    |
| `fail:commit-full[=<write>]`       | The same.                                                                                                                                                                                                        | As `fail:commit`, refused with `SQLITE_FULL`, the volume having no room.                                                                                                                                                                                                           |
| `fail:commit-ack[=<write>]`        | The same.                                                                                                                                                                                                        | The commit lands and the database reports an error for it with `SQLITE_IOERR`, as when its answer is lost. The write's audit entry is stored, which the target reads to settle the outcome as committed.                                                                           |
| `fail:commit-landed[=<write>]`     | The same.                                                                                                                                                                                                        | The commit lands and the database then reports it failed with `SQLITE_IOERR`, so the write is refused as a commit whose outcome is unknown although it landed.                                                                                                                     |
| `fail:inbound-receipt[=<n>]`       | Before each of the two statements that store an inbound receipt, its metadata and then its body.                                                                                                                 | The statement fails with `SQLITE_IOERR`, carrying its values as `fail:audit` does, and the receipt is not stored.                                                                                                                                                                  |
| `fail:inbound-cleanup[=<n>]`       | After a run of `inbound-delivery-cleanup` has removed the deliveries it chose.                                                                                                                                   | The run's next statement fails with `SQLITE_IOERR`, so its removal rolls back.                                                                                                                                                                                                     |
| `fail:export-read[=<n>]`           | Before each page of items that `GET /export` reads.                                                                                                                                                              | The page's read fails with `SQLITE_IOERR`. For an NDJSON export the response has begun by then; an archive export reads every page before it sends a byte, so it answers an error.                                                                                                 |
| `fail:table-rows-page[=<table>]`   | Before each page of rows that `GET /items/{id}/tables/{table}/rows` reads. Its argument is `<n>`, `<table>`, `<table>@<n>` or `<table>@always`: the table's name stands where a write point's action does.       | The page answers `500 internal_error`.                                                                                                                                                                                                                                             |
| `fail:table-rows-scan[=<table>]`   | Before each page of rows that `GET /items/{id}/tables/{table}/rows` would read without the sort keys the server keeps. Its argument is as for `fail:table-rows-page`.                                            | The page answers `500 internal_error`; a page read from kept keys answers as usual.                                                                                                                                                                                                |
| `fail:housekeeping:<job>[=<n>]`    | At the start of each run of the job, scheduled or asked for.                                                                                                                                                     | The run's first statement fails with `SQLITE_IOERR`. A job that runs no database statement (`heartbeat`) is refused.                                                                                                                                                               |
| `fail:job-row[=<n>]`               | Before each item a bulk-action job writes.                                                                                                                                                                       | The item's first statement fails with `SQLITE_IOERR` and the database ends the chunk's transaction, so the items of the chunk written before it are lost with it.                                                                                                                  |
| `fail:blob-read[=<n>]`             | Before each read of a blob's bytes from a store.                                                                                                                                                                 | The read fails with `EIO` before it opens the bytes.                                                                                                                                                                                                                               |
| `fail:blob-read-short[=<n>]`       | When each read of a blob's bytes from a store opens.                                                                                                                                                             | The read carries the first half of the bytes it would and then ends cleanly, with no error.                                                                                                                                                                                        |
| `fail:blob-write[=<n>]`            | Before each placing of a blob's bytes in a store.                                                                                                                                                                | The write fails with `ENOSPC`, as a volume with no room fails it, and the store keeps no bytes.                                                                                                                                                                                    |
| `fail:backup-folder-write[=<n>]`   | After the first chunk of each write to the backup folder: a backup's part or manifest, or a blob's copy.                                                                                                         | The write fails with `ENOSPC`, as a volume with no room fails it.                                                                                                                                                                                                                  |
| `fail:blob-delete[=<n>]`           | Before each deletion of a blob's bytes from a store.                                                                                                                                                             | The deletion fails with `EIO` and the store keeps the bytes.                                                                                                                                                                                                                       |
| `fail:stores-record[=<n>]`         | When a change of the store beside the disk, or an adopt of the backup folder, writes the stores record.                                                                                                          | The write rolls back with `SQLITE_IOERR`, so the record and the store in use stay as they were, and an adopt removes its claim from the folder.                                                                                                                                    |
| `fail:stores-record-lost[=<n>]`    | The same.                                                                                                                                                                                                        | The record lands and the target is told it failed with `SQLITE_IOERR`, as when its answer is lost. A change of the store beside the disk keeps the store in use while the record names the new one; an adopt settles its claim in the folder against the record before it answers. |
| `fail:settings-reload[=<n>]`       | When the target reads the settings again after a change of them whose outcome is unknown.                                                                                                                        | The read fails with `SQLITE_IOERR`, so the settings in use stay as they were.                                                                                                                                                                                                      |
| `fail:stream-head[=<n>]`           | Before the read of the log's head that a stream makes as it opens.                                                                                                                                               | The read fails with `SQLITE_IOERR`.                                                                                                                                                                                                                                                |
| `fail:stream-replay[=<n>]`         | Before each page of the log that a stream's replay reads.                                                                                                                                                        | The read fails with `SQLITE_IOERR`.                                                                                                                                                                                                                                                |
| `fail:stream-credential[=<n>]`     | Each time an open stream reads its credential again: before a page of its replay, before a batch of frames, at a heartbeat, and at a commit or the credential's expiry while the reader has yet to take a piece. | The read fails with `SQLITE_IOERR`.                                                                                                                                                                                                                                                |
| `fail:stream-replay-row[=<n>]`     | Each event a plain stream's replay would send, in log order, across pages and streams.                                                                                                                           | The nth row's payload is returned as invalid JSON for that read only. Its ID and stored payload remain intact. Copy streams and other log readers do not count or consume this fault.                                                                                              |
| `fail:stream-replay-untyped[=<n>]` | Each row returned by a plain event stream's replay, counted as `fail:stream-replay-row` counts.                                                                                                                  | The nth row's payload is returned with its item's type removed, so it is valid JSON that names no type, for that read only. Its ID and stored payload remain intact. A row that holds no item is returned as it is.                                                                |
| `fail:session-lookup[=<n>]`        | Each read of a session that a browser sign-out makes.                                                                                                                                                            | The read fails with `SQLITE_IOERR`. The sign-out answers 500, clears no cookie and leaves the session as it was.                                                                                                                                                                   |
| `fail:session-delete[=<n>]`        | Before a browser sign-out deletes its session.                                                                                                                                                                   | The delete fails with `SQLITE_IOERR`. The sign-out answers 500, clears no cookie and leaves the session as it was.                                                                                                                                                                 |
| `fail:session-use[=<n>]`           | Before the target records the use of a browser session.                                                                                                                                                          | The write meets the write lock held by something else, as `fail:lock` does. The request is admitted, no cookie is sent again, and the session's last use stays as it was.                                                                                                          |
| `fail:health-write[=<n>]`          | Each time `GET /health` probes that the database accepts a write.                                                                                                                                                | The probe's write fails with `SQLITE_IOERR`, and the `database_write` component reports it.                                                                                                                                                                                        |
| `fail:transfer:progress[=<n>]`     | Each time the transfer runner saves a transfer's progress.                                                                                                                                                       | The save fails with `SQLITE_IOERR`; a failed save before a write stops the transfer without sending that write.                                                                                                                                                                    |
| `fail:transfer:end[=<n>]`          | Each time the transfer runner saves the end of a transfer.                                                                                                                                                       | The save fails with `SQLITE_IOERR`; the transfer stays open and the runner takes no other until the end is saved.                                                                                                                                                                  |
| `fail:transfer:read-time[=<n>]`    | Each time the transfer runner reads an import's file.                                                                                                                                                            | The time a read may take has passed as soon as it starts; the transfer ends `failed`.                                                                                                                                                                                              |
| `fail:transfer:feed[=<n>]`         | Each time the transfer runner hands the answer of a write to the machine that reads it.                                                                                                                          | The machine panics; the transfer ends `failed` with the report last saved, marked stopped.                                                                                                                                                                                         |
| `fail:event-stamp[=<n>]`           | Each event a write appends to the event log.                                                                                                                                                                     | The nth event is stamped a year after the target's clock.                                                                                                                                                                                                                          |
| `fail:folder-status-report[=<n>]`  | In `PUT /folders/{id}/status`, after the report is stored and before the transaction commits.                                                                                                                    | The request fails with `SQLITE_IOERR` and its transaction rolls back, so the folder keeps its earlier report.                                                                                                                                                                      |
| `fail:attention=<check>`           | Each time `GET /attention` runs the check it names: `health`, `housekeeping`, `connectors`, `folders`, `keys` or `webhooks`.                                                                                     | The check fails, so the answer carries an `unavailable` item naming it. It acts once, on the first run after the fault is set.                                                                                                                                                     |
| `refuse:read`                      | Every read of the database, until the fault is cleared.                                                                                                                                                          | The read fails with `SQLITE_IOERR`.                                                                                                                                                                                                                                                |
| `refuse:write`                     | Every write, before it takes the write lock, until the fault is cleared.                                                                                                                                         | The write fails with `SQLITE_IOERR`.                                                                                                                                                                                                                                               |
| `refuse:write-lock`                | Every write, until the fault is cleared.                                                                                                                                                                         | The write waits for the lock as if another connection held it. When its write wait is spent it is refused with `503 write_contention`; clearing the fault lets a write that still waits through.                                                                                   |
| `refuse:blob-store`                | Each check of the disk store that `GET /health` makes.                                                                                                                                                           | The store does not answer, and `blob_storage` reports `down`.                                                                                                                                                                                                                      |

`<write>` stands for `<n>`, `<action>` or `<action>@<n>`. A target that
cannot fail a point as described says so by refusing its name, and the fixtures
that need it fail rather than skip.

The blob points count a reach by any store and by any caller, including the
target's own background work. With two stores attached, replication reads a
blob from one store and writes it to the other, so it can take a `fail:blob-*`
fault before the request under test reaches the point. A fixture that arms a
blob fault boots a server with the disk store alone (`DISK_ONLY` in
`src/utils/own-blob-server.ts`), or waits until replication has nothing left
to copy, as `blob-cleanup-faults.test.ts` does.

A webhook receiver's answers, status and `Retry-After` header alike, are the
harness's own (`src/utils/webhook-receiver.ts`); the target does not fake them.
The one thing a target scripts for a delivery is a name lookup, with `resolve`,
so that a fixture can answer the same name differently on each lookup and see
which address the delivery connects to.

The disk store's physical holdings are read through `GET /_control/test/blob-stores`,
which `src/utils/store-faults.ts` wraps. With `?hash=<sha256:...>` it answers each attached store's
`id`, `kind`, whether it `holds` that blob and whether the bytes it holds are `intact` (hash to the
name), without a `lose:blob` or `damage:blob` fault changing the answer. It always answers
`spool`, the name and size in bytes of each file the disk store keeps while it receives bytes.

`GET /_control/test/database` answers the `journal_mode`, `synchronous`, `fullfsync`,
`checkpoint_fullfsync` and `foreign_keys` settings of the writer connection and of each reader
connection, as numbers where SQLite answers one.

## Who can reach the hooks

The clock, fault, blob-store and database routes (`/_control/test/clock`, `/_control/test/faults`,
`/_control/test/blob-stores` and `/_control/test/database`) exist only on the private control socket, and only when `MARFA_TEST_HOOKS` is
`true`. They are never on the HTTP listener, and a Rust server built without the
`test-hooks` feature, as a release is, refuses to start with the setting. It logs
a warning at boot when the hooks are on. `spec/instance.md`, "Test hooks", holds
these rules.

## The device's binding

The device fixtures reach the device two ways. The `marfa` binary
(`MARFA_DEVICE_BIN`) runs one call at a time on a working copy it holds for
that call alone. The binding (`MARFA_DEVICE_MODULE`, the Node module `napi
build` writes) is for the rules a command cannot reach: a call that starts
while another waits on the same working copy, a follow told what its caller
was last told, a call held at a point, a wait read without being spent. Any
device is judged by the binding fixtures when it supplies what follows.

- **The module.** Each fixture loads it in a new process,
  `src/device/binding-host.mjs`, which the fixture talks to over IPC. A
  call that blocks its thread, as the engine's synchronous ones do while they
  read from the server, would otherwise stop the scripted server in the
  fixture's process answering it. Each request carries an `id` and is answered
  with the same `id` in whatever order the calls end, so two calls on one
  working copy can be in flight at once. The module exports the working
  copy's calls as `MarfaCore`, `Stop` and the changes a follow tells, told
  apart by `kind` (`applied`, `catalogChanged`, `serverUnreachable`,
  `serverReachable`, `queueDrained`, `queueNotDrained`, `saved`,
  `watchFailed`). A call that waits on the server, `withdraw` and `discard`
  among them, answers a promise. The adapter in
  [`src/device/binding-adapter.ts`](src/device/binding-adapter.ts) defines the
  calls and result shapes the fixtures use; the host translates them to the
  module's methods.
- **Trashing and purging.** `previewTrash(ids)`, `trashItems(preview)` and
  `purgeItem(id, version?)` each answer a promise, so that a fixture can write
  while a trash or a purge is held at the server. The module has no call that
  changes a folder's settings, so a debug build offers
  `testHooks.changeFolder(core, id, changes, version)` for a fixture to send one
  while a removal holds the folder.
- **Folders.** `Folders` provides `add`, `list`, `status`, `sync`,
  `confirmFirstSync`, `confirm`, `restore`, `remove`, `remembering`,
  `forgetRemembered`, and `watch`. Calls
  other than `watch` return promises, including while they ask a watch to let
  a folder go. `watch` returns a subscription synchronously and throws if it
  cannot open the folder. Watch events include `handedOver`, `takenBack`,
  `watchedAgain`, `heldElsewhere`, `removed`, and `unlisted`; its subscription ends once. Each fixture's host
  uses an isolated registry. Debug methods retain an open folder across calls
  (`testOpen`, `testClose`) and expose its existing `testScan`, `testPull`,
  `testSubmitSettingsFile`, `testCatchUp`, `testHydrate`, and `testDrain`
  operations. They let a fixture change the directory or the copy between
  opening the folder and working it.
- **Dispatcher callbacks.** Node delivers callbacks on its event loop. A
  binding that calls listeners on the engine's dispatcher thread is tested
  with `testHooks.probeReentry(core)`: a debug listener runs on that thread,
  attempts a hydration and catch-up, and records their errors in `answers()`.
  `stop()` unregisters it. The fixture proves both calls are refused from the
  callback and that they can succeed outside it.
- **`toldUnreachable`.** `follow` and `watch` take it as an optional last
  argument. It says the caller was last told `serverUnreachable` by an earlier
  one. A `follow` then tells `serverReachable` when a stream first takes an
  event or goes live, and a `watch` when the listener joins a held stream that
  is taking events; neither tells `serverUnreachable` again before.
- **Holds.** The engine reaches named points, and a fixture arms one so that
  the engine waits there until the fixture releases it. `testHooks.hold(point)`
  arms a point, `testHooks.release(point)` lets go of what waits at it and
  disarms it. `testHooks.observe(true)` enables reach counters;
  `testHooks.observe(false)` disables them without resetting their values.
  The binding fixture host enables observation when it loads the module.
  `testHooks.reached(point)` counts the times the engine has reached it while
  observation is enabled, and `testHooks.waiting(point)` counts the calls
  held at it now. A point is reached by a call on the engine's own thread, so
  a fixture waits for `waiting` before it acts on a held call.
  - `hydration-replacing`: after a hydration has begun to replace the copy,
    before it reads the first item.
  - `recovery-drain-asked`, `recovery-drain-found-none`: a held stream's drain,
    when it asks to drain and when it finds no work left.
  - `drain-waiting`: a drain tried to acquire the drain lock and found another
    call holding it. The fixture can hold that waiter while the first drain's
    request remains in flight.
  - `follow-waiting`: a follow that waits for a first hydration.
  - `table-fill-claimed`: a fill that `holdTable` or `fillTables` started,
    once it holds the stream and before it reads a table.
  - `table-fill-ended`: such a fill, after its last read and before it lets
    go of the stream.
  - `follow-claiming`: a follow that has found the copy current, before it
    takes the stream.
  - `stream-waiting-for-fill`: a hydration, catch-up or follow that found
    such a fill holding the stream, once per call, before it waits.
  - `answer-dropped`: an answer reached a request that nobody waited for.
  - `catalog-replacing`: a refresh of the catalog has written the item types
    and not yet the edge types, inside the transaction that replaces both. A
    reading handle that reads then must answer from the catalog before the
    refresh.
  - `folder-give-way-read`: before a give-way read starts;
    `folder-give-way-withdrawn`: after withdrawing local placement writes,
    inside the transaction that replaces them with the server's placement.
  - `folder-scan-read`: after reading a file's bytes, before recording the
    scan; `folder-status-catalog`: between loading the item and edge catalogs
    from the status snapshot. In debug builds, `folder-status-edge:<id>`
    records each edge type in the loaded status catalog, so a fixture can
    identify its revision even where both catalogs produce the same status.
  - `folder-watch-turn`, `folder-file-changed`, `folder-pass-start`,
    `folder-pass-ended`, `folder-full-scan`, and `folder-quick-scan`: the watch
    loop, a filesystem change, and its pass and scan boundaries.
    `folder-pass-pull`: a pass that has scanned and sent, before a pull it
    runs. `folder-render`: each item's file the folder renders.
    `folder-render-missed`: a watch's hourly render of every file rewriting
    one that the watch's choice of the files to render had left out.
  - `folder-handover-wait`, `folder-handed-over`, and
    `folder-take-back-wait`: an asking call's wait, its acquired folder, and
    the watch's retry before taking it back. `folders-watch-polled` observes
    the registry supervisor's turn.
- **Failures.** `testHooks.fail(point, on)` makes the engine fail where it
  reaches `point`, and `testHooks.fail(point, false)` stops. The engine counts
  each reach as `testHooks.reached` does. Four points fail: `table-fill-read`,
  which fails a device's read of a table to fill it as an unreachable server
  fails it, before the request is sent; `data-version`, the read a reading
  handle's watch makes to learn that another process saved;
  `replace-refused-make`, which fails the replacement of a refused store after
  its empty store has been made, so the old store is put back; and
  `folder-selection-narrow`, which makes a watch's pull choose no file a
  change reaches, so the hourly render of every file has one to find.
- **Listeners and stores.** `watch` can be called more than once on one working
  copy, and each call is a listener. The host can make a listener block in each
  change, throw from one, and open the store the moment it is told it ended
  (the role the new handle is given says whether the watch had let go of it);
  it can let go of its own core and collect it, so that a watch is the only
  hold left on the store; and it can open the same store to read, in a second
  process (`harness.reader()`), as an app's helper does.
- **A stream the fixture speaks on.** The scripted server's held stream can
  name a `StreamFeed`. The fixture pushes frames to the streams open on it,
  so a change is told after a listener has joined, and the feed counts the
  streams it was asked for.
- **The clock.** `testClock.manual()` sets the clock the engine waits by to
  one that moves only where `testClock.advance(ms)` moves it, and
  `testClock.waits()` lists the waits the engine has asked of it and the clock
  has not reached, each as the milliseconds asked and the milliseconds left.
  Set it before the calls whose waits are read. A wait asked of the system
  clock is not moved to the manual one. `testClock.manual(false)` goes back.
  The wait between held streams, the two measures of a stream's age (how
  long it has been held and how long it has been silent), and a reading
  handle's save polling and read-failure backoff use this clock. Folder
  watch settling, periodic scans, hydration retries, placement rereads, rename
  grace, supervision, and handover deadlines use it too. The rename journal
  uses a wall timestamp derived from the same manual elapsed time. Filesystem
  events remain real; advancing the clock does not manufacture them.
- **Faults.** `fault(faults)` sets the debug build's `MARFA_TEST_FAULT` in
  the host from the next call on, in the form the `marfa` binary reads from
  its environment, and `fault(null)` takes it away. The host is one process
  for the whole fixture, so a fault set in the fixture's own environment does
  not reach it. `clock-offset=<ms>` moves the clock the store stamps its
  times by, so a fixture can let a claim lapse. `whole-stream=<ms>` sets how
  long one opening of a catch-up's stream may last, which is two minutes
  otherwise.

A release build has no `testHooks`, no `testClock` and no faults: a fixture
that uses them fails on a module built `--release`, naming that. The module's build
needs the `napi` command its `pnpm-lock.yaml` pins, and the fixtures refuse a
module older than the binding's or the engine's source.

## The request log

The status gate, `pnpm check:statuses`, reads the target's stdout. The target
writes JSON objects, one per line, and nothing else to stdout. Anything else
the process prints goes to stderr, which the adapter
keeps in `<state>/server.stderr` and the gate does not read.

A line with a string `level` and a string `message` is a log record, and the
gate skips it. Any other line is a request record, with the fields of `LogEntry`
in `core/marfa-server/src/log.rs` (`Request`):

| Field         | Type    | Notes                                                                                                                           |
| ------------- | ------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `timestamp`   | string  | ISO 8601.                                                                                                                       |
| `request_id`  | string  |                                                                                                                                 |
| `method`      | string  |                                                                                                                                 |
| `transport`   | string  | `http` for the public and tunnel listeners, `local_socket` for the private socket.                                              |
| `path`        | string  | The concrete path.                                                                                                              |
| `route`       | string  | The route template, as the document spells it. Absent when no route answered.                                                   |
| `status`      | integer |                                                                                                                                 |
| `duration_ms` | number  |                                                                                                                                 |
| `key_id`      | string  | Present when a key, an app or the owner's browser made the request: the key's ID, the app's sign-in ID or `owner:<session ID>`. |
| `error_code`  | string  | Present on a refusal that has a code.                                                                                           |

The gate fails on a line that is not JSON, is not an object, or is a request
record missing `method`, `path`, `status` or `transport`. It names the file and
line and shows the start of the line. A request that no log line reaches is a
request nothing checked, so an unreadable line is a failure and not noise.

## How the score is counted

`pnpm rust:score --reports <dir> [--platform <name>] [--projects <a,b>] [--markdown <file>]`
reads every `vitest.json` under `<dir>`, one per shard, and prints the score.
`--platform` names the machine the reports came from, `process.platform` by
default, and `--projects` limits the score to some of the five projects. The
command stops with an error when a report names a file of a project that
`--projects` leaves out, because that file would go unjudged. CI writes it to
the job summary of `Rust contract score` and of `Rust contract score on macOS`.

- A test passes when Vitest reports it `passed`. A skipped or todo test is not
  passing, and still counts in the total, with two exceptions, which the
  summary lists and leaves out of the count:
  - A test that runs on one platform alone, which takes `ON_MACOS` from
    `src/utils/platform.ts` and so carries `meta.onlyOn`, when it is skipped
    on another platform. On its own platform its skip is not passing.
  - A test that sets `meta.unobservable` to the reason just before it skips,
    because the machine cannot show what it asserts. A test pins the one test
    that does.
- A file passes whole when a report names it, it lists at least one test, every
  test passed, and the file did not fail around its tests, as when an
  `afterAll` hook throws after every test passed.
- The score is tests passing out of all tests, by file and by project, over the
  five projects the server's half has: `correctness`, `compliance`, `sync`,
  `device` and `cli`. A file on disk that no report names counts with nothing
  passing and shows as "not reported".
- A file's total is the tests its report lists. The command does not list the
  tests itself: a report names every test of a file that loaded, skipped ones
  included, so a file never lists fewer tests than it holds. A file that
  failed to load fails, as broken or for listing no test. Reading
  the files without running them gives a count that differs from the run's for
  tests written once for several inputs, so it cannot judge a file.
- The shards run with `--retry=1`. A test that fails is run once more. One that
  passes on the retry counts as passing and is listed by file and title, with
  the first line of its first failure, in the Markdown and as a warning
  annotation, so a flaky test is never hidden. A test that fails on both tries
  does not count as passing. Vitest's report has no retry count: a test that
  passed on a retry is `passed` with the failure of its first try still in
  `failureMessages`.
- The command exits with an error when a fixture file of the scored projects
  does not pass whole or no report names it, when two reports name one file,
  and when there is no report at all. A report of a file outside the five
  projects is ignored, and one of a file the run does not owe (a project left
  out by `--projects`, or a `*.decision.test.ts`) is counted and never fails
  it.
