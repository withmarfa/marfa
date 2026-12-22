---
name: release
description: Cut, check or repair a Marfa release. Tags the next version on a green commit of main, follows release.yml, checks the release files and their proof, the server image, the npm package and the Homebrew tap, and finishes a failed or partial run. Use when asked to release, tag a version, check a release, or fix a release run.
---

# Cut a Marfa release

A release is a git tag `v<version>` on a commit of `main`. Pushing the tag runs `.github/workflows/release.yml`, and nothing else publishes. A `workflow_dispatch` run of the same workflow with a `version` input is a dry run: it builds, signs ad hoc and proves everything, and publishes nothing.

## The version

- Every manifest in the tree carries `0.0.0`. `release.yml` stamps the version in its own checkout with `scripts/release/stamp-version.sh`; never run that script in yours.
- The next version is the highest released tag plus a patch (`0.1.3` then `0.1.4`), or the next minor at patch 0 (`0.1.3` then `0.2.0`), which is for a breaking change. `Read the version` accepts nothing else, in a dry run too, and a `1.x` needs the gate changed on purpose. No `0.0.N` is released after `v0.1.0`.
- Find the highest released tag, which skips the versions listed in `scripts/release/abandoned-versions` as tagged and never released:

  ```bash
  node scripts/release/newest-release.ts
  ```

- An abandoned version keeps its number: the next release takes the one after it.

## Before you tag

1. Choose the commit: the head of `origin/main`, or an earlier commit of `main` after the previous release.
2. Check that a `ci.yml` run on `main` passed for that exact commit. `Require green CI` refuses a tag without one, and does not count a nightly run. A commit whose waiting run was canceled by a newer push has none, so choose the newest commit whose run passed:

   ```bash
   gh run list --workflow ci.yml --commit <sha> --event push --json conclusion,headBranch
   ```

3. Check that `core.yml` passed for the commit. A commit with no run of its own is vouched for by the nearest earlier run on `main`, when no commit since changed a path its `paths` filter lists. A run that failed, was canceled or is still going refuses the release: wait for a run still going, then re-run the job.

   ```bash
   gh run list --workflow core.yml --branch main --json headSha,status,conclusion,createdAt --limit 10
   ```

4. Check that the previous tag is a published release, not a draft (`gh release view v<previous version> --json isDraft`), or is listed in `scripts/release/abandoned-versions`.
5. Note which of these changed since the previous tag, and name them in your hand-back, because the release automation writes the notes' "Upgrading" line from them: the migrations (`core/marfa-server/src/db/migrations/`), `archive::VERSION` (`core/marfa-server/src/app/archive/mod.rs`) and the device store's `SCHEMA_VERSION` (`core/marfa-core/src/store/open.rs`).
6. The contract version is the integer in `info.version` of `openapi.json`, and it changes only with a break. Change it in a pull request merged before step 1, so the commit you tag and its CI run carry it: for the release that cuts `v0.1.0`, set it to 1 and run `pnpm generate`, and for a new minor that breaks compatibility, raise it by one the same way.
7. To prove a change to the release itself or to the native pins, run a dry run on the commit and wait for it:

   ```bash
   gh workflow run release.yml --ref main -f version=<next version>
   ```

   A dry run signs ad hoc, so it cannot catch a fault in the Developer ID, the `APPLE_*` secrets or notarization.

## Tag

A ruleset lets only a repository admin create a `v*` tag, so push the tag from an admin account. GitHub then reports the push as bypassing the ruleset's creation rule ("Bypassed rule violations"), which is expected. A second ruleset refuses moving or deleting a `v*` tag, for everyone.

```bash
git tag v<version> <sha>
git push origin v<version>
gh run list --workflow release.yml --limit 1
gh run watch <run id> --exit-status --interval 120
```

The run checks its gates, builds and signs the programs, proves an install on each platform, and only then reaches `Publish`. That job drafts the release, attests the files, tags the image, publishes to npm and makes the release public, in that order. `Update the Homebrew tap` comes last.

## Check the release

1. The release is public and holds exactly seven files: the three archives (`darwin-arm64`, `linux-x86_64`, `linux-aarch64`), the install script, the checksums, the `@withmarfa/client` tarball and `marfa-<version>-checksums.txt.sigstore.json`, without which no server updates to it:

   ```bash
   gh release view v<version> --json isDraft,assets --jq '.isDraft, .assets[].name'
   ```

2. The image has both platforms, and `latest` is the same digest:

   ```bash
   docker buildx imagetools inspect ghcr.io/withmarfa/marfa-server:<version>
   docker buildx imagetools inspect ghcr.io/withmarfa/marfa-server:latest
   ```

3. One archive and the image verify the way [deploy/README.md](../../../deploy/README.md#verify-a-download) tells a person to, held to the tag. Verify the checksum file the same way as the archive:

   ```bash
   gh release download v<version> --pattern 'marfa-<version>-*' --dir <empty folder>
   gh attestation verify <empty folder>/marfa-<version>-linux-x86_64.tar.gz --repo withmarfa/marfa \
     --signer-workflow withmarfa/marfa/.github/workflows/release.yml --source-ref refs/tags/v<version>
   gh attestation verify oci://ghcr.io/withmarfa/marfa-server:<version> --repo withmarfa/marfa \
     --signer-workflow withmarfa/marfa/.github/workflows/release.yml --source-ref refs/tags/v<version>
   ```

4. The package is on npm: `npm view @withmarfa/client@<version> version`.
5. The tap's formula names the version, when `gh variable list` shows `HOMEBREW_TAP` as `publish`:

   ```bash
   gh api repos/withmarfa/homebrew-tap/contents/Formula/marfa.rb --jq .content | base64 -d | grep -m1 url
   ```

   With any other value, the tap stays at the last version it was given. Say so in the hand-back; it is not a failed release.

6. Stop. Publishing starts WithMarfa's release automation, which writes the release notes, syncs and rewrites the docs from the open docs issues, and moves the Swift package and the connectors to the release. Do none of these yourself. The Railway template follows `latest`, so it needs no change either.

## Finish a failed or partial run

Fix what the error names, then re-run the failed jobs with `gh run rerun <run id> --failed`. The cases that need more:

### Before Publish

- Nothing is public under the version: the image job pushes untagged digests only.
- The build and signing artifacts are kept for one day. After that, re-run the whole run with `gh run rerun <run id>`.
- **`Require no advisories` fails on a new advisory:** add it to `ignore` in `core/deny.toml` with a reason, or update the crate, in a pull request, then tag the commit that passes. If only the fetch failed, re-run the job.
- **`Sign the programs` fails:** fix the secret or the identity in the `release` environment and re-run. A fault in the signing script needs a code change (below).

### In Publish

Each step keeps what is already there, once it has shown that it came from this run.

- **Re-run `Publish` alone** where you can, with `--failed`: it uses the same files and digests, so a draft and an image version it made itself pass.
- **A re-run of the whole run** builds other bytes. First delete the draft with `gh release delete v<version>`, which keeps the tag. If `Tag the server image` has run, also delete that version of the `marfa-server` package in its settings on GitHub.
- **The draft is refused** (made for another commit, or its files differ from this run's): delete it the same way and re-run `Publish` alone, which drafts it again.
- **The image version is refused** because its index names other digests: delete that version of the `marfa-server` package, then re-run the job.
- **The proof file fails its verification:** delete it with `gh release delete-asset v<version> marfa-<version>-checksums.txt.sigstore.json` and re-run the job. A re-run attests again and removes nothing, so a file with several attestations is expected.
- **The image cannot be pulled signed out:** a new package on ghcr.io is private until a maintainer makes it public in its package settings.
- **npm has never published the package:** a maintainer publishes its first version by hand from the run's artifacts and sets its trusted publisher to this repository, `release.yml` and the environment `release`. Stop and say so; never publish it yourself.

### After the release is public

- **`Hold the published release to this run's files` fails:** a published release's files cannot change, so abandon the version. Delete the release first with `gh release delete v<version>`, which keeps the tag, because `Read the version` refuses an abandoned version that is released. Its image tags and npm version stay public, and nothing compared the npm version with this run's package.
- **`Update the Homebrew tap` fails without `HOMEBREW_TAP_TOKEN`:** set it as a secret of the `release` environment, a fine-grained token with Contents read and write on `withmarfa/homebrew-tap`, then re-run the job. If several releases' tap jobs failed, re-run them oldest first: the job does not refuse to move the formula back to an older version.

### A fix that needs a code change

It cannot reach a tag that already ran, and `Read the version` refuses the next version while this one is tagged and not released. Abandon the version: in a pull request, add it to `scripts/release/abandoned-versions` with the reason, merge the fix, and tag the next version on a green `main`. Nothing for the abandoned version may already be public, except what a failed `Hold the published release to this run's files` leaves.

## Never

- Never move or delete a `v*` tag once it is pushed, and never tag the same version on another commit. What npm already holds cannot be undone.
- Never set a version in a manifest, a README or a commit to the tree.
- Never unpublish an npm version. npm does not take a version back for reuse, and the release then cannot publish that version again.
