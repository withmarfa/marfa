---
name: release
description: Cut, check or repair a Marfa release. Tags the next version on a green commit of main, follows release.yml job by job, checks the release files and their proof, the server image, the npm package and the Homebrew tap, and finishes a failed or partial run. Use when asked to release, tag a version, check a release, or fix a release run.
---

# Cut a Marfa release

A release is a git tag `v<version>` on a commit of `main`. Pushing the tag runs `.github/workflows/release.yml`, and nothing else publishes. A `workflow_dispatch` run of the same workflow with a `version` input is a dry run: it builds, signs ad hoc, and proves everything, and publishes nothing. The Developer ID, the tap token and npm's trust belong to the `release` environment, which only a `v*` tag can use, so a dry run neither signs with the Developer ID nor notarizes.

## The version

- Every manifest in the tree carries `0.0.0`, and `ci/version-fields.test.ts` refuses any other. A version exists only as a tag. `release.yml` stamps it into every manifest in its own checkout with `scripts/release/stamp-version.sh`; never run that script in yours.
- The next version is the highest released `v*` tag plus a patch (`0.1.3` then `0.1.4`), or the next minor at patch 0 (`0.1.3` then `0.2.0`), which is for a breaking change. `Read the version` accepts nothing else. It refuses a version that goes back, skips one, repeats a released one, or has a major above 0 (a `1.x` needs the gate changed on purpose). The first `v0.1.0` follows the last `0.0.N` this way, and no `0.0.N` is released after it.
- Find the highest tag. A version in `scripts/release/abandoned-versions` is tagged but never released, so the gate passes over it and the previous release is the highest tag not listed there. The script reads the remote's tags and skips those versions:

  ```bash
  node scripts/release/newest-release.ts
  ```

## Before you tag

1. Choose the commit: the head of `origin/main`, or an earlier commit of `main` after the previous release.
2. Check that a `ci.yml` run on a push to `main` passed for that exact commit. `Require green CI` refuses a tag without one:

   ```bash
   gh run list --workflow ci.yml --commit <sha> --event push --json conclusion,headBranch
   ```

3. Check that `core.yml` passed for the commit. `Require green Core` refuses a tag without it. The live checks on macOS (the command line, the folder watch, the Swift package) run in `core.yml` on a push to `main` that touches the core, and its `paths` filter skips other pushes. A commit with no run of its own is vouched for by the nearest earlier run on `main`, when no commit since changed a path the filter lists. A run that failed, was cancelled or timed out, or is still running, refuses the release, and so does a comparison that fails for any reason but a 404 (re-run the job); for a run still going, wait for it and re-run the job:

   ```bash
   gh run list --workflow core.yml --branch main --json headSha,status,conclusion,createdAt --limit 10
   ```

4. Check that the previous tag is a published release, not a draft (`gh release view v<previous version> --json isDraft`). `Read the version` refuses a version whose predecessor is only tagged and not listed in `scripts/release/abandoned-versions`, or that is itself released already.
5. WithMarfa's release automation (the "Marfa Releases" scheduled task) writes an "Upgrading" line in every release's notes after you publish, from the migrations folder (`core/marfa-server/src/db/migrations/`), `archive::VERSION` (`core/marfa-server/src/app/archive/mod.rs`) and the device store's `SCHEMA_VERSION` (`core/marfa-core/src/store/open.rs`) between the previous tag and this one. In your hand-back, name any of those that changed.
6. The contract version is the integer in `info.version` of `openapi.json`, and it changes only with a break. Change it in a pull request merged before step 1, so the commit you tag and its CI run carry it: for the release that cuts `v0.1.0`, set it to 1 and run `pnpm generate`, and for a new minor that breaks compatibility, raise it by one the same way.
7. To prove a change to the release itself or to the native pins before tagging, run a dry run on the commit and wait for it:

   ```bash
   gh workflow run release.yml --ref main -f version=<next version>
   ```

   A dry run signs ad hoc, so it cannot catch a fault in the Developer ID, the `APPLE_*` secrets or notarization. If a tag run fails in `Sign the programs`, nothing is public: fix the secret or the identity in the `release` environment and re-run the failed jobs (see [Finish a failed or partial run](#finish-a-failed-or-partial-run)). A fault in the signing script itself needs a code change, which cannot reach that tag.

## Tag

A ruleset lets only a repository admin create a `v*` tag, so push the tag from an admin account. GitHub then reports the push as bypassing the ruleset's creation rule ("Bypassed rule violations"), which is expected. A second ruleset refuses moving or deleting a `v*` tag, for everyone.

```bash
git tag v<version> <sha>
git push origin v<version>
gh run list --workflow release.yml --limit 1
gh run watch <run id> --exit-status --interval 120
```

## What release.yml does

Each job is named as GitHub shows it.

1. **Require green CI** and **Require green Core:** for a tag, a successful `ci.yml` run for the commit on `main`, from a push or a dispatch (a dry run accepts a green run of any event), and a successful `core.yml` run for it or for the nearest run before it with no core change since (`scripts/release/require-core-run.sh`).
2. **Require no advisories:** runs `scripts/cargo-deny.sh advisories` on the commit, which checks both lockfiles against the RustSec database and the registry's yanked crates. A push that changed no manifest or lockfile never checked them, so a release does. A new advisory refuses the release: add it to `ignore` in `core/deny.toml` with a reason, or update the crate, in a pull request, then tag the commit that passes. A fetch that fails refuses it too: re-run the job.
3. **Read the version:** the gate in [The version](#the-version). It also refuses a version when a higher one is released, and a commit that is not after the previous release's.
4. **Build the programs (macOS),** on `macos-26`: stamps the version, packs `@withmarfa/client`, and builds `marfa` and `marfa-server` for `aarch64-apple-darwin` with `scripts/release/build-programs.sh`. That script also fetches the pinned `cloudflared` (`scripts/release/fetch-cloudflared.sh`, which needs `go`), holds it to `scripts/release/cloudflared.txt`, and removes Cloudflare's macOS signature so the next job signs it. `marfa` and `marfa-server` must each report `<program> <version>`.
5. **Sign the programs:** signs `marfa`, `marfa-server` and `cloudflared` with the Developer ID under the hardened runtime and has Apple notarize them (`scripts/release/sign-binary.sh`, six `APPLE_*` secrets, which belong in the `release` environment; a dry run signs ad hoc, with no identity and no notarization), packs `marfa-<version>-darwin-arm64.tar.gz`, checks that every program in it is signed, by the release's team in a tag run, boots it and reads a PDF and a picture with it (`check-archive.sh`, `prove-reading.sh`).
6. **Build the programs (x86_64 Linux)** and **(aarch64 Linux):** static musl builds in the pinned build image, packed as `marfa-<version>-linux-x86_64.tar.gz` and `marfa-<version>-linux-aarch64.tar.gz`. These programs are not signed.
7. **Run the programs (x86_64 Linux)** and **(aarch64 Linux):** each archive booted and reading files on a runner of its own architecture.
8. **Collect the release:** copies the tagged `scripts/install.sh` as `marfa-<version>-install.sh`, writes the checksums of the three archives and the install script to `marfa-<version>-checksums.txt`, writes the Homebrew formula from them as the `formula-<version>` artifact, and holds the release to six files: the three archives, the install script, the checksums and the `@withmarfa/client` tarball.
9. **Build the server image (linux/amd64)** and **(linux/arm64):** `deploy/Dockerfile` around the Linux archives' own programs, checked with `scripts/check-image.sh`. A tag run pushes each platform to `ghcr.io/withmarfa/marfa-server` by digest, untagged, and boots the pushed digest.
10. **Prove the install (darwin-arm64)**, **(linux-x86_64)** and **(linux-aarch64):** `scripts/release/install-proof.sh` installs through `scripts/install.sh` from the run's own files, behind HTTPS, claims the server, and runs it to uninstall. The modes are a user service on the Mac and on aarch64 Linux, and a root install and Docker on x86_64 Linux.
11. **Publish,** for a tag only: requires an npm that publishes by trusted publishing and npm's trust for this run; drafts the GitHub release for this commit (`--target`) with the six files and notes made of `scripts/release/upgrade-note.md` and the generated list of pull requests; holds the draft to this run's files, so that it lacks none, holds no other but the proof from an earlier attempt and every file it holds has the SHA-256 of this run's file of that name, and checks its archives and install script against its checksums; attests this run's archives, install script and checksum file with GitHub build provenance, adds that attestation's bundle to the draft as `marfa-<version>-checksums.txt.sigstore.json` and verifies every file against it; tags the image `<version>` from this run's two platform digests, or keeps a `<version>` tag whose index names exactly those two, points `latest` at that index, attests the image (the index and each platform), and pulls it signed out; publishes `@withmarfa/client` to npm with provenance; makes the release public; then holds the public release to this run's files again, the same way as the draft.
12. **Update the Homebrew tap,** for a tag only: takes the formula `Collect the release` wrote from this run's checksums (`formula-<version>`), never one written from the release, shows it in the log, and pushes it to `withmarfa/homebrew-tap` as `Formula/marfa.rb` only when the repository variable `HOMEBREW_TAP` is `publish`. Otherwise it says the formula was not pushed, and passes.

## Check the release

1. The release is public and holds exactly the six files and `marfa-<version>-checksums.txt.sigstore.json`, without which no server updates to it:

   ```bash
   gh release view v<version> --json isDraft,assets --jq '.isDraft, .assets[].name'
   ```

2. The image has both platforms, and `latest` is the same digest:

   ```bash
   docker buildx imagetools inspect ghcr.io/withmarfa/marfa-server:<version>
   docker buildx imagetools inspect ghcr.io/withmarfa/marfa-server:latest
   ```

   Both are attested. Verify one archive, the checksum file and the image the way [deploy/README.md](../../../deploy/README.md#verify-a-download) tells a person to, with `--source-ref refs/tags/v<version>`:

   ```bash
   gh release download v<version> --pattern 'marfa-<version>-*' --dir <empty folder>
   gh attestation verify <empty folder>/marfa-<version>-linux-x86_64.tar.gz --repo withmarfa/marfa \
     --signer-workflow withmarfa/marfa/.github/workflows/release.yml --source-ref refs/tags/v<version>
   gh attestation verify oci://ghcr.io/withmarfa/marfa-server:<version> --repo withmarfa/marfa \
     --signer-workflow withmarfa/marfa/.github/workflows/release.yml --source-ref refs/tags/v<version>
   ```

3. The package is on npm: `npm view @withmarfa/client@<version> version`.
4. Leave the notes as they are: the release's upgrade words are written by the automation that step 7 hands over to, never by you.
5. The tap: `gh variable list` shows whether `HOMEBREW_TAP` is `publish`, and the formula the tap holds names its version:

   ```bash
   gh api repos/withmarfa/homebrew-tap/contents/Formula/marfa.rb --jq .content | base64 -d | grep -m1 url
   ```

   When the variable is not `publish`, the tap stays at the last version it was given. Say so in the hand-back; it is not a failed release.

6. The Railway template needs no change: its server image is `ghcr.io/withmarfa/marfa-server:latest` (`deploy/railway.md`, "Template configuration"), so a new deployment from it starts on this release once `latest` moves.
7. Stop. Publishing starts WithMarfa's release automation, which writes the release notes, syncs and rewrites the docs from the open docs issues, and moves the Swift package and the connectors to the release. Do none of these yourself.

## Finish a failed or partial run

- **Before `Publish`,** nothing is public under the version: the image job pushes untagged digests only. Fix what failed outside the code (a runner, a secret, a network fault) and re-run the failed jobs with `gh run rerun <run id> --failed`. The build and signing artifacts are kept for one day; after that, re-run the whole run with `gh run rerun <run id>`.
- **In `Publish`,** each step skips what is already there: a draft is given only the files it lacks, an image version that exists is kept, and an npm version that exists is skipped. A draft is kept only when it was made for this run's commit: its `targetCommitish` is compared with it before anything is uploaded, tagged or published to npm. An image version is kept only when its index names exactly the two platform digests this run pushed. The draft is then held to this run's files: every file it holds, but the proof, must be byte for byte the file of that name this run built, before anything is attested. Re-run the job after fixing what its error names:
  - Re-run `Publish` alone with `gh run rerun <run id> --failed`: it uses the same files and digests, so a draft it filled itself and an image version it tagged itself pass. The artifacts it and `Update the Homebrew tap` read, `release-<version>`, `formula-<version>` and the image digests, are kept for the repository's retention, not one day.
  - A re-run of the whole run builds the files and the image again, and they need not be byte for byte the ones already there. Delete the draft first with `gh release delete v<version>`, which keeps the tag; otherwise `Hold the draft to this run's files` refuses it. If `Tag the server image` has run, also delete that version of the `marfa-server` package (below): the rebuilt image has other digests, so its step refuses the version's index.
  - A draft made for another commit (or by an earlier workflow, which recorded none) is refused, and so is a draft that lacks one of this run's files, holds a file this run did not build or holds one with other bytes. The error names the file. Delete the draft with `gh release delete v<version>`, which keeps the tag, and re-run `Publish` alone, which drafts the release again from this run's files.
  - An image version whose index names other digests than this run pushed is refused, whoever built it. Delete that version of the `marfa-server` package in its settings on GitHub, then re-run the job.
  - A new package on ghcr.io is private until a maintainer makes it public in its package settings.
  - A package npm has never published stops the job before anything is published. Its first version is published by hand from the run's artifacts, with a trusted publisher set to this repository, `release.yml` and the environment `release`: that is a maintainer's step, so stop and say so; never publish it yourself.
- **`Hold the published release to this run's files`** fails when the public release lacks a file this run built, holds one it did not build or holds one with other bytes. The error names the file. A published release's files cannot change, so the version is abandoned, and `Update the Homebrew tap` does not run. Delete the release with `gh release delete v<version>`, which keeps the tag, because `Read the version` refuses an abandoned version that is released, then abandon the version as the last bullet says. Its image tags stay public, and were held to this run's digests. Its npm version stays public too, and `Publish` skips a version npm already has without comparing it with this run's package.
- **`Update the Homebrew tap`** fails when `HOMEBREW_TAP` is `publish` and the secret `HOMEBREW_TAP_TOKEN` is missing. Set it, as a secret of the `release` environment (until it is moved there, a repository secret also reaches other workflows), to a fine-grained token with Contents read and write on `withmarfa/homebrew-tap`, then re-run the job. If several releases' tap jobs failed, re-run them oldest first: the job does not refuse to move the formula back to an older version.
- **A re-run of `Publish`** attests again, which adds attestations and removes none; a file or digest then has more than one, all from this repository's workflow. The draft keeps the proof file it already holds. If that file fails its verification, delete it (`gh release delete-asset v<version> marfa-<version>-checksums.txt.sigstore.json`) and re-run the job.
- **A fix that needs a code change** cannot reach a tag that already ran. `Read the version` refuses the next version while this one is tagged and not released. Abandon the version instead: in a pull request, add it to `scripts/release/abandoned-versions` with the reason, merge the fix, and tag the next version on a green `main`. Nothing for the abandoned version may already be public, except what a failed `Hold the published release to this run's files` leaves, whose release is deleted first.

## Never

- Never move or delete a `v*` tag once it is pushed, and never tag the same version on another commit. `Publish` refuses a draft made for another commit than the run's, and a `<version>` image whose index names other digests than the run pushed, but it cannot undo what npm already holds: a version published from the first commit stays, and the release then cannot publish that version again.
- Never set a version in a manifest, a README or a commit to the tree.
- Never unpublish an npm version. npm does not take a version back for reuse, and the release then cannot publish that version again.
