# Updates

Whether a newer Marfa release is out, and how a server moves to it. The check is a housekeeping job (`housekeeping/switched-release-check`); reading it uses `instance.read` and starting an update uses `instance.maintain`. A server installed as a service by `marfa server install` can swap its own programs. Any other server names the step the owner takes on its host. "Where a webhook may send" in `events.md` says which addresses are public.

## The release check

### `updates/check-published-only`

When the `release-check` housekeeping job finds the newest release on GitHub, the server MUST keep only a published release that is neither a draft nor a prerelease.

**Reason:** an owner is offered a release only once it is public, and a draft or a prerelease can be withdrawn.

**Tests:** `compliance/updates.test.ts › keeps the last release found when a check fails, says why, and ends the run as succeeded`.

### `updates/check-keeps-last`

If a check for a release does not find one, because the host does not answer, answers with a failing status, or gives an answer that is not a published release, or because the run of `release-check` fails or runs past its time, then the server MUST keep the last release it found.

**Reason:** a slow or absent GitHub, a rate limit, or a run that does not end must not take away what an owner has already been told.

**Tests:** `compliance/updates.test.ts › keeps the last release found when a check fails, says why, and ends the run as succeeded`, `› keeps the last release found when the run of the check fails or runs past its time`.

### `updates/check-reports-failure`

If a check for a release fails because the host does not answer, answers with a failing status, or gives an answer that is not a published release, and the stored result of the last check reads or there is none, then the server MUST report why in `check_error` of `GET /update`.

**Tests:** `compliance/updates.test.ts › keeps the last release found when a check fails, says why, and ends the run as succeeded`, `› asks nobody for a release until a fault names an address, and reads no release before a check has found one`.

### `updates/check-limit-named`

If GitHub refuses a check for a release for its rate limit, by answering `429`, or `403` with a `retry-after` header, with `x-ratelimit-remaining` as `0` or with a JSON body of at most 64 KB whose `message` holds `rate limit` in any case, and the stored result of the last check reads or there is none, then the server MUST say in `message` of `check_error` that GitHub's limit on requests from the server's network address refused the check, followed by the time `next_check_at` holds where that is not `null`.

**Reason:** GitHub limits what one network address asks without signing in, and machines that share the server's address can use up that limit. The status alone tells the owner neither that nor when it ends.

**Tests:** `compliance/updates-check-retry.test.ts › says that GitHub's rate limit refused the check and when it checks again, once the limit ends and no later than one interval`.

### `updates/check-limit-waits`

If GitHub refuses a check for a release for its rate limit by answering `429`, or `403` with either header that `updates/check-limit-named` names, with a time to ask again that is later than its answer, and the stored result of the last check reads or there is none, then the server MUST hold the job's `next_run_at` within the minute after that time, the later one where `retry-after` and `x-ratelimit-reset` both give one, or at one `interval_seconds` after the run where that comes first.

**Reason:** a check inside the limit is refused again, and one that waits a whole interval after it leaves the owner without word of a release. The time holds in place of one the schedule had, so a check asked for by hand leaves none inside the limit.

**Tests:** `compliance/updates-check-retry.test.ts › says that GitHub's rate limit refused the check and when it checks again, once the limit ends and no later than one interval`, `› makes no scheduled check inside GitHub's rate limit, though one was due sooner, and makes one once the limit ends`.

### `updates/check-limit-clock`

When the server works out how long GitHub's rate limit lasts from `x-ratelimit-reset`, the server MUST count from the answer's `date` header where that reads, and from its own clock where it does not.

**Reason:** the reset is on GitHub's clock. A server whose clock is wrong by hours would ask inside the limit or wait hours past it.

**Tests:** `compliance/updates-check-retry.test.ts › says that GitHub's rate limit refused the check and when it checks again, once the limit ends and no later than one interval`.

### `updates/check-limit-least`

If GitHub refuses a check for a release for its rate limit, and the stored result of the last check reads or there is none, then the server MUST hold the job's `next_run_at` no sooner than a minute after the run started.

**Reason:** a time that is past or seconds away would otherwise have the server ask over and over.

**Tests:** `compliance/updates-check-retry.test.ts › says that GitHub's rate limit refused the check and when it checks again, once the limit ends and no later than one interval`.

### `updates/check-limit-no-time`

If GitHub refuses a check for a release for its rate limit and gives no time that reads, or names the limit only in the `message` of its body, and the stored result of the last check reads or there is none, then the server MUST hold the job's `next_run_at` no later than 15 minutes after the run's finish.

**Tests:** `compliance/updates-check-retry.test.ts › says that GitHub's rate limit refused the check and when it checks again, once the limit ends and no later than one interval`.

### `updates/check-unreached-retried`

If a check for a release does not reach GitHub, because the host's name does not resolve, the connection fails, the answer takes too long, the host's address is not public, or the host answers with a `5xx`, and the stored result of the last check reads or there is none, then the server MUST hold the job's `next_run_at` no later than 15 minutes after the run's finish.

**Reason:** a network that is down for a moment, or that sends every name to a sign-in page, is often back long before the next interval.

**Tests:** `compliance/updates-check-retry.test.ts › checks again within 15 minutes of a check that could not reach GitHub, and one interval after any other`.

### `updates/check-next-interval`

When a check for a release finds one, or fails for a reason that neither `updates/check-limit-named` nor `updates/check-unreached-retried` names while the stored result of the last check reads or there is none, the server MUST hold the job's `next_run_at` no sooner than one `interval_seconds` after the run started.

**Reason:** asking again sooner would get the same answer. A check that finds a release also ends the sooner time that a failed one left.

**Tests:** `compliance/updates-check-retry.test.ts › checks again within 15 minutes of a check that could not reach GitHub, and one interval after any other`, `› says that GitHub's rate limit refused the check and when it checks again, once the limit ends and no later than one interval`, `› makes no scheduled check inside GitHub's rate limit, though one was due sooner, and makes one once the limit ends`.

### `updates/check-asked-in-limit`

While the stored setting `update_check_enabled` is `true`, when a caller authorized by `instance.maintain` asks to run `release-check` before the time that GitHub's rate limit gave, the server MUST ask GitHub for the newest release.

**Reason:** the owner asked, and GitHub may answer, such as when the server has moved to another network.

**Tests:** `compliance/updates-check-retry.test.ts › says that GitHub's rate limit refused the check and when it checks again, once the limit ends and no later than one interval`.

### `updates/check-stopped`

If the server is stopped while a check for a release waits for GitHub's answer, then the server MUST leave the `release-check` job's `next_run_at` as it was.

**Reason:** GitHub has not answered, so no check was made. A check that was due is made at the next start, and one asked for by hand leaves the schedule alone.

**Tests:** `compliance/updates-check-retry.test.ts › leaves the schedule as it was where the server is stopped in a check, so that a due one is made at the next start`.

### `updates/check-run-succeeds`

If a check for a release fails because the host does not answer, answers with a failing status, or gives an answer that is not a published release, and the stored result of the last check reads or there is none, then the server MUST end the run of `release-check` as `succeeded`.

**Reason:** a server with no route to GitHub is not at fault, so the failed check is not listed in attention. The reading of the update names it.

**Tests:** `compliance/updates.test.ts › keeps the last release found when a check fails, says why, and ends the run as succeeded`, `› asks nobody for a release until a fault names an address, and reads no release before a check has found one`.

### `updates/check-unread-fails`

If the stored result of the last check does not read, and a check for a release fails, then the server MUST end the run of `release-check` as `failed`.

**Reason:** a failed check keeps the last release found, and a result that does not read has none to keep.

**Tests:** `compliance/updates.test.ts › refuses to read or start an update while the stored result of the check does not read, and reads again once a check finds a release`.

### `updates/check-repairs-unread`

If the stored result of the last check does not read, and a check finds a release, then the server MUST keep that release in place of the stored result.

**Tests:** `compliance/updates.test.ts › refuses to read or start an update while the stored result of the check does not read, and reads again once a check finds a release`.

### `updates/check-off-silent`

While the stored setting `update_check_enabled` is `false`, the server MUST make no request for a release.

**Reason:** an owner who turns the check off expects nothing to leave the machine for it.

**Tests:** `compliance/updates.test.ts › makes no request for a release while update_check_enabled is false, and lists no release-check job`.

### `updates/check-test-hooks-silent`

Where test hooks are on, the server MUST make no request for a release until a `release-feed` fault names the address to ask.

**Reason:** a test instance and the contract's fixtures never reach the network.

**Tests:** `compliance/updates.test.ts › asks nobody for a release until a fault names an address, and reads no release before a check has found one`.

### `updates/check-host`

When the `release-check` housekeeping job asks for the newest release, the server MUST ask only `https://api.github.com/repos/withmarfa/marfa/releases/latest` and follow a redirect only to another address on `https://api.github.com`.

**Reason:** the answer names the programs the server may later run, so only GitHub's answer for Marfa's own repository counts.

**Tests:** `compliance/updates.test.ts › follows a redirect of the release check only on the address it asks, and asks no other host`.

### `updates/check-download-address`

If the newest release names the archive for the server's platform or its checksum file at any address but `https://github.com/withmarfa/marfa/releases/download/v<version>/<name>`, then the server MUST treat the check as failed and fetch nothing from that address.

**Reason:** a release is offered only when the files it names are Marfa's own release files, so the reading of the update never offers one the swap would refuse.

**Tests:** `compliance/updates.test.ts › refuses a release that names its files anywhere but Marfa's release address, and asks nothing of that address`.

### `updates/check-public-only`

When the server asks GitHub for a release or downloads a release's files, the server MUST connect only to a public address, whatever `allow_private_addresses` says.

**Reason:** `allow_private_addresses` lets an owner reach receivers on their own network, and gives no reason to fetch a program from one.

**Tests:** `compliance/updates.test.ts › asks GitHub's host for a release only at a public address, though allow_private_addresses is true, and reaches it where the name resolves to a public one`, `compliance/updates-swap.test.ts › downloads a release's files only at a public address, though allow_private_addresses is true, and asks nothing where the name resolves to a loopback one`.

## Reading the update

### `updates/read`

When a caller holding `instance.read` sends `GET /update`, and the stored result of the last check reads or there is none, the server MUST answer `200` with the running release, whether the check is on, when a check last found the newest release, why the latest check failed, when it next checks, the newest release found, whether it is newer than the running one, how this server moves to it, the update under way and how the last update ended.

**Tests:** `compliance/updates.test.ts › reads the running release, the newest published release a check found and whether it is newer, to a caller holding instance.read`, `› asks nobody for a release until a fault names an address, and reads no release before a check has found one`.

### `updates/read-next-check`

When a caller holding `instance.read` sends `GET /update` with the check on, and the stored result of the last check reads or there is none, the server MUST answer `next_check_at` as the `next_run_at` of the `release-check` job, or as `null` where it holds no time that reads for that job.

**Tests:** `compliance/updates-check-retry.test.ts › answers next_check_at as the time the release-check job is next due, after a restart too, and as null while the check is off`, `› says that GitHub's rate limit refused the check and when it checks again, once the limit ends and no later than one interval`.

### `updates/read-next-check-off`

While the stored setting `update_check_enabled` is `false`, the server MUST answer `GET /update` with `next_check_at` as `null`.

**Tests:** `compliance/updates-check-retry.test.ts › answers next_check_at as the time the release-check job is next due, after a restart too, and as null while the check is off`.

### `updates/read-unread`

When a caller allowed to read or start an update sends `GET /update` or `POST /update` with the check on, and the stored result of the last check does not read, the server MUST answer with `500 internal_error` and start no update.

**Reason:** a result that does not read does not say that no release was found, so the server does not answer as if none were.

**Tests:** `compliance/updates.test.ts › refuses to read or start an update while the stored result of the check does not read, and reads again once a check finds a release`.

### `updates/read-needs-instance-read`

When a caller lacking `instance.read` sends `GET /update`, the server MUST answer `403 forbidden`.

**Tests:** `compliance/updates.test.ts › refuses the read to a caller without instance.read and the start to one without instance.maintain`.

### `updates/read-settling`

While the server runs the release an update moved it to and no outcome has been kept for that update, the server MUST answer `GET /update` with `progress.state` as `settling` and `progress.release` as that release.

**Reason:** the new release's programs are checked only once it has stayed up, and the owner sees that wait.

**Tests:** `cli/server-run-updates.test.ts › settles an update as succeeded once the new release has stayed up, putting the new marfa in place`, `› ends a half-swapped update as failed with the step for the host when the old release cannot be put back, and puts the old marfa back`.

### `updates/read-ended-not-settling`

When an update has ended with its record kept, the server MUST NOT answer `GET /update` with `progress.state` as `settling` for that update.

**Reason:** the owner reads how it ended in `last`, and nothing is left to wait for.

**Tests:** `cli/server-run-updates.test.ts › ends a half-swapped update as failed with the step for the host when the old release cannot be put back, and puts the old marfa back`, `› keeps starting the new server with the old marfa when the new marfa cannot be put in place, counting nothing and never putting the old server back`.

### `updates/available-newer`

The server MUST answer `available` as `true` only while the newest release found is newer than the running one.

**Reason:** a release equal to the running one, or older, is no update.

**Tests:** `compliance/updates.test.ts › reads no release as newer when the newest published release is the one running`, `› reads the running release, the newest published release a check found and whether it is newer, to a caller holding instance.read`.

### `updates/check-off-reads-none`

While the stored setting `update_check_enabled` is `false`, the server MUST answer `GET /update` with no newest release and `available` as `false`.

**Tests:** `compliance/updates.test.ts › makes no request for a release while update_check_enabled is false, and lists no release-check job`.

### `updates/step-for-manual`

Where a newer release is available and the server cannot update itself, the server MUST answer `GET /update` with `method` as `manual` and a `step` that names the release and what to do on the host.

**Reason:** a server in a container, or one the account that runs it cannot write programs for, is moved by the owner on its host.

**Tests:** `compliance/updates.test.ts › refuses an update on a server that cannot update itself with the step to take on its host, and changes nothing`.

## Starting an update

### `updates/start-needs-instance-maintain`

When a caller lacking `instance.maintain` sends `POST /update`, the server MUST answer `403 forbidden`.

**Tests:** `compliance/updates.test.ts › refuses the read to a caller without instance.read and the start to one without instance.maintain`.

### `updates/start-not-ready`

If no release newer than the running one has been found, then the server MUST answer `POST /update` with `409 update_not_ready` and change nothing.

**Tests:** `compliance/updates.test.ts › reads no release as newer when the newest published release is the one running`, `› makes no request for a release while update_check_enabled is false, and lists no release-check job`.

### `updates/start-unavailable`

If a newer release is available and the server cannot update itself, then the server MUST answer `POST /update` with `409 update_unavailable`, name the step in `details.step`, and change nothing.

**Tests:** `compliance/updates.test.ts › refuses an update on a server that cannot update itself with the step to take on its host, and changes nothing`.

### `updates/start-record-kept`

If a newer release is available, the server can update itself, and it keeps the record of an earlier update that moved or was moving its programs, then the server MUST answer `POST /update` with `409 update_unavailable`, name the release that update was moving to in `details.release` and the step to take in `details.step`, and change nothing.

**Reason:** an update that could not put the old release back keeps its record and says how to recover in the last update, which another start would replace. The refusal records no `instance.update.started`.

**Tests:** `cli/server-run-updates.test.ts › refuses another start while an ended update's record is kept, before and after a restart, and keeps what it said`, `› refuses another start while an update has not settled, and records no start`.

### `updates/start-record-unread`

If a newer release is available, the server can update itself, and the record of an earlier update does not read, then the server MUST answer `POST /update` with `409 update_unavailable`, name the step to take in `details.step`, and change nothing.

**Reason:** a record that does not read may be one that says how to recover.

**Tests:** `cli/server-run-updates.test.ts › refuses a start over an update record it cannot read, and starts once the owner follows the step`, `› refuses a start over an outcome it cannot read, and the step it gives puts the update back on trial without putting the old release back`.

### `updates/start-current-access`

If the credential that sent `POST /update` has been narrowed so that it no longer holds `instance.maintain` when the server decides whether the update starts, then the server MUST answer `403 forbidden` and start no update.

**Reason:** an update replaces the programs the server runs, so a key narrowed while the request waits must not start one.

**Tests:** `compliance/updates.test.ts › decides a start on the key as it stands when the update would begin, refusing one that lost instance.maintain or ended`.

### `updates/start-credential-ended`

If the credential that sent `POST /update` has been revoked or has expired when the server decides whether the update starts, then the server MUST answer `401 unauthorized` and start no update.

**Reason:** a credential that has ended is refused as any request bearing it is, and an update replaces the programs the server runs.

**Tests:** `compliance/updates.test.ts › decides a start on the key as it stands when the update would begin, refusing one that lost instance.maintain or ended`.

### `updates/start-audited`

When the server starts an update, the server MUST record an `instance.update.started` entry naming the release it runs and the release it moves to, in the write that decides the update starts.

**Reason:** an update replaces the programs the server runs, so the log says who started it, and a start whose entry cannot be recorded does not start.

**Tests:** `compliance/updates-swap.test.ts › swaps in a release that passes every check, keeping the old server and staging the new marfa, and ends to start it`.

### `updates/start-once`

While an update runs, the server MUST answer another `POST /update` with the update that runs, and start no second one.

**Reason:** two swaps of the same programs would leave neither whole.

**Tests:** `compliance/updates-swap.test.ts › answers a second start while an update runs with the update that runs, and starts no second one`.

## The swap

### `updates/swap-checked`

When the server is to replace its programs with a release's, the server MUST first check the downloaded archive against the release's checksum file, check that each new program runs and reports the release, check that the new `marfa` accepts the install with `marfa server run --dir <dir> --check`, and ask the new server program whether it accepts this instance's settings and opens its database.

**Reason:** a release that cannot start on the instance's settings or open its database would leave the instance down, and a new `marfa` that cannot run the install would leave the service unable to start once it takes the old one's place.

**Tests:** `compliance/updates-swap.test.ts › swaps in a release that passes every check, keeping the old server and staging the new marfa, and ends to start it`, `› leaves the programs as they were when the download does not match the release's checksum`, `› leaves the programs as they were when a new program reports another release`, `› leaves the programs as they were when a new program will not run`, `› leaves the programs as they were when the new server refuses the database`, `› leaves the programs as they were when the new marfa will not run the install`.

### `updates/swap-proof-first`

When the server is to replace its programs with a release's, the server MUST download the release's archive only after the proof of origin the release publishes as `marfa-<version>-checksums.txt.sigstore.json` has passed `updates/swap-proof-signed` and `updates/swap-proof-signer` and names the downloaded checksum file, with its digest.

**Reason:** the checksum file comes from the same release as the archive, so it shows that a download is whole and says nothing about who made it.

**Tests:** `compliance/updates-swap.test.ts › swaps in a release that passes every check, keeping the old server and staging the new marfa, and ends to start it`, `› refuses an update whose release has no proof of origin, before it downloads the archive`.

### `updates/swap-proof-signed`

When the server judges a release's proof of origin, the server MUST accept it only as a Sigstore bundle whose signing certificate, signed time, transparency log entry and signature over its statement all verify against the Sigstore public-good trust root the server was built with.

**Reason:** a file in a release is not proof by itself. The server fetches no trust root, so a new one arrives in a newer release, and an owner whose server is too old to know Sigstore's current keys installs the release with the install script.

**Tests:** `compliance/updates-swap.test.ts › verifies a published release's proof with Sigstore, refusing a checksum file it does not cover, and a proof newer than it reads or naming a key it does not know as one it may be too old to check`.

### `updates/swap-proof-signer`

When the server judges a release's proof of origin, the server MUST accept it only where its certificate names GitHub Actions' identity provider, Marfa's repository and its owner by GitHub's numbers for them, the workflow `.github/workflows/release.yml` on the tag `refs/tags/v<version>` of the release being installed, a `push` event and a runner GitHub hosts, and its statement is SLSA provenance v1.

**Reason:** a signature says only that someone signed. These say that Marfa's release workflow did, for this release and no other.

**Tests:** `compliance/updates-swap.test.ts › refuses an update whose proof is not of Marfa's release workflow on the release's tag`.

### `updates/swap-proof-subjects`

When the server judges a release's proof of origin, the server MUST accept it only where its statement names both the release's checksum file, with the digest of the downloaded checksum file, and the release's archive for the server's platform, with the digest of the downloaded archive.

**Reason:** a checksum file replaced along with an archive matches that archive and no proof.

**Tests:** `compliance/updates-swap.test.ts › refuses a replaced archive though the replacement checksum file matches it`.

### `updates/swap-proof-refused`

If the release's proof of origin is missing, cannot be fetched, does not read as one bundle, is larger than 128 KiB, which is 131,072 bytes, or does not pass, then the server MUST NOT unpack or run anything of the release.

**Tests:** `compliance/updates-swap.test.ts › refuses an update whose release has no proof of origin, before it downloads the archive`, `› refuses an update whose proof is not of Marfa's release workflow on the release's tag`, `› refuses a replaced archive though the replacement checksum file matches it`, `› leaves the programs as they were when the proof of origin cannot be fetched`.

### `updates/swap-proof-outdated`

If the server cannot verify a release's proof of origin because the proof names a Sigstore bundle media type or a log entry kind and version that the server does not read, or a transparency log, a certificate authority, a certificate transparency log or a timestamp authority that the Sigstore trust root the server was built with does not hold, then the server MUST say in the last update's reason that it could not check the proof, that it may be too old to, and that the release can be installed with the install script on its host.

**Reason:** every server released before a change of Sigstore's keys meets this at once, and starting the update again cannot get past it. A forged proof can name an unknown key too, so the reason never says that the release is genuine.

**Tests:** `compliance/updates-swap.test.ts › verifies a published release's proof with Sigstore, refusing a checksum file it does not cover, and a proof newer than it reads or naming a key it does not know as one it may be too old to check`.

### `updates/swap-proof-host`

When the server asks for a release's proof of origin, the server MUST ask only `https://github.com/withmarfa/marfa/releases/download/v<version>/marfa-<version>-checksums.txt.sigstore.json`, where `<version>` is the release's.

**Reason:** the request carries nothing about the instance, and the proof comes from the hosts the release's other files come from.

**Tests:** `compliance/updates-swap.test.ts › swaps in a release that passes every check, keeping the old server and staging the new marfa, and ends to start it`, `› leaves the programs as they were when the proof of origin cannot be fetched`.

### `updates/swap-refused-unchanged`

If a download fails, its checksum does not match, its proof of origin does not pass, a new program will not run or reports another release, the new `marfa` will not run the install, the new server will not accept the settings or open the database, or the disk has too little room to unpack the release, then the server MUST leave the running programs as they were and, unless the disk has no room left to write it, report why in the last update.

**Tests:** `compliance/updates-swap.test.ts › leaves the programs as they were when the download does not match the release's checksum`, `› leaves the programs as they were when a new program reports another release`, `› leaves the programs as they were when a new program will not run`, `› leaves the programs as they were when the new server refuses the database`, `› leaves the programs as they were when the new marfa will not run the install`, `› leaves the programs as they were when the download fails or the disk has too little room`, `› leaves the programs as they were when the proof of origin cannot be fetched`.

### `updates/swap-stopped-unchanged`

If the server is stopped before an update has begun to replace its programs, then the server MUST leave them as they were and report in the last update that the stop ended it.

**Reason:** a person who stops the server while an update downloads has not asked for another release at the next start.

**Tests:** `compliance/updates-swap.test.ts › leaves the programs as they were, and says why, when the server is stopped before it replaces them`.

### `updates/swap-hosts`

When the server downloads a release's archive or checksum file, the server MUST fetch it only from `https://github.com/withmarfa/marfa/releases/download/v<version>/<name>`, where `<version>` is the release's and `<name>` is the file's.

**Reason:** a release that points elsewhere, even at another repository or another release on GitHub, must not make the server fetch and run a program from there.

**Tests:** `compliance/updates-swap.test.ts › swaps in a release that passes every check, keeping the old server and staging the new marfa, and ends to start it`.

### `updates/swap-redirect-host`

When a download of a release's file, its proof of origin included, is redirected, the server MUST follow the redirect only over HTTPS to `release-assets.githubusercontent.com`.

**Reason:** GitHub serves release files from that host, and from no other.

**Tests:** `compliance/updates-swap.test.ts › follows a redirect of a release's file only on the address it asks, and asks no other host`, `› leaves the programs as they were when the proof of origin cannot be fetched`.

### `updates/swap-staging-cleared`

When the server starts an update, the server MUST first remove each folder beside its programs whose name starts with `.marfa-update-`, and leave a link or a file under such a name as it is.

**Reason:** an update that stopped part way leaves its unpacked release behind, and nothing else would remove it.

**Tests:** `compliance/updates-swap.test.ts › removes the folders an earlier update left beside the programs when an update starts, and leaves a link or a file under such a name`.

### `updates/swap-keeps-old`

When the server replaces its programs with a release's, the server MUST keep the old `marfa-server` beside the new one, as `.marfa-server.previous`, to put back.

**Tests:** `compliance/updates-swap.test.ts › swaps in a release that passes every check, keeping the old server and staging the new marfa, and ends to start it`.

### `updates/swap-server-first`

When the server replaces its programs with a release's, the server MUST leave the running `marfa` in place and put the new one beside it as `.marfa.next` until the update settles.

**Reason:** the service runs `marfa server run`, so the running release's `marfa` watches the new server's first starts and can put the old server back.

**Tests:** `compliance/updates-swap.test.ts › swaps in a release that passes every check, keeping the old server and staging the new marfa, and ends to start it`.

### `updates/swap-waits-for-settle`

If an update starts while another server that uses the same programs is updating them or has swapped in a release that has not settled, then the server MUST leave the programs as they are and report why in the last update.

**Reason:** two installs can share one folder of programs, and a second swap would leave neither able to put its old release back. A server refuses the start itself while the record it keeps is its own (`updates/start-record-kept`).

**Tests:** `compliance/updates-swap.test.ts › leaves the programs alone while an earlier update of them has not settled, and says why`.

## Trying the new release

The service runs `marfa server run`, the CLI of the release that ran before the update, until the new release settles: once the new server has stayed up for 20 seconds, with its health not `down`, it settles the update. Until then the CLI counts each start of the new release, and ends a start that has not settled within 10 minutes. The time the new server spends upgrading the database is not part of those 10 minutes. It has a limit of its own: 2 hours in which the upgrade gets no further.

### `updates/start-counted-before-run`

When `marfa server run` starts the new release of an update that has not settled, the CLI MUST count the start in the update's record before it runs any program of the new release.

**Reason:** a release that hangs or ends before it says which release it is is still counted, so it cannot keep the old release from coming back.

**Tests:** `cli/server-run-updates.test.ts › counts a start of the new release before it runs any program of it`.

### `updates/start-uncounted-still-run`

If the CLI cannot count a start of the new release in the update's record, then the CLI MUST still run the new release.

**Reason:** a record folder that cannot be written, because the disk is full or the account lacks permission, must not keep a release that works from running. An uncounted start never reaches the limit that puts the old release back, so refusing it would keep the service down for good without bringing that release back; once a start can be counted, the count goes on.

**Tests:** `cli/server-run-updates.test.ts › runs the new release when it cannot count the start, and counts the next start once it can`, `› starts and settles a new release on a disk too full to count its start`.

### `updates/record-folder-private`

When `marfa server run` makes the install's data folder, the `update` folder in it that holds the update's record, or a file in that `update` folder, the CLI MUST make it readable and writable by its own account alone, whatever umask it runs under.

**Reason:** a service manager may start `marfa server run` under a umask that opens new folders to the account's group, and the server refuses to start on a folder on the way to its database that another account can write to (`instance/files-way-guarded`).

**Tests:** `cli/server-run-updates.test.ts › makes the data folder, the update folder and the files of the update's record private to its account`.

### `updates/run-files-private`

When `marfa server run` creates a file or a folder without a mode of its own, the CLI MUST give it no mode bits for group or others, whatever umask the CLI started under.

**Reason:** a service manager may start `marfa server run` under a umask that opens new files and folders to the account's group, and what the CLI makes in the install's folders is the owner's.

**Tests:** `cli/server-run-updates.test.ts › gives what marfa server run creates without a mode of its own no bits for group or others`.

### `updates/install-parents-guarded`

When `marfa server install` makes a folder above the install folder, the CLI MUST make it writable by its own account alone, whatever umask it runs under.

**Reason:** the server refuses to start on a folder on the way to its database that another account can write to (`instance/files-way-guarded`), and a folder made under a umask that opens new folders to the account's group is one.

**Tests:** `cli/server-run-updates.test.ts › makes each folder above the install folder writable by its own account alone`.

### `updates/start-waits-for-last-server`

If a server of the install still holds the lock on its database, its blob folder or its control socket 30 seconds after a start of the new release begins, then the CLI MUST end `marfa server run` with status 75, without counting the start or putting the old release back.

**Reason:** on macOS a server can outlive a `marfa server run` that was killed, and a start that fails on that server's locks is not the new release failing. The CLI waits for the lock first, because that server usually ends within seconds.

**Tests:** `cli/server-run-updates.test.ts › waits 30 seconds for the last server of the install to let go, and counts and puts back nothing while it holds on`.

### `updates/start-unsettled-limit`

If a start of the new release is not upgrading the database and its update has not settled within 10 minutes of the start, or of the end of the start's database upgrade, then the CLI MUST stop that server, keep the start counted, and end `marfa server run` with status 75.

**Reason:** a release that hangs, or whose health never rises above `down`, does not end by itself, so the old release would never come back.

**Tests:** `cli/server-run-updates.test.ts › ends a start that has not settled within its limit, keeps it counted, and names the limit when it puts the old release back`, `› times a database upgrade apart from the start, ends one that outlasts its own limit, and times the start again from its end`.

### `updates/start-upgrade-limit`

If the server of a start of the new release has written `began` to the update's `upgrade.json` and then writes nothing there for 2 hours, then the CLI MUST stop that server, keep the start counted, and end `marfa server run` with status 75.

**Reason:** an upgrade rewrites the database in one transaction that a stop undoes, so a large database on a slow disk must not be stopped while its upgrade gets further, and an upgrade that hangs must still let the old release come back. An upgrade that works can be silent for long, such as while a large copy is synced to a slow disk, and a release that writes `began` only once has these 2 hours for its whole upgrade.

**Tests:** `cli/server-run-updates.test.ts › times a database upgrade apart from the start, ends one that outlasts its own limit, and times the start again from its end`, `› gives a database upgrade its limit again each time the server marks that it got further`.

### `updates/upgrade-began-marked`

When a start of the new release of an update that has not settled begins to upgrade the database, the server MUST write `began` to the update's `upgrade.json` before it changes the database.

**Reason:** `marfa server run` reads the mark to time the upgrade apart from the start.

**Tests:** `cli/server-run-updates.test.ts › marks that the database upgrade began before it changes the database, and that it ended`.

### `updates/upgrade-progress-marked`

While the database upgrade of a start of the new release of an update that has not settled gets further, the server MUST write `began` to the update's `upgrade.json` again every 10 seconds.

**Reason:** `marfa server run` counts the limit of the upgrade from the last mark (`updates/start-upgrade-limit`).

**Tests:** `cli/server-run-updates.test.ts › marks again and again that a database upgrade gets further`.

### `updates/upgrade-vacuum-marked`

When a start of the new release of an update that has not settled vacuums the database for an upgrade an earlier start made, the server MUST mark that vacuum in the update's `upgrade.json` as it marks an upgrade.

**Reason:** the vacuum of a large database can take longer than the 10 minutes a start has to settle.

**Tests:** `cli/server-run-updates.test.ts › marks the vacuum a start owes to an earlier upgrade as it marks an upgrade`.

### `updates/upgrade-ended-marked`

When a start of the new release of an update that has not settled has committed its upgrade of the database, the server MUST write `ended` to the update's `upgrade.json`.

**Tests:** `cli/server-run-updates.test.ts › marks that the database upgrade began before it changes the database, and that it ended`.

### `updates/rollback-names-limit`

If a time limit ended a start of the new release and the old release is then put back, then the CLI MUST name that limit in the reason of the `rolled_back` update.

**Reason:** an owner whose release was put back for its time sees why, and is not left to guess at a crash.

**Tests:** `cli/server-run-updates.test.ts › ends a start that has not settled within its limit, keeps it counted, and names the limit when it puts the old release back`, `› times a database upgrade apart from the start, ends one that outlasts its own limit, and times the start again from its end`.

### `updates/failed-start-restarts`

If a start of the new release ends before its update settles and no stop was asked of the service, then the CLI MUST end `marfa server run` with status 75, whatever status the server ended with.

**Reason:** launchd and systemd start a service again only after a failed exit, so a new release that exits with status 0 would otherwise leave the server down.

**Tests:** `cli/server-run-updates.test.ts › ends with status 75 when the new release ends before it settles, whatever its status, and puts the old release back after two such starts`.

### `updates/clean-stop-not-counted`

If a stop asked of the service ends a start of the new release before its update settles, then the CLI MUST NOT count that start toward putting the old release back.

**Reason:** a stop, or the machine shutting down, is not the new release failing.

**Tests:** `cli/server-run-updates.test.ts › does not count a start that a stop asked of the service ended`.

### `updates/rollback`

If two starts of the new release have ended before its update settled and the old server opens the database with the schema it had before the swap, then the CLI MUST put the old programs back at the next start of `marfa server run` and report the update as `rolled_back`.

**Reason:** a new release that cannot come up should not leave the owner with a server that is down.

**Tests:** `cli/server-run-updates.test.ts › ends with status 75 when the new release ends before it settles, whatever its status, and puts the old release back after two such starts`.

### `updates/rollback-refused-at-once`

If the new release ends with status 78 before its update settles and the old server opens the database with the schema it had before the swap, then the CLI MUST put the old programs back before the service starts again and report the update as `rolled_back`.

**Reason:** status 78 says the release refused the database or the settings, which another start does not change.

**Tests:** `cli/server-run-updates.test.ts › puts the old release back at once when the new release ends with status 78`.

### `updates/rollback-impossible`

If the new release is to be put back and the old server will not open the database or the database's schema has changed since the swap, then the CLI MUST report the update as `failed`, saying why the old release cannot be put back.

**Tests:** `cli/server-run-updates.test.ts › ends the update as failed and keeps the new release whole when the old release will not open the database`, `› ends the update as failed and keeps the new release whole when the database's schema has changed since the swap`.

### `updates/rollback-put-back-fails`

If the old `marfa-server` is to be put back and cannot be moved into place, then the CLI MUST put the new `marfa` in place beside the new `marfa-server`, report the update as `failed` with the error, and run the new release at the next start.

**Reason:** an install left with nothing it can start would leave the owner's server down.

**Tests:** `cli/server-run-updates.test.ts › ends the update as failed and runs the new release again when the old server cannot be moved back into place`.

### `updates/rollback-impossible-whole`

If the new release is to be put back and the old server will not open the database or the database's schema has changed since the swap, then the CLI MUST put the new `marfa` in place beside the new `marfa-server`.

**Reason:** `marfa server run` refuses to start a `marfa-server` of another release, so a half-swapped install would not start again.

**Tests:** `cli/server-run-updates.test.ts › ends the update as failed and keeps the new release whole when the old release will not open the database`, `› ends the update as failed and keeps the new release whole when the database's schema has changed since the swap`.

### `updates/forward-marfa-fails`

If the new release is to stay because the old one cannot be put back, and the new `marfa` cannot be put in place, then the CLI MUST report the update as `failed` with the step to install the new release on the host, and keep the update's record, so that the old `marfa` goes on starting the new `marfa-server` and counts none of its starts.

**Reason:** the update has ended, and the server must still start until the owner installs the release whole.

**Tests:** `cli/server-run-updates.test.ts › keeps starting the new server with the old marfa when the new marfa cannot be put in place, counting nothing and never putting the old server back`.

### `updates/outcome-per-attempt`

If an update to a release ends after an earlier update to the same release has ended, then the server MUST report the later update's own outcome as the last update.

**Reason:** a release put back once can be tried again, and the second try's outcome must not be taken for the first's.

**Tests:** `compliance/updates-swap.test.ts › reports the outcome of the later update to a release, not the earlier one's`.

## Settling

### `updates/settle-both-programs`

When the new release has stayed up for 20 seconds, the server MUST put the new `marfa` in place and report the update as `succeeded` only once both `marfa` and `marfa-server` in its programs folder report the new release.

**Reason:** the server's own release proves only that the server program was swapped.

**Tests:** `cli/server-run-updates.test.ts › settles an update as succeeded once the new release has stayed up, putting the new marfa in place`, `› puts the old release back when a program does not report the new release, and answers that it is restarting into the old one`, `cli/server-run-updates.test.ts › puts the old release back when the server program no longer reports the new release at the settle`.

### `updates/settle-half-put-back`

If the new release has stayed up for 20 seconds, a program in its folder does not report the new release, and the old server opens the database with the schema it had before the swap, then the server MUST put the old programs back and report the update as `rolled_back`, naming what each program reports.

**Tests:** `cli/server-run-updates.test.ts › puts the old release back when a program does not report the new release, and answers that it is restarting into the old one`.

### `updates/settle-half-failed`

If the new release has stayed up for 20 seconds, a program in its folder does not report the new release, and the old server will not open the database or the database's schema has changed since the swap, then the server MUST report the update as `failed` with the step to install the new release on the host.

**Reason:** the old release cannot run on a database it does not open, so the new release keeps running.

**Tests:** `cli/server-run-updates.test.ts › ends a half-swapped update as failed with the step for the host when the old release cannot be put back, and puts the old marfa back`, `› reports a half-swapped update as failed with the step for the host when the new marfa is gone and the database has changed`.

### `updates/settle-half-failed-marfa`

If the new release has stayed up for 20 seconds, the old release cannot be put back, and the new `marfa` that was put in place does not report the new release, then the server MUST put the old `marfa` back.

**Reason:** the service's `marfa server run` starts the new server again after a restart, which a `marfa` that does not run cannot do.

**Tests:** `cli/server-run-updates.test.ts › ends a half-swapped update as failed with the step for the host when the old release cannot be put back, and puts the old marfa back`.

### `updates/settle-after-ended`

If an update has already ended as `failed` with its record kept, then the server MUST NOT put the old server back when the new release has stayed up for 20 seconds.

**Reason:** the update ended because the old release could not come back, and a put-back would leave a server that refuses the database.

**Tests:** `cli/server-run-updates.test.ts › keeps starting the new server with the old marfa when the new marfa cannot be put in place, counting nothing and never putting the old server back`.

### `updates/settle-outcome-record-stuck`

If the server keeps how a settled update ended but cannot remove its record, then the server MUST answer `GET /update` with how that update ended as the last update.

**Reason:** the update has ended whether or not its record can be removed, and `last` would otherwise hold an earlier update's outcome.

**Tests:** `cli/server-run-updates.test.ts › keeps how a settled update ended though its record cannot be removed`.

### `updates/outcome-unwritten-read`

If the server or the CLI cannot write how an update ended after the update's record (`pending.json` in the `update` folder beside the database) was kept, then the server MUST answer `GET /update` with that outcome, the update's release and when it ended as the last update.

**Reason:** a full disk leaves no room to write the outcome, but renaming or linking the update's record writes no data, so the record's new name keeps how the update ended. An update that ends before its record is kept has no record to rename, and nothing new can be made on a disk with no room.

**Tests:** `cli/server-run-updates.test.ts › keeps a success it cannot write as the last update, never ends or puts back that release, and refuses a start until it is written`, `› starts on a full disk and answers how the last update ended`, `› keeps a put-back it cannot write as the last update, and marfa server run writes it before it starts the server once the disk has room`.

### `updates/outcome-unwritten-no-trial`

While how an update ended is not written, the CLI MUST start the install's server as one with no update under way.

**Reason:** a release whose update has ended is no longer on trial, so counting its starts, ending one at the trial's limit or putting the old release back would undo an update that may have succeeded.

**Tests:** `cli/server-run-updates.test.ts › keeps a success it cannot write as the last update, never ends or puts back that release, and refuses a start until it is written`, `› starts on a full disk and answers how the last update ended`.

### `updates/start-outcome-unwritten`

If a newer release is available, the server can update itself, and how an earlier update ended is not written, then the server MUST answer `POST /update` with `409 update_unavailable`, name the step to free disk space on the host in `details.step`, and change nothing.

**Reason:** a start would replace how the earlier update ended before it is written. The refusal records no `instance.update.started`.

**Tests:** `cli/server-run-updates.test.ts › keeps a success it cannot write as the last update, never ends or puts back that release, and refuses a start until it is written`.

### `updates/outcome-unwritten-retried`

Where the server is installed as a service by `marfa server install`, when a caller sends `POST /update` and how an earlier update ended is not written, the server MUST first try again to write it.

**Reason:** an outcome goes unwritten while the disk is full, so once there is room the owner can start the next update without a step on the host. A server in a container, or one started by hand, refuses the update before it reads the record (`updates/step-for-manual`).

**Tests:** `cli/server-run-updates.test.ts › keeps a success it cannot write as the last update, never ends or puts back that release, and refuses a start until it is written`.

### `updates/run-outcome-unwritten-retried`

Where `marfa server run` runs with `--dir` and holds the install's update lock, when it starts and how an earlier update ended is not written, the CLI MUST try again to write it before it starts the server.

**Reason:** once the disk has room, a restart of the service writes the outcome, whatever the server does. A run without `--dir` and a `--check` hold no lock, so they leave the record to the one that does.

**Tests:** `cli/server-run-updates.test.ts › keeps a put-back it cannot write as the last update, and marfa server run writes it before it starts the server once the disk has room`.

### `updates/settle-restart-names-old`

When the server ends to start the old programs it has put back, the server MUST answer `GET /update` with `progress.state` as `restarting` and `progress.release` as the release it is going back to.

**Tests:** `cli/server-run-updates.test.ts › puts the old release back when a program does not report the new release, and answers that it is restarting into the old one`.
