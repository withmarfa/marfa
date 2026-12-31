# The contract

The rules Marfa must keep. Its readers are mostly agents that build Marfa or build on it, and that search it for the rule they need rather than read it through. Each rule is a statement that names the fixtures under `src/suites/` that assert it.

The docs explain Marfa to people. This folder only says what Marfa does.

This file is the standard every chapter is written to. `src/utils/spec-form.test.ts` checks what a machine can check, and review checks the rest.

## The chapters

The contract has two halves.

**The server's half** says what the server answers over HTTP. The committed `openapi.json` is the document the server is held to. `pnpm check:statuses` holds what the server answers to it, so where the two disagree, one of them is fixed.

- `folder-status.md`: folder-copy sync reports, their canonical sign-ins, receipt ages, current and historical totals, the folder inventory, and the folder's directories with their placed-file counts.
- `items.md`: items, their lifecycle, bulk writes, metadata, tags and extensions, the folder operation that writes `system.folder`, and links and the tombstones a purge leaves.
- `views.md`: views, the saved lists of items written as `system.view`, their query, sort and group, the operations that create, change and delete them, and the one that lists their items.
- `types.md`: the type registry, its grammar, inheritance, enforcement levers and a type's link.
- `plugins.md`: a plugin's bundle, installing it, a newer version that only adds, the provenance it records, removing it, its connector, its connector's settings and secrets, the connector hosts that run connectors, its connector's mapping, what the connector's key may write and remove, rewriting existing items, pausing its connector or asking it to run now, and the mapping previews it renders.
- `tables.md`: the tables a type declares, their columns and how a column totals, down a chain of types, through evolution and into an archive.
- `conversations.md`: the shipped type `core.conversation`, its `messages` table, appending and reading the latest messages, and listing conversations by their latest message.
- `edges.md`: edges, edge types, hydration and traversal.
- `versions.md`: versions, snapshots, the 409 envelopes and server-side merge.
- `reach.md`: the copy stream, conditional reads, and the reach that certifies what a working copy holds.
- `blobs.md`: uploads, downloads, ranges and the blob link.
- `stores.md`: where a blob's bytes live, the copy record, and the rules that keep them.
- `housekeeping.md`: the jobs the server runs on itself.
- `transfers.md`: the transfer, the server's reading of a spreadsheet and its writing of the file's items or rows: starting, previewing and confirming, where the file's columns go, how values, keys, an item's own time and links are read and written, what changed since the preview, canceling, who may use it, exporting, its limits, and what happens when the server stops.
- `updates.md`: the check for a new release, reading whether one is ready, and the update a server installed as a service makes of its own programs.
- `connectors.md`: a program outside the server that has a connector registration: it registers under the key a connector host minted for an installed plugin's connector, heartbeats, reports its runs, holds its registration, and keeps its state and agreements on the instance.
- `inbound-webhooks.md`: a connector's inbound endpoints, the operation a sender posts to, and the deliveries a connector reads and marks handled.
- `events.md`: the event stream, its frames and filters, and outbound webhooks.
- `search-and-filters.md`: the query grammar every listing shares, search, the counts, the lookup by link, natural key or id, and the export of items.
- `archive.md`: the archive an export writes and a restore reads: its entries and manifest, what it carries, and what a restore takes from it.
- `occurrences.md`: how `GET /occurrences` unfolds a series across zones and clock changes, what a window includes, and what a write may store as a schedule.
- `keys-and-oauth.md`: keys, what they reach and their levers, and sign-in: discovery, registration, authorization with consent, tokens, grants, an app's own data, the device grant and the sign-in pages.
- `mcp.md`: the MCP endpoint, who may call it, the tools a credential is offered, and how the tools guard the items they change and the files they fetch.
- `authentication.md`: owner passkeys, their browser sessions, password-lock independence and removal, and changing the password.
- `instance-claim.md`: setup proof, the one owner, browser handoff and password recovery.
- `cloud.md`: linking the instance to Marfa Cloud, what the server sends it, the secrets of a link, the sign-in address a link moves, and unlinking.
- `instance.md`: what an instance says about itself, and the identity it answers to.
- `errors.md`: the error envelope and every code the server sends.
- `coverage.md`: every published operation, with its fixture and status.

**The device's half** says what a device and the CLI do: a client with a local working copy and a queue, and the program that drives it. No server is the source for it, so these chapters are. An implementation that disagrees with them is wrong.

- `device.md`: the working copy, the slice, hydration, catch-up, and what a device never does locally.
- `queue-and-verdicts.md`: the queue, the version on every write, the six verdicts, and which failures retry.
- `cli.md`: the `marfa` program: its profiles, the server it talks to and the contract it names, its keys, stores, drain, output and telemetry, the docs site, and the commands for a check for a new release, the bin, an app's data, summaries, connector problems, export, restore, importing and exporting rows and items, and the link to Marfa Cloud. A folder command's rules are in the `folder-` chapters, which use the word folder for the `system.folder` on the instance and directory for the place on a machine's disk that follows one (`GLOSSARY.md`).
- `folder-setup.md`: setting a directory up to follow a folder: binding and settings, the first sync, the machine's registry, the record of watches, handing a directory to a command and syncing from login.
- `folder-documents.md`: what a document is to a directory: which files it admits, a document's fields, name, title, versions, edge lines and links, and the files it cannot read.
- `folder-files.md`: files on disk: identity and placement, writes and recovery, deletion, paths and links, and another directory's file.
- `folder-sync.md`: keeping a directory in step: keeping up, watching, pausing a directory's sync, a part a watch cannot watch, pulls and pushes, and the reports a directory sends.
- `folder-guards.md`: what a directory holds back until a person confirms: removals and additions, size and status, and files outside the query.
- `folder-speed.md`: what a quick pass and a full pass of a watch read and render, how often a full pass runs, what a watch does for a part of a directory it cannot watch, and how long a watch waits for a file to settle.

## Compatibility

The contract version is the integer in `info.version` of `openapi.json`. It names the compatibility line, so it changes only with a change that breaks the line, and an addition leaves it as it is. A new minor release before 1.0 may break the line, and its release notes say what changed and how to move; from 1.0 a break needs a new major version.

Within one 0.x minor release, five rules hold:

1. **A server may add.** An operation, a field, a code, an event type or a feature that is new does not break a client built for the contract.
2. **A server never changes or removes what exists.** What a client reads keeps its name, its shape and its meaning.
3. **A client ignores what it does not know.** A device reads a member, a feature or an event type it does not know as it reads an answer without it (`device/answer-added-members`, `device/event-type-unknown`), and a restore skips a field or a line kind it does not know (`archive/restore-unknown-field`, `archive/restore-unknown-line-kind`).
4. **Every client names its contract version.** A device sends it in `X-Marfa-Contract` on every request but a read of the root or of `/health` (`device/contract-sent`), and the server refuses a request that names another (`instance/contract-request-other`).
5. **A build opens what an earlier build of the same minor stored.** A server upgrades its database (`instance/upgrade-migrates-older`), a device upgrades its store (`device/schema-upgrade`) and a restore reads an archive of every version up to its own (`archive/restore-version`).

The first two rules compare one release with another, so no fixture holds a single build to them: a change to `openapi.json` or to a statement is reviewed against them. The upgrade of a store is held by stores that releases wrote, frozen in the repository (`device/store-upgrade.test.ts`). The upgrade of a database is held by a database a release wrote, frozen in the repository (`compliance/upgrade-from-release.test.ts`). A restore is held the same way by an archive a release wrote (`compliance/restore-release-archive.test.ts`).

## How a statement is written

```markdown
### `housekeeping/run-unknown-name`

When a caller holding `instance.maintain` asks to run a name the server runs no job under, the server MUST answer `404 housekeeping_job_not_found`.

**Reason:** optional, when the rule does not explain itself.

**Tests:** `compliance/housekeeping.test.ts › answers 404 for a name the instance does not run, where a listed one runs`.
```

A statement has four parts, in this order:

1. A level-3 heading that holds only its ID.
2. The rule.
3. An optional reason.
4. Its tests.

Statements sit under `##` headings that group them. A `##` section may open with a short introduction, which states no rule.

### The rule

- **One sentence, one requirement.** A rule says one thing the subject does or never does. A list of fields in one answer is one requirement. A status and a separate side effect are two.
- **Self-contained.** A rule reads correctly on its own, found by a search, without the statements around it. It names what it means in full, and points at another statement only by ID.
- **Keywords.** The key words MUST and MUST NOT are to be interpreted as described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in all capitals. A rule holds exactly one of them. The contract uses no other BCP 14 keyword, because a rule that may or may not hold cannot be tested.
- **Pattern.** Each rule follows one of the EARS patterns:

  | Pattern               | Form                         |
  | --------------------- | ---------------------------- |
  | Always                | The server MUST …            |
  | On an event           | When …, the server MUST …    |
  | In a state            | While …, the server MUST …   |
  | With a feature        | Where …, the server MUST …   |
  | On something unwanted | If …, then the server MUST … |

  A rule may combine a feature or a state with an event or an unwanted condition: "Where enrichment is on, if …, then the server MUST …".

- **Subject.** The subject is the server, a device or the CLI:
  - **The server** is any implementation of the server's half.
  - **A device** is the engine every native client embeds (`core/`). The fixtures assert a rule about a device through the CLI. It holds for an app built on the Swift SDK or the Node module where that library exposes the operation the rule names.
  - **The CLI** is the `marfa` program, for what only it does.
- **Observable.** A rule says what a client, a sender or an owner can see: a status, a code, a field, a stored value, a file on disk. It never says how the server does it. A transaction or a lock appears only as the effect a client can see.

The server's log and telemetry output is a surface an operator observes, so a rule may say what that output carries or leaves out. The log lines and request records are what the adapter's `log` command prints, and the exported traces and error reports are what a collector the operator runs receives (`TARGET-INTERFACE.md`, "The adapter", "The request log" and "The clock").

### The reason

A reason says why the rule exists, in one or two sentences, so that an agent changing the code knows the behavior is meant and what it protects. It holds no requirement and no test. Leave it out when the rule explains itself.

### The tests

- **Tests** names each fixture that asserts the rule, as `` `<project>/<file>.test.ts › <test title>` ``. A citation that continues the same file is written `` `› <test title>` ``.
- **A cited fixture asserts what the rule says:** the same status, the same code, the same field, the same bound. `src/utils/spec-citations.test.ts` fails when a cited file or title does not exist.
- **A rule no fixture can assert yet** says `**Tests:** waiting on #<issue>.`, naming the open issue that makes it testable.
- **A rule judged not worth a fixture** says `**Tests:** none, closed in #<issue>: <reason>.`, naming the closed issue that asked for the fixture and judged it not worth building, and why no fixture asserts the rule. Use it only when a fixture would need conditions CI cannot provide, such as a signed-in iCloud account.
- **Never the server's own tests.** A rule never cites tests under `core/`. The contract judges any server, so only fixtures that reach a server from outside prove it.

## IDs

- **Every statement has an ID,** `<chapter>/<name>`, such as `housekeeping/run-unknown-name`. The chapter is the file's name without `.md`. The name is lowercase words and numbers joined by hyphens, starts with a word, and is at most 40 characters.
- **An ID is a name, not a summary.** It is never changed to follow a change in wording.
- **An ID is never given to a different rule.** When a statement is removed, its ID goes with it.
- **A reference is the ID in code font,** in a chapter, a code comment or a document: `` `housekeeping/run-unknown-name` ``. The ID is also the statement's heading, so a link reaches it.
- **Never a number.** `src/utils/spec-citations.test.ts` reads every file in the repository and fails on an ID that names no statement, and on a statement referred to by a number, naming the file and the line.

## Words

- The words are the ones in `GLOSSARY.md`, in American English.
- Nothing but rules. A section may open with a sentence or two of context; no prose restates a rule or explains Marfa. The heads of `folder-files.md` and of "A server restored to an earlier point" in `device.md` also list what Marfa promises and what it doesn't. Each promise names the statements that carry it, and a case that the list says Marfa doesn't promise is a limit, not a missing rule.
- No em dashes.
- No history: a chapter says what holds now, never what changed or what was removed.

## What the fixtures run against

**The server's half** runs against one locally booted server on SQLite, with one dataset:

- Each fixture file mints its own key with a `source` unique to the file.
- Every item a file writes carries that source, or one built from it that the file's own keys claim.
- Management and owner operations use their named permissions; claiming the instance and recovering the owner's password use the private local command.

**The device's half** runs against a scripted server the fixture controls. A device must reach verdicts for failures the real server cannot be asked for, such as a dropped connection, a server at rest, a spent credential or a retry ceiling.

`device.md` lists what the real server cannot produce for the device's half, and why. `src/suites/device/fidelity.test.ts` asserts that every scripted answer the real server can also give matches the real one.

## Outside the fixtures

- **Enrichment and OCR are off for a run.** The enrichment statements in `housekeeping.md` are asserted by fixtures that each boot a server of their own with enrichment on.
- **Rate limiting is off for a run.** A run mints and revokes one key per file, which would spend the key operations' allowance. That allowance, and what a caller past it is told, is `keys-and-oauth/keys-rate-cap`, asserted against a server booted with the limiter on, and so is a credential's allowance across every operation (`keys-and-oauth/credential-rate-cap`). The caps of the sign-in doors are asserted on the run's server, since they do not depend on the switch.
- **Instance claim.** Normal server fixtures obtain machine authority through the private local listener, claim the owner through the production claim operation, then issue ordinary credentials through authorized operations; dedicated claim fixtures start unclaimed.
- **Operating-system authority.** Public HTTP conformance can prove that network requests cannot reach the private control operations; it cannot prove file ownership, socket modes, unsafe-path rejection or refusal of a different OS account, which are exercised separately by the platform CI checks and packaged-container checks.
