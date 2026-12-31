# CI

Read this before you change a workflow, `scripts/ci-required.ts` or a test in `ci/`. The tests in `ci/` hold most of these rules and say what broke. When one fails, fix the workflow, not the test, unless the rule itself is what you mean to change.

## What runs when

- **A draft pull request** runs the quick jobs only. Its gate is named `Draft CI`, so the required `Full CI` stays pending and blocks a merge.
- **A ready pull request, and every push after,** runs every job the classifier says the diff can affect. A failed `Quick checks`, `Typecheck` or `Lint` cancels the rest, and the gate still fails.
- **A run Dependabot starts on a pull request is held.** `Full CI` is never reported, so the merge stays blocked. To run CI, push a commit to the branch, or run `gh pr ready --undo <n> && gh pr ready <n>`. A rerun stays held. Never close and reopen the pull request: Dependabot then drops the update.
- **A push to `main`** runs everything but the `core` job (`core.yml` does that work) and the Rust contract on macOS. A documentation-only push after a green commit runs only `Quick checks`, and `Core checks` is left out when an earlier pass covers it. Only the newest waiting run is kept, so a commit in a burst of merges may have no run of its own.
- **The nightly** of `ci.yml` runs only what needs a Mac and the native readers' fuzz. `core.yml` and `benchmarks.yml` have nights of their own.
- **A dispatch** runs everything but the `core` job, with the Rust contract on macOS only when the `macos` input is set. With `nightly=true` it is the nightly.

A maintainer's machine starts the nightly about 02:30 UTC with `gh workflow run <file> -R withmarfa/marfa --ref main -f nightly=true` for `ci.yml`, `core.yml` and `benchmarks.yml`. GitHub starts scheduled runs hours late, when their Mac jobs compete with pull requests for the organization's five macOS runners. Each workflow's `schedule:` is only a fallback, which does nothing when a nightly dispatch ran in the last 30 hours (`scripts/nightly-covered.sh`). The run name `Nightly run` is how the fallback, the release gate and the classifier recognize one.

## The classifier

- **A skipped job counts as passed,** so a rule that leaves out a job that reads a path is a silent pass. When a job starts reading a file, including through `include_str!` or as a fixture, change that file's rule in the same pull request.
- The first rule that matches a path decides. A path no rule names, or a change to the classifier, runs everything.
- A rule that leaves a path out of a job must be provable from the crates' manifests, the files the program embeds or the fixtures' imports. A path you cannot prove stays on every job.
- A lookup or classification that fails runs the job. Never let a failure skip one.
- **The macOS jobs run only for a path with a macOS-only side.** The command line's own source stays whole in that rule: launchd is the server manager only on a Mac, and the files that drive it carry no `cfg` for the test's search to find.
- **`Core checks` is left out of a push** only when the nearest earlier result of that job on `main` is a pass and nothing since reaches it (`forPush`). The release gate relies on this: a green `ci.yml` run that left the job out is green only through that earlier pass. A macOS fault the path rules miss may show only at night.
- **One gap is accepted.** `Server image` runs `scripts/release/no-test-hooks.sh` and `scripts/release/prove-folder.sh` on the release `marfa`, but a pull request that changes only the command line's or the core's source skips them, because the job is slow. Such a fault fails on `main`, never in a release, since `release.yml` runs the same scripts.
- `Core checks (Linux)` tests `marfa-core` without telemetry, and checks a release build, only off a pull request, so a fault there shows on `main`.

## Rules for a job or workflow

- **A new job of `ci.yml` is a need of the gate** and of `report-failure`, and must not run on a held Dependabot run.
- **Only `ci.yml`, `codeql.yml` and `pr-description.yml` start on a pull request.** The core's live checks reach one through the `core` job of `ci.yml`.
- **Pin every action by full commit, with its version after it** (`uses: owner/repo@<40 hex> # v1.2.3`), so that a tag moved upstream cannot change what a job runs. Resolve the tag with `git ls-remote --tags <url>`, taking the `^{}` line for an annotated tag.
- **Use standard GitHub-hosted runners only,** never personal or paid third-party ones, and a Mac only where a Mac is needed.
- **Install Rust with `.github/actions/rust-toolchain`,** never a floating `stable`. To move the compiler, change `core/rust-toolchain.toml` and the `toolchain rust` line of `core/marfa-enrichment/native/manifest.txt`, with its hashes, together, in a pull request of its own.
- **Set a job's `timeout-minutes` from measured runs, never by guess:** twice the 90th percentile of its successful runs, rounded up to a multiple of 5 and never under 5, or 3 for a job that only reads a result. Give a job with too few runs, a cold cache or an outside service room for its slow run, with the reason beside its entry. Change the workflow and `LIMITS` in `ci/job-limits.test.ts` together.
- Upload an artifact only after a failure, unless `KEPT_ON_SUCCESS` in the same file lists it with its reason.
- **A scheduled workflow ends with a `report-failure` job,** which opens or comments on one issue titled `Nightly failed: <workflow>`. CodeQL is the exception.
- Pushes to `main` queue and are never canceled. Draft and ready runs keep separate concurrency groups: in one group, the later run cancels the other and leaves `Full CI` expected.
- **Advisories fail only a change that can add one,** because one appears without a commit. `advisories.yml` checks them each day, and `release.yml` checks them itself.
- **The vendor check runs in `Quick checks`,** which every change runs, because any product file can breach it.

## Caches

- **A cache key names everything its content is built from.** A restored cache is never checked against the checkout, so a key that leaves a file out serves a stale program as a pass. When the server, the `marfa` binary or the Node module starts to be built from a new file, add it to that key.
- Save every cache but the pnpm store only from `main`.
- **The repository has 10 GB for all caches,** and GitHub evicts past that limit or after seven days unread. A new cache can push out one a slow job depends on, and it needs a family in `scripts/prune-caches.ts`, or its old copies pile up.
- `core/marfa-enrichment/native/pdfium.sh` refuses a PDFium library whose hash `pdfium-libraries.txt` beside it does not name, from a cache too. The `move-pdfium` skill moves it.
- **CodeQL's overlay database stays off** (`CODEQL_OVERLAY_DATABASE_MODE`). With it on, every push to `main` saves a database of about 335 MB that only pull requests read.

## The Rust contract jobs

- `Rust server (release build)` builds the server once, with test hooks. The shards, `MCP conformance` and `Restore drill` boot that build. Every shard waits for it, so add nothing to it that they do not need.
- `Rust server without test hooks` builds what a release ships, and only `compliance/hook-free-server.test.ts` runs against it.
- **Add a shard in `SHARDS` in `scripts/ci-required.ts`, not in `ci.yml`.** The matrix and the projects the score judges both come from that list. The server group is compliance, correctness and sync. The device group is the CLI and device projects.
- `marfa-server` depends on neither `marfa-core` nor `marfa-cli`, so a change to only those leaves out the server group, `MCP conformance` and `Restore drill`.
- **A shard with a failed test must fail,** not only the score. A rerun of failed jobs carries over a job that succeeded, and the score would read its old report again.
- Each shard retries a failed test once, and the score lists a test that passed on the retry. A test listed more than once gets an issue and a fix.
- **When one shard runs much longer than the rest,** re-weigh `conformance/src/utils/shard-weights.ts` from the per-file times in recent shard logs before adding shards. A file cannot be cut, so split one that outgrows its shard, as `device/folders-one-mac-*.test.ts` is.

## The Swift package

- `Swift package` builds `withmarfa/marfa-swift` against the pull request's binding and `openapi.json`. It uses the marfa-swift branch with the pull request's own branch name when there is one, otherwise `main`.
- When it fails, marfa-swift no longer builds against the change. Fix the binding or `openapi.json`, or push a branch of the same name to marfa-swift with the matching fix.
- It runs on `xcode-27` because the package's tools version needs Xcode 27, and `macos-26` stops at Xcode 26.

## The release workflow

The `release` skill says how to cut a release and what the version gate accepts.

- **A release waits for a green `ci.yml` run, a green `core.yml` run and no advisory, and nothing else.** A check moved out of those two workflows, to the nightly or the benchmarks, stops gating a release.
- A nightly dispatch of `ci.yml` and a scheduled run of `core.yml` do not count, because either may have run little or nothing.
- `core.yml` has a path filter, so an earlier run vouches for a commit that changed none of its paths. Changing `paths` changes what a release waits for, and `scripts/release/require-core-run.sh` holds the same list.
- **Release credentials live in the `release` environment, which only a `v*` tag can use.** Only `sign`, `publish` and `tap` name it, and `sign` for a push only. A dispatch is a dry run: it signs ad hoc, reads no secret and never reaches `publish` or `tap`.
- The environment's tag rule, the rulesets on `v*` tags and npm's trusted publisher are settings, not code. A change that names a new environment or secret needs the setting changed with it.
- **A release attests and publishes only what its own run built:** the run's artifacts and image digests, never a copy read from the draft, the release or an existing tag. A draft that holds files of another build is refused.
- Only `publish` holds `attestations: write` and, with it, `id-token: write`.
- Attest the image before the registry sign-out, which drops the login the attestation is pushed with.
- Keep the buildx `provenance` and `sbom` outputs off. Either makes each pushed digest an index of its own, which `imagetools create` would nest under the version's index.
- Published releases are immutable, so a difference found after publishing means the version is abandoned.

## Traps

- **A pull request runs its own copy of the workflow files.** Prove a change to the gate with a throwaway pull request that fails on purpose.
- **A job that reaches its `timeout-minutes` ends as `cancelled`, not `failure`.** `failure()` is false for it, so a `report-failure` job also tests `contains(needs.*.result, 'cancelled')`.
- **A job skips itself when any job it waits for, directly or not, was skipped.** A job after `Check for a nightly dispatch`, which a dispatch skips, carries `!cancelled()` with the result it needs.
- **A job-level `if` cannot read the matrix,** so the shards job runs when either group does, and the matrix holds only the group that ran.
- **A CodeQL path filter cannot skip an inline `#[cfg(test)]` module.** List a Rust file in `.github/codeql/codeql-config.yml` only when its module is compiled for tests alone, and exclude no query.
- **CodeQL analyzes Rust on a push to `main` and weekly, not on a pull request,** so a Rust finding first shows after the merge.
