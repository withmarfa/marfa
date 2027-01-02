# Marfa

Marfa's server, the Rust core every native client embeds and the `marfa` command line, all under `core/`, and the contract they are held to, under `conformance/`. `packages/` holds the TypeScript client. The Swift SDK lives in `withmarfa/marfa-swift`.

## Where an area's rules are

Read the file for an area before you work there. Your tool may not load it for you.

- **`core/`:** `core/AGENTS.md`. Under `core/marfa-server/`, also `core/marfa-server/AGENTS.md`.
- **`conformance/`:** `conformance/AGENTS.md`. Before you write a contract statement, `conformance/spec/README.md`.
- **`.github/`, `ci/` or `scripts/ci-required.ts`:** `.github/AGENTS.md`.
- **Text in `openapi.json`:** `API-STYLE.md`.
- **A shipped type:** `core/marfa-rules/types/README.md`.
- **Procedures are skills** in `.agents/skills/`: `land-a-pull-request`, `local-server`, `move-pdfium`, `release` and `run-the-contract`.

## Commands

Use Node 26 or later.

- `pnpm install`, `pnpm build`, `pnpm test`, `pnpm typecheck`, `pnpm lint`, `pnpm format:check`.
- `pnpm test:changed` is the quick check before a push: the tests your diff against `origin/main` selects, plus the tests that read files by path, which a diff cannot select. A new test whose verdict depends on a file it does not import goes on the list in `scripts/whole-tree-tests.ts`.
- `pnpm test` does not run the contract's offline checks. Run `pnpm test:offline-lane` after a change to a contract chapter, a fixture's title or a statement.
- The core's commands are in `core/AGENTS.md`.
- Run the `marfa` command line in a test or a script with `MARFA_NO_KEYCHAIN=1`, or with both `MARFA_API_URL` and `MARFA_API_KEY` set.

## What Marfa promises its owner

These hold for every change to what an owner, an app or a key can do.

- **Marfa depends on no app.** Every app reaches it the same way, through the API, the SDKs and the command line, and no app holds a power another app lacks.
- **The command line does every owner task.** Only approving an app's access and adding a passkey need a browser.
- **Only claiming a new instance and recovering a lost password start where the server runs.** Everything else works from any app or key the owner approves.
- **Nothing is restricted without a reason a person would accept:** a standard, a hard fact, or clear harm to the owner's data or security. Safety comes from approval and confirmation, not from making things hard.
- **Marfa sends nothing about itself until its owner sets where.** The test: a stranger installs it and sets nothing, and nothing leaves their machine except as listed below.

### What may name a vendor or leave the machine

Product code (server, command line, connectors, Swift package) carries no vendor token, name or dependency, and no setting sends anywhere by default, with these exceptions only:

1. **The server's PostHog exception report.** It sends nothing until the owner sets the host and the token.
2. **`cloudflared`,** Cloudflare's tunnel connector, which every release carries, pinned in `scripts/release/cloudflared.txt`. It runs only once the owner links the instance to Marfa Cloud.
3. **A connector's sign-in providers.** One table in `core/marfa-server/src/app/connector_sign_in.rs` holds their addresses, and the API document's example repeats them. The server calls a provider only to finish a sign-in that the owner started, or to refresh its access token when that connector asks (`plugins/sign-in-only-request`).
4. **The release check,** on by default (`update_check_enabled`) so that owners learn about fixes. It asks GitHub for the latest release, with the user agent `marfa-server` and no instance-specific data. An update that the owner starts downloads the release's files and the proof of who made them (`updates/swap-proof-host`, `updates/swap-redirect-host`). `core/marfa-server/src/app/updates/feed.rs` holds the address and every host that the check or an update may reach, and a release build does not compile with another feed.
5. **The connector host's daily update check,** on by default and turned off with `marfa-connector-host updates off`. It asks GitHub for the newest withmarfa/plugins release and downloads that release's build attestation and archive, and sends no instance-specific data. On a Mac that has an Apple bridge signed by WithMarfa's team, the same check also asks GitHub for the newest withmarfa/apple-bridge release, and downloads it when it is newer; those requests carry nothing about the instance either. The updates section of withmarfa/plugins' `host/README.md` describes both.
6. **A plugins release that the owner asks for.** `marfa plugins install` with a plugin's name and `marfa hosts install` download the release's files and the proof of who built it from GitHub, or from the address in `MARFA_PLUGINS_URL`, with the user agent `marfa/` and its version. The connector host's installer, which `marfa hosts install` runs, downloads its program from GitHub with `curl`. For a plugin that needs the Apple bridge, `marfa plugins install` has the connector host download the newest withmarfa/apple-bridge release, and its own newest release when it is too old to do that. None of these sends instance-specific data.

`ci/no-vendor-in-product.test.ts` and the no-send tests (`core/marfa-server/tests/telemetry.rs`, `core/marfa-cli/tests/telemetry.rs`) enforce this for what this repository ships. withmarfa/plugins and withmarfa/marfa-swift run their own vendor checks.

## The contract

- `conformance/spec/` states the contract, the fixtures under `conformance/src/suites/` assert it, and the committed `openapi.json` is the interface. The server is held to both. Where they disagree, fix whichever is wrong. The docs site is not a source of truth.
- A change to what Marfa does and the change to the contract that states it go in the same pull request.

## Working here

- Read Code Review Rules, at the end of this file, before you build: a finished change is held to them.
- American English in code, comments, commits and prose.
- SQLite is the only database.
- Removed means gone: no shims, aliases or compatibility flags.
- No personal details of any machine or person: no absolute paths, host names, account names, credentials, or a real machine or person as an example value. No time estimates.
- A test sends no telemetry, touches no login keychain and raises no dialog.
- Session notes and logs are written outside this repository, where the session's prompt says.
- Values that software reads live in Infisical, never in a file here. A local `.infisical.json`, which Git ignores, maps a checkout to its project. Run anything that needs them with `infisical run -- <command>`. `.env.example` carries names, never values.

## Getting work to main

- Make worktrees in `.claude/worktrees/`: `git worktree add .claude/worktrees/<name> -b <branch> origin/main`.
- Use scoped Conventional Commits, such as `fix(server):` or `refactor(core):`. The types in use are `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `ci`, `build` and `chore`.
- Work reaches `main` only through a pull request from a feature branch. Never push `main`.
- Open a pull request as a draft, with the sections **Summary**, **Changes**, **Testing**, **Notes for reviewers** and **Checklist**. Fill in the first three and tick every box honestly, or the required check `Pull request description` fails.
- A draft runs only the quick jobs. Marking it ready, and every push after, runs everything the change can affect. The required checks are `Full CI` and `Pull request description`.
- `scripts/ci-required.ts` decides which jobs a change runs, and **a job it skips counts as passed**. When a job starts reading a file, change that file's rule in the same pull request.
- Getting finished work to `main` comes first. Run the least CI a change needs. A branch need not be up to date with `main` to merge.
- When `main` fails, fix it first, in one small pull request: a failing `main` fails the checks of every open pull request.
- A session merges its own pull request once the review its risk calls for is done, with that depth stated on the pull request: squash, branch deleted, in stack order. It waits for the required checks, except in the five admin-merge cases the `land-a-pull-request` skill lists. A change to data, access, the contract, a migration or the release waits for `Full CI`, except for a clean update from `main` of a head that already passed it.
- After the merge, remove the worktree and its local branch, as that skill says.

## Versions

- A version exists only as a git tag. Every manifest carries `0.0.0`, and the release stamps the tag in its own checkout.
- Releases are frequent. The session that finishes a logical set of merged work tags it with the `release` skill, unless its brief says not to.

## Speed

Guidance, not rules:

- Measure a change that can affect speed or memory at the size people reach, before and after, and put both figures in the pull request.
- A cost should grow with the change, not with the data.
- A background part with nothing to do uses almost no CPU. A loop that wakes itself is a bug.
- No request holds up the others. A long job runs in pages and lets other requests through.
- After a release that changes the folder watch, measure a watch at rest on a real folder.

## Writing

- Public prose (a README, an issue, a pull request) follows the Google developer documentation style guide. Docs are organized by Diátaxis: tutorials, how-to guides, reference and explanation kept apart.
- `GLOSSARY.md` fixes the vocabulary and the permission names. A pull request is checked against it.
- A change that a reader of docs.marfa.so would notice, or a fault found there, gets an issue on `withmarfa/docs`: what changed or is wrong, why, for whom, and which release carries it. Pages are rewritten from those issues after each release.
- Something with no page yet, such as a new feature or concept, gets its page from whoever builds it, in `withmarfa/docs`, merged once it is released.
- An instruction file such as this one holds only what an agent cannot work out from the code. A procedure is a skill, and reference sits beside the code it describes.

## Comments

The code is the source of truth. Code that reads well matters more than explanation around it. A comment says only what the code cannot, and when in doubt, it goes.

A comment stays for these four reasons only, each in as few lines as it needs:

1. **A constraint from outside:** a platform, library, protocol or vendor behavior we cannot change. Check the claim for the version in use before you write it (the crate or package source the lockfile names, current docs or a quick test), and name the version or link the source. A claim that cannot be settled cheaply is not written, unless it guards working code. Then one line says what not to replace that code with, and the claim goes to an issue.
2. **A trap the code cannot carry:** an ordering, a transaction boundary, a lock, a check and write that must stay one step, a retry, a wait or a workaround that a competent agent reading only the code would "fix" and break. Try a name, a type, an assertion or a test first. In tests and fixtures, this includes why a wait, a count, an order, a clock move or a server of its own is needed, the reason above every `{ retry: 0 }` (`conformance/AGENTS.md`), and the witness of a test that asserts absence.
3. **Public API docs:** on a `pub` item of the core that the bindings or the command line use, and the TypeScript client's TSDoc. Each is a one-line summary, then a refusal, a unit, a sentinel or another condition a caller needs. A name that says everything gets no doc. The bindings carry no copy of text the Swift package's DocC or the TypeScript client already owns. Items inside the server, and private items anywhere, get no doc comment; a trap there is a plain `//` line.
4. **A comment a tool requires:** `// SAFETY:` on every `unsafe` block, a lint suppression's `reason = "..."`, a directive such as `eslint-disable` or `@ts-expect-error` with its reason.

Everything else has a better home, and one fact lives in one place:

| What                                                      | Where                                             |
| --------------------------------------------------------- | ------------------------------------------------- |
| What the code does                                        | The code: names, types and structure              |
| What must stay true                                       | A type, an assertion or a test                    |
| What Marfa promises                                       | The contract, in `conformance/spec/`              |
| Why it was built, and what is left to do                  | The issue                                         |
| How a change was made, and a reviewer's question answered | The pull request and its commits                  |
| A convention or trap across the repository                | This file, or the nested `AGENTS.md` for its area |

So never:

- narration or restating, a paragraph where one line does, or text repeated between layers
- history ("previously", "no longer", "used to"), our issue numbers, people, `TODO` or `FIXME` (file an issue)
- a contract statement's text: give its ID alone, where the code already names IDs

Never edit a generated file by hand. Fix its text where it is generated, which for API text is the server's API descriptions.

`scripts/check-comments.ts`, run by `Quick checks`, catches some of this in the lines a change adds, and doc paragraphs of more than four lines. Review holds the rest.

## Code Review Rules

Report only a real problem: one that breaks the issue's acceptance criteria, a rule written in an instruction file (quote it) or correctness, and say how it fails: the input, state or step, and what goes wrong. If you cannot say how it fails, it is not a finding. Leave formatting, lint and anything CI catches to CI, and skip any convention that is not written down. Check the whole tree, not only the diff, and name each finding by the check it breaks.

The nested files `core/marfa-server/AGENTS.md` and `conformance/AGENTS.md` add review rules for their areas. Read them when a change touches those areas.

- **Done.** The acceptance criteria are met, the change was run for real in the conditions it will meet and not only compiled, new behavior has a test that was seen failing first, and what the pull request claims is true. A test that asserts absence has a witness: the same path with the condition removed produces the thing.
- **True.** A comment, doc, instruction file or contract statement the change touches or leaves untrue is a finding, fixed in the same change. New prose follows the standard under Writing for its kind. A claim of completeness ("all callers updated") is checked by searching, not accepted.
- **Comments.** A comment that Comments bans is a finding, and so is an explanation added to answer a review: the answer belongs in the pull request. So is a cut comment that guarded a trap, an outside constraint or a condition a caller needs.
- **Nothing left behind.** Dead code, shims, old names and references to removed things.
- **Every path.** A permission, check or interpretation of a value holds at every operation, including one the change adds, and in every copy of the logic: the server and the working copy, a fallback, a retry. Nothing is exempted by a name or field someone else controls.
- **Check and write are one step.** A decision is made on the state the write commits, with no wait, retry or asynchronous boundary between. Intent kept for a retry is captured, unchangeable, when it is sent, and announcements follow the order the writes were admitted.
- **Report only what is known.** Success, absence, completeness and current authority are claimed only on evidence that proves them: a refusal does not prove a write never committed, an old receipt does not prove present access, a partial snapshot is not a full inventory. A failure is not cleared by an unrelated operation.
- **Keep what people made.** A refused, failed or uncertain write is kept where the person can get it back, never dropped or rolled over newer work. Clean-up acts only on what it proved gone, and an edit keeps every byte it did not mean to change.
- **Real conditions.** Real clocks and dates, number ranges across languages and SQLite, runtime limits, slow or absent peers, untidy input, other platforms and file systems. One bad item, slow peer or hiccup stays contained and never takes down the batch, the folder or the job.
- **Accepted limits of synced folders and put-back servers.** A server is put back when its data directory returns to an older copy, which `marfa restore` and `marfa backups restore` never do: say which act a finding needs. These are limits, not findings: which name or place wins when two computers change one file at once; a needless conflicted copy; after a server is put back, lost filing (bin, archive, links), what a device had sent before an absence longer than the event log is kept, and text that two writers were changing at the time; and, after a backup goes into a new install, what an app had sent since that backup. Anything else there shows words gone with no copy, or a folder that says it's in step when it isn't.
- **Rare cases.** A finding says what must go wrong first, and how a person gets there. One that needs two or more unlucky things together (a crash or lost answer at one moment, a server put back to an older copy, more than a month away, two writers within the same few seconds, damaged data, input nobody would make) is said in the pull request, not filed. A random search compares before and after: what `main` already does isn't a finding. A guard for a rare case is measured first where nothing has gone wrong. A part that fails review twice comes out, and its limit is written down.
- **Flaky tests.** An unexplained flaky test is a finding: reproduce it, or say exactly why it cannot recur.
- **Nothing leaves by default.** A change that makes anything leave the owner's machine with no destination set, or that adds a vendor name, token, setting or dependency to product code outside the vendor check's allowlist, is a defect.

Mark a finding blocking when it changes how Marfa behaves or breaks a criterion or rule, and a quick fix when it is a name, a stale reference or a wrong count. Keep a problem that was there before the change apart from findings against it, and list it only if it is clearly wrong and would keep coming up.
