# Housekeeping

The periodic jobs the server runs on itself, such as the trash purge, version thinning and the log cleanups. One scheduler runs them all. Listing uses `instance.read`; running a job uses `instance.maintain`.

## Registered jobs

The server registers the following jobs, each run at the interval in the table. An owner changes the interval of `backup` alone. Four jobs are listed only where something switches them on (`housekeeping/switched-heartbeat`, `housekeeping/switched-blob-orphans`, `housekeeping/switched-backup` and `housekeeping/switched-release-check`); the others are listed on every instance. Settings are listed in [Settings](instance.md#settings).

<!-- housekeeping-table:start -->

| Job                        | Runs every                | What it does                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | Held while the clock is ahead |
| -------------------------- | ------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------- |
| `event-log-cleanup`        | hour                      | Removes expired event log entries and idempotency records.                                                                                                                                                                                                                                                                                                                                                                                                                               | yes                           |
| `audit-cleanup`            | day                       | Removes expired audit entries and outbound webhook delivery history.                                                                                                                                                                                                                                                                                                                                                                                                                     | yes                           |
| `inbound-delivery-cleanup` | minute                    | Removes inbound deliveries after their handled or pending retention window, and checks the deliveries it held while their connector's signing secret did not read once it reads.                                                                                                                                                                                                                                                                                                         | yes                           |
| `heartbeat`                | minute                    | Pings the liveness receiver `heartbeat_url` names.                                                                                                                                                                                                                                                                                                                                                                                                                                       | no                            |
| `version-thinning`         | hour                      | Thins item versions according to the configured retention policy.                                                                                                                                                                                                                                                                                                                                                                                                                        | yes                           |
| `feed-expiry`              | hour                      | Moves expired feed items to the trash.                                                                                                                                                                                                                                                                                                                                                                                                                                                   | yes                           |
| `trash-purge`              | day                       | Permanently removes items whose trash retention has elapsed.                                                                                                                                                                                                                                                                                                                                                                                                                             | yes                           |
| `credential-cleanup`       | hour                      | Removes expired sign-in sessions, codes and tokens, retires application grants not used within the inactivity window, removes revoked grants and unused registered clients after their retention windows, removes revoked or expired keys after their retention window, and removes connector mapping previews that have expired.                                                                                                                                                        | yes                           |
| `blob-replicate`           | minute                    | Copies each blob into every attached store that lacks it.                                                                                                                                                                                                                                                                                                                                                                                                                                | no                            |
| `blob-integrity`           | hour                      | Checks blob copies and removes copies whose bytes are missing or altered.                                                                                                                                                                                                                                                                                                                                                                                                                | no                            |
| `blob-orphans`             | day                       | Reports unreferenced blobs and purges them after the grace period.                                                                                                                                                                                                                                                                                                                                                                                                                       | yes                           |
| `enrichment-sweep`         | 30 seconds                | Extracts searchable text and image dimensions from uploaded files.                                                                                                                                                                                                                                                                                                                                                                                                                       | no                            |
| `attention-check`          | 5 minutes                 | Checks what needs the owner's attention and announces each new entry (`events/attention-raised`).                                                                                                                                                                                                                                                                                                                                                                                        | no                            |
| `bulk-action-gc`           | hour                      | Removes finished bulk action jobs after 7 days.                                                                                                                                                                                                                                                                                                                                                                                                                                          | yes                           |
| `transfer-cleanup`         | hour                      | Ends the previews of transfers left unconfirmed for 30 minutes, and removes finished transfers after 7 days.                                                                                                                                                                                                                                                                                                                                                                             | yes                           |
| `table-row-cleanup`        | hour                      | Removes the rows and change logs of purged items, the batches of a table's change log older than `row_log_retention_days`, rewrites the order a table keeps after its `order` changed and the search index of its rows after what it marks searchable changed, treats the values a column forced to `item` held as written to it (`tables/rows-item-recorded`), and writes or removes the order the server keeps of a large table's rows by a column it was sorted by, a page at a time. | yes                           |
| `release-check`            | 6 hours                   | Asks GitHub for the newest published Marfa release and keeps what it finds, and asks again sooner after a check that did not reach GitHub or that its rate limit refused (`updates.md`).                                                                                                                                                                                                                                                                                                 | no                            |
| `backup`                   | `backup_interval_seconds` | Puts a backup of the instance in the backup folder or the object store when anything it holds has changed, and thins this instance's backups.                                                                                                                                                                                                                                                                                                                                            | no                            |

<!-- housekeeping-table:end -->

## The housekeeping jobs

### `housekeeping/list-jobs`

When a caller authorized by `instance.read` or local authority sends `GET /housekeeping`, the server MUST answer with every housekeeping job it runs, each with its `name`, `interval_seconds`, `next_run_at`, `running_since`, `last_started_at`, `last_finished_at`, `last_outcome`, `last_error` and `last_result`.

**Reason:** what runs, when it is next due and what its last run did are answered in one place.

**Tests:** `compliance/housekeeping.test.ts › lists the housekeeping jobs to the management key`, `compliance/management-grants.test.ts › instance.read grants reports to keys and apps without granting maintenance`.

### `housekeeping/list-needs-instance-read`

When a key or app token lacking `instance.read` sends `GET /housekeeping`, the server MUST answer `403 forbidden`.

**Tests:** `compliance/housekeeping.test.ts › refuses the listing to a working key`, `compliance/housekeeping-job-running.test.ts › refuses the listing and a run to an app's access token`, `compliance/management-grants.test.ts › instance.read grants reports to keys and apps without granting maintenance`.

### `housekeeping/always-listed`

The server MUST list `trash-purge`, `version-thinning`, `feed-expiry`, `event-log-cleanup`, `audit-cleanup`, `inbound-delivery-cleanup`, `credential-cleanup`, `bulk-action-gc`, `transfer-cleanup`, `table-row-cleanup`, `blob-replicate`, `blob-integrity`, `enrichment-sweep` and `attention-check` on every instance, whatever its settings and its `/config`.

**Reason:** jobs controlled by `/config` stay registered so that a later choice can start work without a restart. A disabled job skips work; a zero retention keeps everything.

**Tests:** `compliance/housekeeping-listing.test.ts › lists the jobs every instance runs, and no job that something switches on, on an instance with none of them`, `compliance/credential-cleanup.test.ts › lists every job the server runs, and runs the credential clean-up on demand`.

### `housekeeping/switched-heartbeat`

The server MUST list `heartbeat` where `heartbeat_url` is set.

**Tests:** `compliance/housekeeping-listing.test.ts › lists each job that something switches on, where it is switched on, and leaves it out where it is not`.

### `housekeeping/switched-blob-orphans`

The server MUST list `blob-orphans` where the stored setting `blob_cleanup_enabled` is `true`.

**Reason:** the listing says what the instance runs. A stored setting takes effect without a restart (`instance/live-work`), so the listing follows it.

**Tests:** `compliance/housekeeping-listing.test.ts › lists each job that something switches on, where it is switched on, and leaves it out where it is not`.

### `housekeeping/switched-backup`

The server MUST list `backup` where the instance has a backup folder or an object store and the stored setting `backup_interval_seconds` is above 0.

**Reason:** as for `housekeeping/switched-blob-orphans`.

**Tests:** `compliance/housekeeping-listing.test.ts › lists each job that something switches on, where it is switched on, and leaves it out where it is not`.

### `housekeeping/switched-release-check`

The server MUST list `release-check` where the stored setting `update_check_enabled` is `true`.

**Reason:** as for `housekeeping/switched-blob-orphans`.

**Tests:** `compliance/housekeeping-listing.test.ts › lists each job that something switches on, where it is switched on, and leaves it out where it is not`, `compliance/updates.test.ts › makes no request for a release while update_check_enabled is false, and lists no release-check job`.

### `housekeeping/switched-off-not-listed`

Where the condition that `housekeeping/switched-heartbeat`, `housekeeping/switched-blob-orphans`, `housekeeping/switched-backup` or `housekeeping/switched-release-check` gives for a job does not hold, the server MUST leave that job out of the listing.

**Tests:** `compliance/blob-store-bounds.test.ts › leaves blob-orphans out of the listing and answers 404 for it when the sweep is switched off`, `compliance/backups.test.ts › takes no scheduled backup while backup_interval_seconds is 0, and leaves backup out of the housekeeping listing`, `compliance/housekeeping-listing.test.ts › lists each job that something switches on, where it is switched on, and leaves it out where it is not`.

### `housekeeping/last-outcome`

The server MUST answer a job's `last_outcome` as `null` until a run of it has finished, and as `succeeded`, `failed` or `held` after, except where `instance/backup-store-taken-job` answers `null` again.

**Tests:** `compliance/housekeeping.test.ts › lists the housekeeping jobs to the management key`, `compliance/clock-hold.test.ts › deletes nothing at 2, 31, 61, 91 and 400 days ahead, and cleans up by its rules once the owner confirms the clock`.

### `housekeeping/running-since-set`

While a run of a housekeeping job is in progress, the server MUST answer that job's `running_since` with the time the run started.

**Tests:** `compliance/housekeeping-job-running.test.ts › runs another job while one is held, and lists when the held run started`, `compliance/housekeeping-job-running.test.ts › answers 409 housekeeping_job_running, and runs once the earlier run has ended`.

## Running a job now

What the server answers to a run asked for while the same job is running is `errors/job-running`.

### `housekeeping/run-now`

When a caller authorized by `instance.maintain` or local authority sends `POST /housekeeping/{name}/run` naming a job the server runs, the server MUST run that job before it answers, and answer with the run's `name`, `started_at`, `finished_at`, `outcome`, `result` and `error`.

**Tests:** `compliance/housekeeping.test.ts › runs a housekeeping job on demand and the listing records the run`.

### `housekeeping/run-asker-gone`

If the key that sent `POST /housekeeping/{name}/run` is revoked before the server records that the run started, then the server MUST answer `401 unauthorized` and start no run.

**Reason:** once a run is recorded as started, it is the server's own work and finishes as `instance/background-request-authority` says.

**Tests:** `compliance/owner-tasks.test.ts › starts no housekeeping run for a key revoked before the run is claimed`.

### `housekeeping/run-recorded`

When a run finishes, the server MUST list its start, finish, outcome, error and result as the job's `last_started_at`, `last_finished_at`, `last_outcome`, `last_error` and `last_result`, except that a run of `release-check` that does not end as `succeeded` leaves `last_result` as the run before it left it (`updates/check-keeps-last`).

**Tests:** `compliance/housekeeping.test.ts › runs a housekeeping job on demand and the listing records the run`, `compliance/updates.test.ts › keeps the last release found when the run of the check fails or runs past its time`.

### `housekeeping/running-since-cleared`

When a run finishes, the server MUST answer the job's `running_since` as `null`.

**Tests:** `compliance/housekeeping.test.ts › runs a housekeeping job on demand and the listing records the run`, `compliance/housekeeping-job-running.test.ts › answers 409 housekeeping_job_running, and runs once the earlier run has ended`.

### `housekeeping/next-run-after-run`

When a run finishes, the server MUST hold the job's `next_run_at` later than the earlier of the run's start and finish and no later than one `interval_seconds` after its finish.

**Reason:** a run ahead of schedule leaves the schedule where it was, and a run on schedule sets the next one. A run of `release-check` that asked GitHub sets the next one either way (`updates/check-limit-waits`, `updates/check-unreached-retried`, `updates/check-next-interval`).

**Tests:** `compliance/housekeeping.test.ts › runs a housekeeping job on demand and the listing records the run`.

### `housekeeping/run-unknown-name`

When a caller authorized by `instance.maintain` or local authority asks to run a name the server runs no job under, the server MUST answer `404 housekeeping_job_not_found`.

**Tests:** `compliance/housekeeping.test.ts › answers 404 for a name the instance does not run, where a listed one runs`.

### `housekeeping/switched-off-not-run`

Where the condition that `housekeeping/switched-heartbeat`, `housekeeping/switched-blob-orphans` or `housekeeping/switched-backup` gives for a job does not hold, when a caller authorized by `instance.maintain` or local authority asks to run it, the server MUST answer `404 housekeeping_job_not_found`.

**Tests:** `compliance/blob-store-bounds.test.ts › leaves blob-orphans out of the listing and answers 404 for it when the sweep is switched off`, `compliance/backups.test.ts › takes no scheduled backup while backup_interval_seconds is 0, and leaves backup out of the housekeeping listing`, `compliance/housekeeping-listing.test.ts › lists each job that something switches on, where it is switched on, and leaves it out where it is not`.

### `housekeeping/run-malformed-name`

When a caller authorized by `instance.maintain` or local authority asks to run a name that does not match `^[a-z][a-z0-9-]*$`, the server MUST answer `400 validation_error`.

**Tests:** `compliance/housekeeping.test.ts › refuses a malformed name and a working key`.

### `housekeeping/run-needs-instance-maintain`

When a key or app token lacking `instance.maintain` asks to run a housekeeping job, the server MUST answer `403 forbidden`.

**Tests:** `compliance/housekeeping.test.ts › refuses a malformed name and a working key`, `compliance/housekeeping-job-running.test.ts › refuses the listing and a run to an app's access token`, `compliance/management-grants.test.ts › instance.maintain grants maintenance to keys and apps without granting reports`.

### `housekeeping/runs-concurrent-across-jobs`

While a run of one housekeeping job is in progress, the server MUST run another job when it is due or asked for.

**Tests:** `compliance/housekeeping-job-running.test.ts › runs another job while one is held, and lists when the held run started`.

## The enrichment sweep

The `enrichment-sweep` job reads a file item's bytes and writes what it finds onto the item: an image's `width` and `height`, and a file's `extracted_text`: the bytes of a plain-text file, the text of a page or document, or the words read from an image. Enrichment is on unless a setting switches it off. OCR, which reads text from images, has a switch of its own.

### `housekeeping/enrichment-announced`

Where enrichment is on, when the `enrichment-sweep` job writes what it finds onto an item, the server MUST announce `item.updated` for the item.

**Tests:** `compliance/enrichment-announced.test.ts › announces item.updated for the file item whose text it writes`.

### `housekeeping/enrichment-failure-counted`

Where enrichment and OCR are on, if an image file item's bytes are not an image, then the server MUST count the item as `failed` in the result of each `enrichment-sweep` run that offers it, until its attempts run out.

**Reason:** a file the sweep cannot read is a failure recorded against that file, never the end of the server.

**Tests:** `compliance/enrichment-malformed-image.test.ts › is recorded as a failed enrichment, and the server goes on answering`.

### `housekeeping/enrichment-failure-keeps-serving`

If the enrichment sweep cannot read a file, then the server MUST go on answering requests, the item's own included.

**Tests:** `compliance/enrichment-malformed-image.test.ts › is recorded as a failed enrichment, and the server goes on answering`.

### `housekeeping/enrichment-failure-invents-nothing`

If the enrichment sweep cannot read an image, then the server MUST NOT write a `width` or `height` onto its item.

**Tests:** `compliance/enrichment-malformed-image.test.ts › is recorded as a failed enrichment, and the server goes on answering`.

### `housekeeping/enrichment-document-inflated`

Where enrichment is on, if the parts of a document together inflate past `enrichment_max_inflated_bytes`, then the server MUST count the item as skipped in the result of the `enrichment-sweep` run.

**Reason:** an Office document is a zip file, and a few hundred kilobytes can inflate to a gigabyte. A skip is final until a limit changes, so the item does not take the same time and memory at every sweep.

**Tests:** `compliance/enrichment-document-bounds.test.ts › is skipped, writes no text, and leaves the server answering, beside a document that reads`.

### `housekeeping/enrichment-document-memory`

Where enrichment is on, if reading a document needs more memory than `enrichment_max_memory_bytes`, then the server MUST count the item as skipped in the result of the `enrichment-sweep` run.

**Reason:** a document of many small parts can fill a heap without inflating far, so the inflated size alone does not bound it.

**Tests:** `compliance/enrichment-document-bounds.test.ts › is skipped, writes no text, and leaves the server answering, beside a document that reads`.

### `housekeeping/enrichment-text-whole`

Where enrichment is on, if the text of a file is longer than `enrichment_max_text_chars` characters, then the server MUST write an `extracted_text` of exactly that many characters.

**Reason:** the limit counts Unicode characters, so a character outside the Basic Multilingual Plane counts once and is never cut in two.

**Tests:** `compliance/enrichment-text-cut.test.ts › cuts extracted text at a number of characters, counting an emoji once`.

### `housekeeping/enrichment-document-no-text`

If the enrichment sweep skips a document for a limit, then the server MUST NOT write an `extracted_text` onto its item.

**Tests:** `compliance/enrichment-document-bounds.test.ts › is skipped, writes no text, and leaves the server answering, beside a document that reads`.

### `housekeeping/enrichment-document-keeps-serving`

If the enrichment sweep meets a document that asks for more than extraction may use, then the server MUST go on answering requests.

**Tests:** `compliance/enrichment-document-bounds.test.ts › is skipped, writes no text, and leaves the server answering, beside a document that reads`.

### `housekeeping/enrichment-document-left`

If the enrichment sweep has skipped a document for a limit, then the server MUST NOT offer the document to the next sweep while both limits stand.

**Tests:** `compliance/enrichment-document-bounds.test.ts › is skipped, writes no text, and leaves the server answering, beside a document that reads`.

### `housekeeping/enrichment-document-limit-raised`

When `enrichment_max_inflated_bytes` or `enrichment_max_memory_bytes` is raised to cover a document the sweep skipped for it, the server MUST write the document's `extracted_text` at the next `enrichment-sweep` run.

**Tests:** `compliance/enrichment-document-bounds.test.ts › is read once the limits are raised`.

### `housekeeping/enrichment-interrupted-counted`

If the server is stopped, as many times as `enrichment_max_attempts`, while the enrichment sweep extracts the text of an item, then the server MUST NOT offer that item to the next `enrichment-sweep` run.

**Reason:** an item that stops the server every time is otherwise offered again at every start, as if it had never been tried, and takes the server down each time.

**Tests:** `compliance/enrichment-interrupted.test.ts › is not offered to the next sweep once its attempts are used, beside an item that reads`.

### `housekeeping/enrichment-image-by-type`

Where enrichment is on, the server MUST write `width` and `height` from the image bytes of an item whose type inherits from `core.file.image`, whatever the type is named.

**Tests:** `compliance/enrichment-by-inheritance.test.ts › takes a type inheriting from a file type as that file, whatever its name`.

### `housekeeping/enrichment-text-by-type`

Where enrichment is on, the server MUST write the plain-text bytes of an item whose type inherits from `core.file` as its `extracted_text`, whatever the type is named.

**Tests:** `compliance/enrichment-by-inheritance.test.ts › takes a type inheriting from a file type as that file, whatever its name`.

### `housekeeping/enrichment-html-text`

Where enrichment is on, the server MUST write the text a person would read in the page, with no markup, script or style, and with its character references decoded, as the `extracted_text` of a file item whose `mime_type` is `text/html` or `application/xhtml+xml`, whatever parameters or letter case the `mime_type` carries.

**Reason:** a Web Page is found by the words on it. Markup, the names of its attributes and the code of its scripts are not words a person wrote to be found, and an unreadable page must not stop the server.

**Tests:** `compliance/enrichment-search.test.ts › finds a Web Page by the words on it and not by its markup, script or style`.

### `housekeeping/enrichment-html-bounds`

Where enrichment is on, if a file item whose `mime_type` is `text/html` or `application/xhtml+xml` holds a page with more than 8 MiB of source, more than 512 open elements at one point, or more text than `enrichment_max_text_chars`, then the server MUST write as the item's `extracted_text` only the text of the page before the first limit it passes.

**Reason:** a page is written by anyone and read by a parser whose work grows with the depth of its elements, so an unbounded page can hold the server for as long as its author likes. Text found before the limit is still the words a person would search for, and the item is stored either way.

**Tests:** `compliance/enrichment-search.test.ts › keeps the text before a limit a page passes, and reads it within a bound of time`.

### `housekeeping/enrichment-needs-file-type`

The server MUST NOT offer the enrichment sweep an item whose type inherits from no file type, even one whose type declares `blob_ref` and `mime_type` itself.

**Tests:** `compliance/enrichment-by-inheritance.test.ts › takes a type inheriting from a file type as that file, whatever its name`.

### `housekeeping/enrichment-new-bytes`

Where enrichment is on, when a write replaces a file item's `blob_ref` with other bytes, the server MUST write what the new bytes give, among `extracted_text`, `width`, `height` and `duration`, onto the item on the next `enrichment-sweep` run, except what the write set.

**Reason:** the sweep fills only what an item lacks, and a write that replaces the bytes removes what the old ones gave (`blobs/file-bytes-replaced`).

**Tests:** `compliance/enrichment-new-bytes.test.ts › has the text of the new bytes after $name replaces the old`, `› has the size and length of the new bytes, not of the old`.

### `housekeeping/image-size-from-header`

Where enrichment is on and OCR is off, if an image item's bytes start with a GIF, JPEG or WebP signature over a malformed header, then the server MUST NOT write a `width` or `height` onto the item.

**Reason:** a size read from a broken header is a size made up.

**Tests:** `compliance/enrichment-image-headers.test.ts › gets no size from a GIF, JPEG or WebP signature over garbage`.

### `housekeeping/image-malformed-skipped`

Where enrichment is on and OCR is off, if an image item's bytes start with a GIF, JPEG or WebP signature over a malformed header, then the server MUST count the item as skipped in the `enrichment-sweep` result.

**Tests:** `compliance/enrichment-image-headers.test.ts › gets no size from a GIF, JPEG or WebP signature over garbage`.

### `housekeeping/image-size-formats`

Where enrichment is on, the server MUST write `width` and `height` for a well-formed GIF, JPEG or WebP image.

**Tests:** `compliance/enrichment-image-headers.test.ts › gets no size from a GIF, JPEG or WebP signature over garbage`.

## What became of a file

A client asks what became of the bytes a file item's `blob_ref` names with `GET /items/{id}` and `include=reading`. A file item is an item of `core.file` or of a type that inherits from it.

### `housekeeping/reading-answered`

When a credential sends `GET /items/{id}` with `include=reading` for a file item it may read whose `blob_ref` names bytes, the server MUST answer a `reading` whose `state` is `waiting`, `read`, `filled` or `not_read`.

**Reason:** an item with no `extracted_text` looks the same whether its file waits, holds no text or will not be read.

**Tests:** `compliance/enrichment-reading.test.ts › says a file is waiting, then read, and says nothing unless asked`.

### `housekeeping/reading-read-access`

When a credential that may only read a file item asks for its `reading`, the server MUST answer it as it answers a credential that may write the item.

**Tests:** `compliance/enrichment-reading.test.ts › says a file is waiting, then read, and says nothing unless asked`.

### `housekeeping/reading-opt-in`

When `GET /items/{id}` does not name `reading` in `include`, the server MUST NOT carry a `reading`.

**Tests:** `compliance/enrichment-reading.test.ts › says a file is waiting, then read, and says nothing unless asked`.

### `housekeeping/reading-not-a-file`

If `include=reading` is asked of an item that is not a file item, then the server MUST NOT carry a `reading`.

**Tests:** `compliance/enrichment-reading.test.ts › says a file is waiting, then read, and says nothing unless asked`.

### `housekeeping/reading-waiting`

While an `enrichment-sweep` run has yet to come to a file item of a type of file some build reads text from, and will, the server MUST answer the item's `reading` with `state` `waiting`.

**Reason:** a file that waits is not one the server has given up on, which includes a file a raised limit has just brought back.

**Tests:** `compliance/enrichment-reading.test.ts › says a file is waiting, then read, and says nothing unless asked`, `› names why a file was not read`, `› says filled of a file once read that has nothing left to give`.

### `housekeeping/reading-last-attempt`

While the `enrichment-sweep` job is making the last attempt `enrichment_max_attempts` allows at the bytes of a file item of a type of file some build reads text from, which it has neither read nor left, the server MUST answer the item's `reading` with `state` `waiting`.

**Tests:** `compliance/enrichment-reading.test.ts › says waiting while the last attempt is read, and failed once it is spent`.

### `housekeeping/reading-read`

If the `enrichment-sweep` job read the bytes of a file item of a type of file some build reads text from when it last came to the item, and the item does not wait for another run, then the server MUST answer the item's `reading` with `state` `read`.

**Reason:** a file that is `read` and has no `extracted_text` held no text the server found.

**Tests:** `compliance/enrichment-reading.test.ts › says a file is waiting, then read, and says nothing unless asked`, `› names why a file was not read`.

### `housekeeping/reading-unsupported`

If a file item's `blob_ref` names bytes through a reference that lends them, and no build of the server reads text from their type of file, then the server MUST answer the item's `reading` as `not_read` with `reason` `unsupported`.

**Reason:** sound, video, HEIC, AVIF, SVG and a type the server does not know have no text reader, so no run, setting or earlier record makes such a file read.

**Tests:** `compliance/enrichment-reading.test.ts › says a file of a type no build reads text from is unsupported`, `› names why a file was not read`, `› counts a picture whose text was skipped as skipped`.

### `housekeeping/reading-blank-type`

If a file item's `blob_ref` names bytes through a reference that lends them, the item's `mime_type` is blank, and no build of the server reads text from the type the bytes were uploaded as, then the server MUST answer the item's `reading` as `not_read` with `reason` `unsupported`.

**Tests:** `compliance/enrichment-reading.test.ts › says a file of a type no build reads text from is unsupported`.

### `housekeeping/reading-no-reader`

If the `enrichment-sweep` job opens a file item's bytes and the server's build has no reader for their type of file, then the server MUST answer the item's `reading` as `not_read` with `reason` `unsupported`.

**Reason:** no limit brings such a file back, so a large one is not said to be past one.

**Tests:** `compliance/enrichment-reading.test.ts › names why a file was not read`.

### `housekeeping/reading-filled`

If a file item of a type of file some build reads text from held every field its type declares among `extracted_text`, `width`, `height` and `duration` when the `enrichment-sweep` job last came to it, and the item does not wait for another run, then the server MUST answer the item's `reading` with `state` `filled`.

**Reason:** the item holds everything a reading gives, so the server has nothing to read, whether or not it once read the file. `read` would say that it had read the file as it now stands, such as a password-protected PDF whose text a client supplied.

**Tests:** `compliance/enrichment-reading.test.ts › says a file already holding what a reading gives was filled`, `› says filled of a file once read that has nothing left to give`.

### `housekeeping/reading-encrypted`

Where the server reads PDF files, if the `enrichment-sweep` job finds that a file item's PDF opens only with a password, then the server MUST answer the item's `reading` as `not_read` with `reason` `encrypted`.

**Tests:** `compliance/enrichment-reading.test.ts › names why a file was not read`.

### `housekeeping/reading-over-limit`

If the `enrichment-sweep` job leaves the bytes of a file item of a type of file some build reads text from for a limit, then the server MUST answer the item's `reading` as `not_read` with `reason` `over_limit` and the `limit` it met: `blob`, `inflated` or `memory` for the setting of that name, or `fixed` for a bound that none of those settings raises.

**Reason:** only raising the limit it names brings the file back.

**Tests:** `compliance/enrichment-reading.test.ts › names why a file was not read`.

### `housekeeping/reading-past-item-limit`

If the text the `enrichment-sweep` job reads from a file would take its item's properties past `items/properties-limit`, then the server MUST leave the item as it is and answer its `reading` as `not_read` with `reason` `over_limit` and `limit` `fixed`.

**Tests:** `compliance/properties-limit.test.ts › have no room for a longer text of a file, which is left unread and holds up no other file`.

### `housekeeping/reading-ocr`

If the `enrichment-sweep` job leaves the bytes of a file item of a type of file some build reads text from because their text needs OCR, and OCR is off or cannot run, then the server MUST answer the item's `reading` as `not_read` with `reason` `ocr`.

**Tests:** `compliance/enrichment-reading.test.ts › counts a picture whose text was skipped as skipped`.

### `housekeeping/reading-missing`

If the copy record names no copy of the bytes of a file item of a type of file some build reads text from in an attached store when the `enrichment-sweep` job comes to read them, then the server MUST answer the item's `reading` as `not_read` with `reason` `missing`.

**Tests:** `compliance/enrichment-reading.test.ts › names why a file was not read`.

### `housekeeping/reading-failed`

While the attempts `enrichment_max_attempts` allows at the bytes of a file item of a type of file some build reads text from are used up and the server has neither read nor left them, the server MUST answer the item's `reading` as `not_read` with `reason` `failed`.

**Tests:** `compliance/enrichment-reading.test.ts › names why a file was not read`, `› says waiting while the last attempt is read, and failed once it is spent`.

### `housekeeping/reading-disabled`

While `enrichment_enabled` is `false`, the server MUST answer `not_read` with `reason` `disabled` for a file item whose `reading` would otherwise be `waiting`.

**Tests:** `compliance/enrichment-reading.test.ts › says a file is not read while enrichment is off`.

### `housekeeping/reading-not-lent`

If a file item's `blob_ref` names bytes through a reference that does not lend, then the server MUST answer the item's `reading` as `not_read` with `reason` `not_lent`.

**Reason:** the server reads no such bytes (`blobs/enrichment-lent-only`).

**Tests:** `compliance/enrichment-reading.test.ts › says a file named by a reference that does not lend is not lent`.

### `housekeeping/enrichment-skip-counted`

When the `enrichment-sweep` job writes the `width` and `height` of a picture and leaves its `reading` as `not_read` with `reason` `unsupported`, `ocr` or `over_limit`, the server MUST count the item as `skipped` in the run's result.

**Tests:** `compliance/enrichment-reading.test.ts › counts a picture whose text was skipped as skipped`.

## Retention

How long the server keeps a kind of record is a stored setting, so `PUT /config` and `PATCH /config` set it, and a default stands where none is stored (`instance/settings-seed`). The settings are listed in [Settings](instance.md#stored-settings).

### `housekeeping/retention-days-range`

When `PUT /config` names `audit_retention_days`, `trash_retention_days`, `event_log_retention_days`, `inbound_handled_retention_days` or `inbound_pending_retention_days` as anything but an integer from 0 through 36500, the server MUST answer `400 validation_error`.

**Tests:** `compliance/housekeeping.test.ts › refuses a retention beyond its range and keeps the stored one`.

### `housekeeping/retention-refusal-keeps-config`

When the server refuses a retention in `PUT /config`, the server MUST keep the stored configuration as it was.

**Tests:** `compliance/housekeeping.test.ts › refuses a retention beyond its range and keeps the stored one`.

### `housekeeping/retention-zero-keeps`

Where a retention is 0, the server MUST NOT expire records by age under it.

**Tests:** `compliance/housekeeping-retention.test.ts › keeps every record of each kind, however far the clock moves`.

### `housekeeping/retention-positive-expires`

Where a retention is positive, the server MUST expire the eligible records older than it.

**Tests:** `compliance/housekeeping-retention.test.ts › expires the records of each kind older than it, and keeps the newer`.

### `housekeeping/retention-trash-keeps-up`

While items in the bin are older than the trash retention and a run of `trash-purge` has removed some of them, the server MUST run `trash-purge` again without waiting for its interval.

**Reason:** a run removes a limited number of items, so a purge that ran once an interval could not keep up with an instance that bins more items in an interval than a run removes, and its backlog would grow without end.

**Tests:** `compliance/housekeeping-retention.test.ts › empties it without waiting the job's interval for each batch, and audits every run`.

### `housekeeping/trash-purge-passed-over`

When a run of `trash-purge` cannot purge some of the items it selected, the server MUST give the number it left for the next run as `passed_over` in the run's `result`, and leave `passed_over` out of a result that passed over none.

**Reason:** an owner reading a job's result can then tell a purge that is catching up from one that is stuck.

**Tests:** `compliance/trash-purge-passed-over.test.ts › gives the number of items it left for the next run as passed_over, and leaves passed_over out of a run that passed over none`.

### `housekeeping/retention-maximum-runs`

Where a retention `PUT /config` sets is at the largest value it accepts, the server MUST finish each cleanup job that reads that retention with `last_outcome` `succeeded`.

**Reason:** the largest window must still give a valid cutoff date.

**Tests:** `compliance/housekeeping.test.ts › runs each cleanup job at the largest retention it accepts`.

### `housekeeping/retention-setting-maximum-runs`

Where a retention setting is at the largest value it accepts, the server MUST finish each cleanup job that reads that setting with `last_outcome` `succeeded`.

**Tests:** `compliance/housekeeping-settings.test.ts › finishes each cleanup job that reads a retention setting at the largest value with last_outcome succeeded`, `compliance/credential-cleanup.test.ts › finishes the credential clean-up with the retention settings at the largest value`.

### `housekeeping/retention-setting-days-range`

While `MARFA_TEST_HOOKS` is true, if `MARFA_AUDIT_RETENTION_DAYS`, `MARFA_TRASH_RETENTION_DAYS`, `MARFA_EVENT_LOG_RETENTION_DAYS`, `MARFA_INBOUND_HANDLED_RETENTION_DAYS`, `MARFA_INBOUND_PENDING_RETENTION_DAYS`, `MARFA_REVOKED_GRANT_RETENTION_DAYS` or `MARFA_GRANT_INACTIVITY_DAYS` holds a value that is neither empty nor an integer from 0 through 36500 when the server starts, then the server MUST refuse to start and name the setting.

**Reason:** the variables seed the stored settings of a server with test hooks (`instance/settings-seed`). A server without test hooks ignores them and logs a warning that names the stored setting (`instance/unknown-setting-no-ignored-name`), so it neither refuses nor applies a value.

**Tests:** `compliance/housekeeping-settings.test.ts › refuses a value of the day settings that is not a whole number from 0 through 36500, and names the setting`, `› starts with each setting empty, and with each at its smallest`.

### `housekeeping/retention-setting-hours-range`

While `MARFA_TEST_HOOKS` is true, if `MARFA_UNAPPROVED_APP_RETENTION_HOURS` holds a value that is neither empty nor an integer from 0 through 876000 when the server starts, then the server MUST refuse to start and name the setting.

**Reason:** as for `housekeeping/retention-setting-days-range`.

**Tests:** `compliance/housekeeping-settings.test.ts › refuses a value of the hour settings that is not a whole number from 0 through 876000, and names the setting`, `› starts with each setting empty, and with each at its smallest`.

### `housekeeping/unreadable-setting-deletes-nothing`

If the stored value of a setting that decides what a housekeeping job deletes is outside the values that setting accepts, then the server MUST end that job's run with `outcome` `failed` without deleting anything the setting decides.

**Reason:** a hand edit or a release that narrows a setting's bounds can leave a value the server cannot read, and a run that fell back to the default could delete what the stored value keeps, such as items in the bin under a longer `trash_retention_days`. A setting with no stored value still takes its default.

**Tests:** `compliance/unreadable-deletion-settings.test.ts › ends a trash-purge run in error and purges nothing, and purges on the seeded retention once the row is gone`, `› ends a version-thinning run in error and thins nothing, and thins on the seeded maximum once the row is gone`, `compliance/blob-store-settings.test.ts › ends a blob-orphans run in error and purges nothing while blob_cleanup_grace_seconds does not read, and purges on the seeded grace once the row is gone`.

### `housekeeping/connector-state-kept`

The server MUST NOT remove a connector's state document, the agreement of an item that stands, or a purged link, in any housekeeping job.

**Reason:** a connector's state is how it knows where it stopped, so a job that aged it out would send the connector over everything again. It stays until the connector or an owner clears it (`connectors/clear-state`). An agreement goes with its item when `trash-purge` purges it (`connectors/agreements-purge-removes`), which is how the fixture shows that the jobs ran and delete what they are set to, and its link stays (`connectors/purged-link-kept`).

**Tests:** `compliance/housekeeping-connector-data.test.ts › keeps a source's state document and the agreements of its items through every job, and removes an agreement with its purged item, whose link stays`.

## Version thinning

The `version-thinning` job removes an item's older snapshots by its type's `version_policy` (`types/version-policy-values`). A snapshot is the state an item held at a version a write replaced (`versions/snapshot-written`), and its `created_at` is the time of that write, so an item's current version is no snapshot. A snapshot's age is the time from its `created_at` to the time the run judges, which is the server's trusted time. A day is a UTC calendar day and a week an ISO week, which starts on a Monday. The statements below hold for an item whose history holds more than two snapshots (`housekeeping/thinning-minimum`).

### `housekeeping/thinning-policy`

When the `version-thinning` job thins an item's history, the server MUST thin it by the effective `version_policy` of the item's type, as `GET /types/{id}` answers it, by the rules below.

**Reason:** a policy read from the type alone would delete history the policy advertised for the type keeps.

**Tests:** `compliance/version-policy.test.ts › thins an item's history by the policy its type inherits`.

### `housekeeping/thinning-policy-defaults`

When no type in an item's type chain declares a field of `version_policy`, the server MUST take that field from the instance defaults when it thins the item.

**Tests:** `compliance/housekeeping-thinning.test.ts › takes recent_days from the instance default when no type in the chain declares it`, `› takes daily_snapshot_days from the instance default when no type in the chain declares it`, `› takes weekly_snapshot_days from the instance default when no type in the chain declares it`, `› takes max_versions from the instance default when no type in the chain declares it`.

### `housekeeping/thinning-recent`

The server MUST keep every snapshot of an item that is no older than `recent_days` of the item's effective `version_policy`.

**Reason:** the windows are tried in the order `recent_days`, `daily_snapshot_days`, `weekly_snapshot_days`, and a snapshot is judged by the first that holds it. The effective windows of an item can stand out of order, because a type that names some of them takes the others from its chain or the instance settings.

**Tests:** `compliance/housekeeping-thinning-rules.test.ts › keeps every snapshot no older than recent_days, and removes those older than weekly_snapshot_days`, `compliance/housekeeping-thinning.test.ts › keeps every snapshot inside a recent_days a type declares alone, though it is longer than the weekly window`.

### `housekeeping/thinning-daily`

The server MUST keep, of an item's snapshots older than `recent_days` and no older than `daily_snapshot_days`, only the latest of each UTC calendar day, and remove the others, except the newest version (`housekeeping/thinning-newest`).

**Reason:** two snapshots an hour apart on either side of a UTC midnight are on two days, so each is the latest of its own, and a day is not the 24 hours before the run.

**Tests:** `compliance/housekeeping-thinning-rules.test.ts › keeps the latest snapshot of each UTC calendar day past recent_days, up to daily_snapshot_days`, `compliance/housekeeping-thinning.test.ts › thins by day inside the daily window where a type declares only a weekly_snapshot_days of 0`.

### `housekeeping/thinning-weekly`

The server MUST keep, of an item's snapshots older than `recent_days`, older than `daily_snapshot_days` and no older than `weekly_snapshot_days`, only the latest of each ISO week, and remove the others, except the newest version (`housekeeping/thinning-newest`).

**Reason:** an ISO week starts on a Monday, so two snapshots an hour apart on either side of a Sunday midnight are in two weeks, and a week is not the seven days before the run.

**Tests:** `compliance/housekeeping-thinning-rules.test.ts › keeps the latest snapshot of each ISO week past daily_snapshot_days, up to weekly_snapshot_days`.

### `housekeeping/thinning-expired`

Where `weekly_snapshot_days` of an item's effective `version_policy` is above 0, the server MUST remove every snapshot of the item older than `recent_days`, older than `daily_snapshot_days` and older than `weekly_snapshot_days`, except its newest version.

**Tests:** `compliance/housekeeping-thinning-rules.test.ts › keeps every snapshot no older than recent_days, and removes those older than weekly_snapshot_days`, `› keeps the latest snapshot of each ISO week past daily_snapshot_days, up to weekly_snapshot_days`.

### `housekeeping/thinning-zero`

Where `weekly_snapshot_days` of an item's effective `version_policy` is 0, the server MUST NOT remove for its age a snapshot of the item that is older than `recent_days` and older than `daily_snapshot_days`.

**Reason:** a weekly window of 0 leaves no window that thins past the daily one, so age keeps every snapshot past it, as a retention of 0 does (`housekeeping/retention-zero-keeps`). The daily window still thins the snapshots inside it. A `recent_days` or `daily_snapshot_days` of 0 is an empty window, so no snapshot is kept for being within it.

**Tests:** `compliance/housekeeping-thinning-rules.test.ts › removes no snapshot by age where weekly_snapshot_days is 0, and keeps nothing by recent_days or daily_snapshot_days where they are 0`, `compliance/housekeeping-thinning.test.ts › thins by day inside the daily window where a type declares only a weekly_snapshot_days of 0`.

### `housekeeping/thinning-newest`

The server MUST NOT remove the snapshot with the highest version of an item.

**Reason:** the item's current state is that snapshot, and an offline edit based on a removed one is refused with `409 ancestor_unavailable` (`versions/ancestor-thinned`).

**Tests:** `compliance/housekeeping-thinning-rules.test.ts › keeps the newest version whatever its age`, `› drops the oldest of the snapshots the windows keep past max_versions, and never the newest`.

### `housekeeping/thinning-max-versions`

Where more snapshots of an item remain after its windows than `max_versions` of its effective `version_policy`, the server MUST remove the oldest of them until `max_versions` remain.

**Tests:** `compliance/housekeeping-thinning-rules.test.ts › drops the oldest of the snapshots the windows keep past max_versions, and never the newest`, `compliance/housekeeping-thinning.test.ts › takes max_versions from the instance default when no type in the chain declares it`.

### `housekeeping/thinning-unread-time`

The server MUST NOT remove a snapshot whose stored time is not RFC 3339 UTC text with milliseconds, whatever the item's policy says.

**Reason:** the age of such a snapshot cannot be told, and a removal is for good.

**Tests:** `compliance/housekeeping-thinning-rules.test.ts › keeps a snapshot whose stored time does not read, and counts it toward max_versions`.

### `housekeeping/thinning-unread-time-cap`

The server MUST count a snapshot whose stored time is not RFC 3339 UTC text with milliseconds toward `max_versions` of the item's effective `version_policy`, and take the excess from the oldest snapshots whose stored time reads.

**Reason:** a snapshot kept for its time stays in the history, so it counts as one of the versions the item holds. Where too few snapshots read to take the excess from, more than `max_versions` remain, because the snapshots that do not read are never removed (`housekeeping/thinning-unread-time`).

**Tests:** `compliance/housekeeping-thinning-rules.test.ts › keeps a snapshot whose stored time does not read, and counts it toward max_versions`.

### `housekeeping/thinning-minimum`

The server MUST NOT thin an item whose history holds two snapshots or fewer.

**Tests:** `compliance/version-policy.test.ts › never thins an item holding two versions or fewer`.

### `housekeeping/thinning-bin`

The server MUST thin an item in the bin as it thins a live one.

**Tests:** `compliance/version-policy.test.ts › thins an item in the bin as it thins a live one`.

### `housekeeping/thinning-unregistered`

When an item's type is no longer registered, the server MUST NOT thin the item by a `version_policy` the type held.

**Tests:** `compliance/version-policy.test.ts › does not thin an item whose type was force-deleted by the policy the type held`.

### `housekeeping/thinning-unregistered-defaults`

When an item's type is no longer registered, the server MUST thin the item by the instance defaults.

**Tests:** `compliance/housekeeping-thinning.test.ts › thins an item whose type is no longer registered by the instance defaults`.

### `housekeeping/thinning-race`

When a type is replaced while the `version-thinning` job thins its items, the server MUST thin each item by the policy as it stands when its snapshots are removed.

**Tests:** `compliance/housekeeping-thinning.test.ts › thins each item by the policy as it stands when its snapshots are removed`.

### `housekeeping/thinning-fingerprint-gone`

When the server thins a snapshot, the server MUST remove the snapshot's fingerprint with it.

**Reason:** a kept fingerprint would answer whether a guess at removed content was right. Kept answers and kept events are not snapshots: each keeps the fingerprint it was first sent with for as long as it is kept (`versions/fingerprint-replay`, `versions/fingerprint-event-kept`), because it records what a write made, not a base.

**Tests:** `compliance/housekeeping-thinning.test.ts › answers no fingerprint of a snapshot it thinned, and keeps the fingerprint of each snapshot it kept`.

## Feed expiry

The `feed-expiry` job moves feed items to the bin by their type's `retention_policy` (`types/retention-policy-merge`). It runs every hour. A moved item is in the bin as a deleted one is, and the `trash-purge` job removes it for good after the trash's own retention.

### `housekeeping/feed-expiry-window`

When the `feed-expiry` job runs, the server MUST move to the bin each active feed item once more than the resolved `feed_days` of its type has passed, in days, since the item's `created_at`.

**Reason:** a type of feed items that arrive in volume, such as a feed's entries, would otherwise grow without bound.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › moves a feed item to the bin once its type's days have passed since it arrived, and not before`.

### `housekeeping/feed-expiry-early`

While no more than the resolved `feed_days` of an item's type has passed, in days, since the item's `created_at`, the server MUST NOT move the item to the bin when the `feed-expiry` job runs.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › moves a feed item to the bin once its type's days have passed since it arrived, and not before`.

### `housekeeping/feed-expiry-arrival`

The server MUST count the age of a feed item for the `feed-expiry` job from the item's `created_at`, which a natural-key upsert of the item keeps.

**Reason:** a connector that refreshes an entry on every sync would otherwise keep resetting its clock.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › counts from arrival, which a natural-key upsert keeps`.

### `housekeeping/feed-expiry-tier-move`

When an item that arrived in the library is moved to the feed, the server MUST judge it at the next run of the `feed-expiry` job by its `created_at`.

**Reason:** a person who moves an old item to the feed has put it in the tier that expires, and the bin keeps it recoverable.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › judges an item moved from the library to the feed by its arrival, at the next run`.

### `housekeeping/feed-expiry-library`

The server MUST NOT move a library item to the bin when the `feed-expiry` job runs, whatever its age.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › keeps a library item past the window, and the feed item beside it goes`.

### `housekeeping/feed-expiry-no-window`

While the resolved `feed_days` of a type is absent or `null`, the server MUST NOT move an item of the type to the bin when the `feed-expiry` job runs.

**Reason:** a type that declares no window, and every type that existed before the policy did, keeps its items.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › keeps the items of a type whose window is absent or null, and a child's own window applies`.

### `housekeeping/feed-expiry-inherited`

When a type names no `feed_days` of its own, the server MUST expire its feed items by the `feed_days` its nearest ancestor naming one gives it, as `GET /types/{id}` answers it.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › takes a child's window from its parent, and a grandchild's from the chain`, `› keeps the items of a type whose window is absent or null, and a child's own window applies`.

### `housekeeping/feed-expiry-current-window`

When a type's `retention_policy` is replaced, the server MUST expire the type's feed items at the next run of the `feed-expiry` job by the window as it stands then.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › applies the window a type has at the next run when it is changed after the items arrived`.

### `housekeeping/feed-expiry-archived`

The server MUST NOT move an archived feed item to the bin when the `feed-expiry` job runs.

**Reason:** a feed item is unsorted until a person or an app moves it to the library or archives it, so a person who archived it has kept it.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › keeps a feed item a person archived, and the active one beside it goes`.

### `housekeeping/feed-expiry-in-bin`

The server MUST leave a feed item that is already in the bin where it is when the `feed-expiry` job runs, and announce nothing for it.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › leaves an item already in the bin where it is, with no second announcement`.

### `housekeeping/feed-expiry-restored`

The server MUST NOT move an item to the bin by the `feed-expiry` job after it has been brought back from the bin, by a restore or by a transition to `active`.

**Reason:** an expiry that a person undid by restoring would otherwise repeat at every run, and the item could never be kept.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › does not move an item again that was brought back from the bin, by restore or by transition`.

### `housekeeping/feed-expiry-restored-archive`

When an archive carries an item that had been brought back from the bin, and it is restored into an instance, the server MUST NOT move that item to the bin by the `feed-expiry` job.

**Reason:** the archive is how an instance moves to a new build, and the first run there would otherwise move every item a person rescued back to the bin.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › keeps an item brought back from the bin through an archive restored into a new instance`.

### `housekeeping/feed-expiry-unregistered`

While an item's type is not registered, the server MUST NOT move the item to the bin when the `feed-expiry` job runs.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › keeps the items of a type that was force-deleted, and judges them once it is registered again`.

### `housekeeping/feed-expiry-batch`

When more feed items have expired than one transaction moves, the server MUST move every one of them in the same run of the `feed-expiry` job.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › moves every expired item however many there are`.

### `housekeeping/feed-expiry-recoverable`

When the `feed-expiry` job moves an item to the bin, the server MUST keep it there so that `POST /items/{id}/restore` brings it back active.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › keeps an expired item in the bin, where a restore brings it back active`.

### `housekeeping/feed-expiry-announced`

When the `feed-expiry` job moves an item to the bin, the server MUST announce it as `item.trashed` on the event stream.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › announces item.trashed for an expired item`.

### `housekeeping/feed-expiry-audited`

When the `feed-expiry` job moves items to the bin, the server MUST record an audit entry with the action `items.feed_expired`, naming in its `details` the `type`, the number `moved` and the `item_ids`, those a cascade took with another included.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › records an audit entry naming the type and the items it moved`.

### `housekeeping/feed-expiry-no-mover`

When the `feed-expiry` job moves an item to the bin, the server MUST leave `trashed_by` null on the item, as `GET /trash` lists it.

**Reason:** the job moves what a feed's source still lists, and every other way into the bin records the sign-in, key or app that moved the item. A write that names the natural key of an item with no mover recorded creates a new item (`items/natural-key-expired`), where one that names an item a person moved is acknowledged (`items/natural-key-trashed`).

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › records no mover on an item it moved to the bin, where a key's delete records one`.

### `housekeeping/feed-expiry-marked`

When the `feed-expiry` job moves an item to the bin, the server MUST carry `trashed_by_server: true` on the `item.trashed` of that item and of each item a cascade or a `with-hosts` edge took with it.

**Reason:** a client that follows the event stream sees a clean-up and a person's delete as the same event, and one that sends deletes on must not send this one (`items/server-mark`).

**Tests:** `compliance/trashed-by-server.test.ts › marks the item.trashed of an expired item, of its child and of its part, live, replayed and delivered to a webhook, and answers false on that of an item a key moved`.

### `housekeeping/feed-expiry-key-freed`

When a create without `mode: create_only` names the natural key of an item in the bin that records no mover, such as one the `feed-expiry` job moved there (`housekeeping/feed-expiry-no-mover`), the server MUST create a new item and take the key off the item in the bin, as `items/natural-key-expired` states.

**Reason:** the job moves what a feed's source still lists, so the next sync of that source must be able to bring the entry back. It is not a person's choice to be respected, as a deleted item is.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › creates a new item, moves the key off the binned one and announces both`.

### `housekeeping/feed-expiry-keeps-library-item`

When the `feed-expiry` job moves a feed item to the bin, the server MUST leave a library item linked to it by a `derived-from` edge active and unchanged.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › leaves a library item linked from a feed item by derived-from active and unchanged`.

### `housekeeping/feed-expiry-cascade`

When every item that a delete of an expired feed item would take to the bin with it, through a `cascade` or a `with-hosts` edge, is an expired feed item, the server MUST move the item to the bin with them when the `feed-expiry` job runs.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › takes a parent with its children when all of them are expired feed items`, `compliance/trashed-by-server.test.ts › marks the item.trashed of an expired item, of its child and of its part, live, replayed and delivered to a webhook, and answers false on that of an item a key moved`.

### `housekeeping/feed-expiry-cascade-held`

If a delete of an expired feed item would take to the bin with it, through a `cascade` or a `with-hosts` edge, an item that is not an expired feed item, then the server MUST leave the item active when the `feed-expiry` job runs.

**Reason:** the move would take a library item, such as a highlight a person kept of a feed's page, an archived one or a feed item that has not yet expired, which no window gave up.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › holds back a parent whose children include an item that has not expired or is in the library`, `› holds back an item with an excerpt in the library until the excerpt is gone`.

### `housekeeping/feed-expiry-blocked`

If an edge with `cascade_on_delete` of `block` refuses the delete of an expired feed item, then the server MUST leave the item active when the `feed-expiry` job runs.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › holds back an item whose delete an edge with cascade_on_delete block refuses`.

### `housekeeping/feed-expiry-report`

When a run of the `feed-expiry` job finishes, the server MUST report in its `result` the number of items it moved to the bin, those a cascade took with another included, as `moved` and the number it held back as `held`.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › reports the number of items it moved to the bin and the number it held back`.

### `housekeeping/feed-expiry-event-log`

The server MUST NOT shorten how long the event log keeps an event because of a type's `retention_policy`.

**Reason:** the event log keeps its own retention (`event_log_retention_days`), which a device that catches up depends on.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › is the event log's own, whatever window a type names`.

## Restarts and deadlines

The fixtures here restart the server, hold a run open and shorten its deadline through the target interface (`conformance/TARGET-INTERFACE.md`, "The adapter"): the adapter's `restart` command, and its `hold:housekeeping:<job>` and `deadline:<job>` faults.

### `housekeeping/schedule-survives-restart`

When the server restarts, the server MUST NOT move a job's `next_run_at` later than it was.

**Tests:** `compliance/housekeeping-restart.test.ts › does not move a job's next_run_at later than it was`.

### `housekeeping/unfinished-run-cleared`

When the server starts, the server MUST clear `running_since` from every run the previous process left unfinished.

**Tests:** `compliance/housekeeping-restart.test.ts › is cleared when the server starts, and the job runs again when asked`.

### `housekeeping/deadline-recorded`

If a run outlives its deadline, then the server MUST record the run with `last_outcome` `failed` and a `last_error` saying it did not finish in time.

**Tests:** `compliance/housekeeping-restart.test.ts › is recorded with last_outcome failed and a last_error saying it did not finish in time`.

### `housekeeping/backup-progress-no-deadline`

While a run of `backup` goes on reading, copying or storing what the backup holds, the server MUST NOT record the run as one that outlived its deadline.

**Reason:** the first backup to a new backup folder copies every file, so a large library or a slow disk can take many hours. The deadline of `backup` bounds the time a run goes without progress.

**Tests:** `compliance/backup-folder.test.ts › records a backup that goes on copying past its deadline as it ends, and one that stands still as failed until it ends`.

### `housekeeping/backup-stuck-next-run`

If a run of `backup` finds that an earlier backup has made no progress for as long as the job's deadline and has not ended, then the server MUST record the run with `last_outcome` `failed` and a `last_error` saying so.

**Reason:** the run puts no backup, and a run recorded as `succeeded` would take the failure out of attention.

**Tests:** `compliance/backup-folder.test.ts › records a backup that goes on copying past its deadline as it ends, and one that stands still as failed until it ends`.

### `housekeeping/deadline-frees-job`

If a run outlives its deadline, then the server MUST run that job again when asked, rather than answer `409 housekeeping_job_running`.

**Tests:** `compliance/housekeeping-restart.test.ts › frees the job, so it runs again when asked rather than answering 409 housekeeping_job_running`.

### `housekeeping/deadline-result-discarded`

If a run that outlived its deadline later finishes, then the server MUST NOT record what it finished with.

**Tests:** `compliance/housekeeping-restart.test.ts › does not record what the run finishes with if it later finishes`.

## While a restore runs

### `housekeeping/restore-heartbeat`

Where `heartbeat_url` is set, while a restore runs, the server MUST send the heartbeat at its interval.

**Reason:** a receiver that hears nothing reports the instance down, and a restore of a large archive can hold every write for minutes. The heartbeat writes nothing, so the restore gives it no reason to stop.

**Tests:** `compliance/restore-faults.test.ts › keeps sending the heartbeat while the restore runs`.

## A clock far from the trusted time

The server's time is the time it stamps writes with and judges age by. The trusted time is the time last confirmed (`housekeeping/clock-confirm`, `housekeeping/clock-steady-day`) or, if later, the latest time the server's clock has read since while clean-up was not held. The fixtures here set the server's clock without time passing, through the test hook `POST /_control/test/clock` with `jump_ms` (`conformance/TARGET-INTERFACE.md`, "The clock"), and pass time with the adapter's `clock advance`.

### `housekeeping/clock-ahead-held`

While the server's clock is more than 7 days later than the trusted time, the server MUST NOT delete, purge, thin, retire or move to the bin anything in a run of a job that the table of registered jobs marks as held while the clock is ahead.

**Reason:** a clock set wrong would otherwise make one run judge everything old enough to remove, and nothing removed comes back when the clock is set right.

**Tests:** `compliance/clock-hold.test.ts › deletes nothing at 2, 31, 61, 91 and 400 days ahead, and cleans up by its rules once the owner confirms the clock`.

### `housekeeping/clock-ahead-recorded`

While the server's clock is more than 7 days later than the trusted time, when a job that the table of registered jobs marks as held while the clock is ahead runs, the server MUST record the run with `outcome` and `last_outcome` `held` and a `result` of `{"held": "clock_ahead"}`.

**Tests:** `compliance/clock-hold.test.ts › deletes nothing at 2, 31, 61, 91 and 400 days ahead, and cleans up by its rules once the owner confirms the clock`.

### `housekeeping/clock-ahead-others-run`

While the server's clock is more than 7 days later than the trusted time, the server MUST run the jobs that the table of registered jobs marks as not held while the clock is ahead.

**Tests:** `compliance/clock-hold.test.ts › deletes nothing at 2, 31, 61, 91 and 400 days ahead, and cleans up by its rules once the owner confirms the clock`.

### `housekeeping/clock-ahead-health`

While the server's clock is more than 7 days later than the trusted time, the server MUST answer `GET /health` with an overall `status` no better than `degraded`.

**Tests:** `compliance/clock-hold.test.ts › deletes nothing at 2, 31, 61, 91 and 400 days ahead, and cleans up by its rules once the owner confirms the clock`.

### `housekeeping/clock-ahead-health-held`

While the server's clock is more than 7 days later than the trusted time, when a credential holding `instance.read` sends `GET /health`, the server MUST answer `housekeeping.held` with `reason` `clock_ahead`, the clock's time as `clock_at`, the trusted time as `trusted_at`, and as `ends_at` the time the hold ends if the clock runs on without a jump.

**Tests:** `compliance/clock-hold.test.ts › deletes nothing at 2, 31, 61, 91 and 400 days ahead, and cleans up by its rules once the owner confirms the clock`.

### `housekeeping/clock-confirm`

When a caller holding `instance.maintain` sends `POST /clock/confirm` (`marfa housekeeping confirm-clock`), the server MUST take the clock's time as the trusted time, and answer it as `confirmed_at`.

**Reason:** an instance that was off for months looks the same as a clock set wrong, and only the owner can say which it is.

**Tests:** `compliance/clock-hold.test.ts › deletes nothing at 2, 31, 61, 91 and 400 days ahead, and cleans up by its rules once the owner confirms the clock`, `› stamps by the clock when it is set back, and keeps the trusted time through a crash`, `compliance/owner-tasks.test.ts › lets a key holding each permission do each owner task`.

### `housekeeping/clock-confirm-audited`

When the server takes the clock's time as the trusted time on a caller's confirmation, the server MUST record an `instance.clock.confirmed` entry naming the time it took and whether clean-up was held, in the write that takes it.

**Reason:** a confirmation lets the held jobs remove what is old by the server's time, so the log says who confirmed it.

**Tests:** `compliance/mcp-instance.test.ts › records instance.clock.confirmed for a confirmation through the tool and through POST /clock/confirm, with the key that confirmed it`.

### `housekeeping/clock-confirm-permission`

If a credential without `instance.maintain` sends `POST /clock/confirm`, then the server MUST answer `403 forbidden` with `details.required_scope` `instance.maintain`.

**Tests:** `compliance/owner-tasks.test.ts › refuses each owner task to a key that lacks its permission, naming the permission`.

### `housekeeping/clock-steady-day`

When the server's clock has run for 24 hours without a jump while it is more than 7 days later than the trusted time, the server MUST take the clock's time as the trusted time.

**Reason:** a host that starts again after months away holds its clean-up for a day and then cleans up by its rules, with no owner at hand.

**Tests:** `compliance/clock-hold.test.ts › holds an instance whose trusted time is six months old for a day after it starts, then cleans up by its rules`, `› counts the day it holds clean-up across a restart, and ends the hold a day after it began`.

### `housekeeping/clock-steady-day-restart`

If the server restarts while its clock is more than 7 days later than the trusted time, then the server MUST count toward the 24 hours of `housekeeping/clock-steady-day` only the time that passed while it ran.

**Reason:** a supervisor, an upgrade or a crash restarts a server, and a day that began again at each restart might never end: a server restarted every day still adds up a day of running. A clock set forward while the server was stopped cannot be told from the time it was stopped, so the time stopped never counts, and a restart never ends a hold by itself. The server keeps the count with every write it commits, and each held job records a run at least once an hour, so a restart loses at most the time since the last of them.

**Tests:** `compliance/clock-hold.test.ts › counts the day it holds clean-up across a restart, and ends the hold a day after it began`, `› keeps clean-up held after a restart with the clock moved further ahead while it was stopped`.

### `housekeeping/clock-followed`

The server MUST take its clock's time as the server's time, whether the clock is earlier or later than the trusted time.

**Reason:** a server time kept from going back would run ahead of the clock by every step back, and a receiver refuses a webhook signature whose time is minutes off. A write stamped after the clock steps back can be earlier than writes before it, so a client that catches up by `updated_after` can miss it. Marfa's devices catch up by the event cursor, which the clock does not move.

**Tests:** `compliance/clock-hold.test.ts › stamps by the clock when it is set back, and keeps the trusted time through a crash`, `› stamps by the clock again once a clock set far ahead is set right`.

### `housekeeping/clock-kept-through-crash`

If the server stops without warning after it has answered a write it made while clean-up was not held, then the server MUST start again with a trusted time no earlier than the time it stamped that write with.

**Tests:** `compliance/clock-hold.test.ts › stamps by the clock when it is set back, and keeps the trusted time through a crash`.

### `housekeeping/clock-behind-waits`

When the server's clock steps back, the server MUST run each housekeeping job and end each rate-limit window no later than its interval or window after the step.

**Reason:** a wait measured to a time the clock reached before the step would otherwise last as long as the step as well, and a day's step back would stop the heartbeat and refuse a client for a day.

**Tests:** `compliance/clock-hold.test.ts › runs its jobs on schedule while the clock is a day behind`, `› ends a rate-limit window while the clock is a day behind`.

### `housekeeping/clock-behind-runs`

While the server's clock is earlier than the trusted time, the server MUST run every job by its rules.

**Reason:** a clock behind only moves every cutoff earlier, so it removes less, never more.

**Tests:** `compliance/clock-hold.test.ts › stamps by the clock when it is set back, and keeps the trusted time through a crash`, `› runs its jobs on schedule while the clock is a day behind`.
