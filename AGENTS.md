# Marfa

Marfa's server, the Rust core every native client embeds and the `marfa` command line, all under `core/`, and the contract they are held to, under `conformance/`. `packages/` holds the TypeScript client. The Swift SDK lives in `withmarfa/marfa-swift`.

## What Marfa promises its owner

These hold for every change to what an owner, an app or a key can do.

- Marfa depends on no app. Every app reaches it the same way, through the API, the SDKs and the command line, and no app holds a power another app lacks.
- The command line does every owner task. Only approving an app's access and adding a passkey need a browser.
- Only claiming a new instance and recovering a lost password start where the server runs. Everything else works from any app or key the owner approves.
- Nothing is restricted without a reason a person would accept: a standard, a hard fact, or clear harm to the owner's data or security. Safety comes from approval and confirmation, not from making things hard.
- Marfa sends nothing about itself until its owner sets where. Product code (server, command line, connectors, Swift package) carries no vendor token, name or dependency outside the server's PostHog exception report, and no setting sends anywhere by default except as described here. A second exception is `cloudflared`, named in the files that ship it: every release carries Cloudflare's tunnel connector, pinned in `scripts/release/cloudflared.txt`, and it runs only once the owner links the instance to Marfa Cloud. A third is the addresses of a connector's sign-in providers, held in the one table in `core/marfa-server/src/app/connector_sign_in.rs` and repeated in the API document's example: the server calls a provider only to finish a sign-in started through `POST /plugins/{name}/connector/sign-in`, and to refresh the access token of a sign-in an owner finished, when that connector's own key asks through `POST /connectors/{id}/access-token` (`plugins/sign-in-only-request`). A fourth is the release check: `update_check_enabled` is on by default so owners can learn about fixes. The check starts at `https://api.github.com/repos/withmarfa/marfa/releases/latest`. It uses the user agent `marfa-server` and sends no instance-specific data in the request. The address and its host are held in `core/marfa-server/src/app/updates/feed.rs`; a release build fails to compile unless its feed is that address. An update the owner starts downloads the release's files, GitHub's proof of who made them among them, from `github.com`, which redirects to `release-assets.githubusercontent.com` (`updates/swap-proof-host`, `updates/swap-redirect-host`). A fifth is the connector host's daily update check, on by default and turned off with `marfa-connector-host updates off`: it asks `https://github.com/withmarfa/plugins/releases/latest` for the newest release and downloads that release's build attestation and archive from `github.com`, sending no instance-specific data (withmarfa/plugins `host/README.md`, Updates). The test: a stranger installs it and sets nothing, and nothing leaves their machine except the exceptions named here. `ci/no-vendor-in-product.test.ts` and the no-send tests (`core/marfa-server/tests/telemetry.rs`, `core/marfa-cli/tests/telemetry.rs`) enforce it for what this repository ships; withmarfa/plugins and withmarfa/marfa-swift run their own vendor checks.

## Where an area's rules are

Read the file for an area before you work there. Your tool may not load it for you.

- **`core/`:** `core/AGENTS.md`. Under `core/marfa-server/`, also `core/marfa-server/AGENTS.md`.
- **`conformance/`:** `conformance/AGENTS.md`. Before you write a contract statement, `conformance/spec/README.md`.
- **`.github/`, `ci/` or `scripts/ci-required.ts`:** `.github/AGENTS.md`.
- **Text in `openapi.json`:** `API-STYLE.md`.
- **A shipped type:** `core/marfa-rules/types/README.md`.
- **Procedures are skills** in `.agents/skills/`: `release`, `land-a-pull-request`, `local-server`, `run-the-contract`, `move-pdfium`.

## Working here

- American English in code, comments, commits and prose.
- Scoped Conventional Commits, such as `fix(server):` or `refactor(core):`. The types in use are `feat`, `fix`, `perf`, `refactor`, `test`, `docs`, `ci`, `build` and `chore`.
- Make worktrees in `.claude/worktrees/` (`git worktree add .claude/worktrees/<name> -b <branch> origin/main`). Once the work is merged, remove the worktree and its local branch (`git worktree remove`, then `git branch -D`, because git sees a squash-merged branch as unmerged) and run `git pull --ff-only` on `main`. If git refuses a removal, report it rather than forcing it.
- Work reaches `main` only through a pull request from a feature branch. Never push `main`.
- Open a pull request as a draft. Its body carries the sections **Summary**, **Changes**, **Testing**, **Notes for reviewers** and **Checklist**, with the checklist ticked honestly. The required check `Pull request description` fails until they are there, Summary, Changes and Testing are filled in, and every box is ticked.
- A draft runs only the quick jobs. Marking a pull request ready for review, and every push after, runs everything the change can affect. The required checks are `Full CI` and `Pull request description`.
- Getting finished work to `main` comes first. Run the least CI a change needs, and branches need not be up to date with `main` to merge. When `main` fails, fix it first, in one small pull request: a failing `main` fails the checks of every open pull request.
- A session merges its own pull request once the review its risk calls for is done, with that depth stated on the pull request: squash, branch deleted, in stack order. It waits for the required checks, except in the five admin-merge cases the `land-a-pull-request` skill lists. A change to data, access, the contract, a migration or the release always waits for `Full CI`.
- `scripts/ci-required.ts` decides which jobs a change runs, and a job it skips counts as passed. When a job starts reading a file, change that file's rule in the same pull request.
- SQLite is the only database.
- Removed means gone: no shims, aliases or compatibility flags.
- No personal details of any machine or person: no absolute paths, host names, account names, credentials, or a real machine or person as an example value. No time estimates.
- A test sends no telemetry, touches no login keychain and raises no dialog.

## Evidence

- The committed `openapi.json` and the contract in `conformance/` are what the server is held to. Where the server and either disagree, whichever is wrong is fixed. The docs site is not a source of truth.
- A test that asserts absence needs a witness: show the thing was producible before asserting it is not produced.
- A count, a list or a claim that nothing calls something is checked by running the query, never by trusting a comment.

## Speed

Guidance, not rules:

- Measure a change that can affect speed or memory at the size people reach, before and after, and put both figures in the pull request.
- A cost should grow with the change, not with the data.
- A background part with nothing to do uses almost no CPU. A loop that wakes itself is a bug.
- No request holds up the others. A long job runs in pages and lets other requests through.
- After a release that changes the folder watch, measure a watch at rest on a real folder.

## Writing

- Public prose (a README, an issue, a pull request) follows the Google developer documentation style guide. Docs are organized by Diátaxis: tutorials, how-to guides, reference and explanation kept apart.
- A change that a reader of the docs at docs.marfa.so would notice, or a fault found in them, opens an issue on `withmarfa/docs` saying what changed or is wrong, why and for whom, and which release carries it. Pages are rewritten from those issues after each release. Something new, such as a feature or a concept with no page yet, is the exception: whoever builds it writes its page in `withmarfa/docs`, merged once it is released.
- Code comments follow `## Comments`.
- An instruction file such as this one holds only what an agent cannot work out from the code. A procedure is a skill, and reference sits beside the code it describes.
- `GLOSSARY.md` fixes the vocabulary and the fifteen permission names. A pull request is checked against it.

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

So never: narration or restating, history ("previously", "no longer", "used to"), our issue numbers, people, `TODO` or `FIXME` (file an issue), a paragraph where one line does, a contract statement's text (its ID alone, where the code already names IDs), or text repeated between layers. Generated files are never edited by hand: fix their text where it is generated, which for API text is the server's API descriptions.

`scripts/check-comments.ts`, run by `ci.yml`'s `Quick checks`, fails a change whose added whole-line comments carry one of our issue or pull request numbers, `TODO` or `FIXME`, "previously" or "used to be", or that leave a doc paragraph (`///`, `//!` or a `/** */` block) of more than four lines. Lists and code blocks do not count as paragraphs, nor does clap help text (the docs of an item deriving `Parser`, `Args`, `Subcommand` or `ValueEnum`), which `COMMANDS.md` is generated from. Generated files, Markdown and agent files are not checked, and `scripts/check-comments.test.ts` pins the rules. A pattern cannot catch everything this section bans, so review holds the rest.

## Versions

A version exists only as a git tag, created when a logical set of merged work is ready, by the session that finishes that set unless its brief says not to. Releases are frequent. Every manifest carries `0.0.0`, and the release stamps the tag in its own checkout (`ci/version-fields.test.ts`). The `release` skill has the steps.

## Commands

- `pnpm install`, `pnpm build`, `pnpm test`, `pnpm typecheck`, `pnpm lint`, `pnpm format:check`.
- `pnpm test:changed` is the quick check before a push: the tests your diff against `origin/main` selects, plus the tests that read files by path, which a diff cannot select. `scripts/whole-tree-tests.ts` lists those. A new test whose verdict depends on a file it does not import goes on that list.
- `pnpm test` does not run the contract's offline checks. Run `pnpm test:offline-lane` after a change to a contract chapter, a fixture's title or a statement.
- The core's commands are in `core/AGENTS.md`. Run the `marfa` command line in a test or a script with `MARFA_NO_KEYCHAIN=1`, or with both `MARFA_API_URL` and `MARFA_API_KEY` set.
- The `local-server` skill boots a throwaway server, and the `run-the-contract` skill runs the contract's fixtures against one.

## Secrets

Values that software reads live in Infisical, never in a file here. A local `.infisical.json`, which Git ignores, maps a checkout to its project. Run anything that needs them with `infisical run -- <command>`. `.env.example` carries names, never values.

## The contract

`conformance/spec/` states the contract, and the fixtures under `conformance/src/suites/` assert it. A change to what Marfa does and the change to the contract that states it go in the same pull request.

## Notes and logs

Session notes and logs are written outside this repository, where the session's prompt says. `_trash/` and `_archive/` at the root are never committed.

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
- **Flaky tests.** An unexplained flaky test is a finding: reproduce it, or say exactly why it cannot recur.
- **Nothing leaves by default.** A change that makes anything leave the owner's machine with no destination set, or that adds a vendor name, token, setting or dependency to product code outside the vendor check's allowlist, is a defect.

Mark a finding blocking when it changes how Marfa behaves or breaks a criterion or rule, and a quick fix when it is a name, a stale reference or a wrong count. Keep a problem that was there before the change apart from findings against it, and list it only if it is clearly wrong and would keep coming up.
