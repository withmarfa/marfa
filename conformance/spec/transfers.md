# Transfers

A transfer is the server's reading of a spreadsheet and its writing of what the file holds, as items or as the rows of a table. It runs on the server so that every app and agent reaches it the same way. A client that parsed the file itself would give no offline import, so Marfa has none: an import needs the server, and a large import replayed later from a queue would no longer match the preview its owner confirmed. A transfer is a resource of its own, started with `POST /transfers`, read with `GET /transfers/{id}`, confirmed with `POST /transfers/{id}/confirm` and canceled with `POST /transfers/{id}/cancel`.

A transfer is in one phase: `queued`, `reading`, `previewed`, `writing`, `completed`, `failed`, `canceled` or `expired`. It carries its target, its progress, its preview once the file is read and its report once it ends. A file problem or a stop ends it as `failed` with an `error` holding a `code` and a `message`.

## Starting a transfer

### `transfers/start-previews`

When a caller sends `POST /transfers` with an import that names a readable file and a target and does not set `confirm`, the server MUST answer `202` with the transfer, which ends reading as `previewed` with a preview of the records and saves no item.

**Reason:** an owner sees what an import will do before anything changes.

**Tests:** `compliance/transfers.test.ts › answers 202 with the transfer and previews an import without saving any item`.

### `transfers/inline-content`

When a start names `content` instead of a blob, the server MUST read the text it carries as the file.

**Tests:** `compliance/transfers-edges.test.ts › reads inline content with no file stored and holds none`.

### `transfers/start-confirm-true`

When a start sets `confirm` to true, the server MUST write the records as soon as the file is read, without waiting at `previewed`.

**Tests:** `compliance/transfers.test.ts › writes at once when the import says confirm and never waits at previewed`.

### `transfers/start-invalid`

If a start names no file, more than one file, or no target, then the server MUST answer `400` and start no transfer.

**Tests:** `compliance/transfers-edges.test.ts › answers 400 to a start that names no file, two files or no target`.

### `transfers/start-replay`

When a start repeats an `Idempotency-Key` with the same body, the server MUST answer with the transfer the first start made and start no second.

**Tests:** `compliance/transfers-edges.test.ts › answers a replay of the same key with the same transfer and starts no second`, `compliance/transfers-credential.test.ts › answers the token a refresh issued with the same transfer, which that token reads`.

### `transfers/start-replay-chain`

If an app's access token repeats a start under an `Idempotency-Key` that a token of another refresh chain of the same app first sent, then the server MUST answer `404 transfer_not_found` and start no transfer.

**Reason:** an `Idempotency-Key` belongs to the app and person (`items/idempotency-signed-in`), but a transfer belongs to one refresh chain, and the kept answer names a transfer the other chain may not use.

**Tests:** `compliance/transfers-credential.test.ts › refuses a token of another refresh chain of the same app 404 transfer_not_found and starts no second`.

### `transfers/blob-unreadable`

If a start names a blob that the caller neither uploaded nor may read through an item, then the server MUST answer `404 blob_not_found`.

**Reason:** a file a caller uploaded is the caller's to import without an item to hold it, and any other file is read only with the access that decides a download.

**Tests:** `compliance/transfers-edges.test.ts › starts at once with a file the starting key uploaded and no item holds, and answers 404 blob_not_found to a key that neither uploaded it nor may read it`.

## Reading the file

### `transfers/encodings`

When a file is Windows-1252 text or UTF-8 text that starts with a byte order mark, the server MUST read its text with every character intact.

**Tests:** `compliance/transfers.test.ts › reads a Windows-1252 file and a UTF-8 file with a byte order mark with their text intact`.

### `transfers/sheet-needed`

If a workbook has several sheets and the start names none, then the server MUST end the transfer as `failed` with the error code `sheet_needed`.

**Tests:** `compliance/transfers-edges.test.ts › fails a workbook of several sheets with sheet_needed when none is named, and reads the sheet that is named`.

### `transfers/sheet-named`

When a start names a sheet of a workbook, the server MUST read that sheet.

**Tests:** `compliance/transfers-edges.test.ts › fails a workbook of several sheets with sheet_needed when none is named, and reads the sheet that is named`.

### `transfers/records-limit`

If a file holds more than 100000 records, then the server MUST end the transfer as `failed` with the error code `too_many_records` and save no item.

**Tests:** `compliance/transfers-edges.test.ts › fails a file of more than 100000 records with too_many_records and saves nothing`.

### `transfers/size-limit`

If a file is larger than 64 MiB, then the server MUST end the transfer as `failed` with the error code `file_too_large` and save no item.

**Tests:** `compliance/transfers-edges.test.ts › fails a file of more than 64 MiB with file_too_large and saves nothing`.

### `transfers/blob-held`

While a transfer is open, the server MUST keep the blob it reads from being purged as an orphan.

**Tests:** `compliance/transfers-lifecycle.test.ts › keeps a blob a transfer reads from being purged while the transfer is open`.

## Writing what the preview listed

### `transfers/confirm-writes`

When the caller confirms a previewed transfer, the server MUST write the records the preview listed and report what it created, updated and left unchanged, with the ids that undo it.

**Tests:** `compliance/transfers.test.ts › writes what the preview listed once confirmed, and reports it with what undoes it`.

### `transfers/confirm-not-previewed`

If the caller confirms a transfer that is not previewed, then the server MUST answer `409 transfer_not_previewed`.

**Tests:** `compliance/transfers.test.ts › answers 409 transfer_not_previewed to a confirm of a transfer that is not previewed`.

### `transfers/rows-match-key`

When a transfer of rows with a match key runs a second time over the same file, the server MUST change no row and list nothing to undo.

**Tests:** `compliance/transfers.test.ts › changes nothing and lists nothing to undo on a second run of rows with a match key`.

### `transfers/changed-since-preview`

If an item changed after the preview, then the server MUST leave it as it is and list the record as changed since the preview.

**Tests:** `compliance/transfers.test.ts › reports a record that changed after the preview and leaves it as it was`.

### `transfers/blanks`

When a cell of the file is blank and the import does not set `blanks` to `clear`, the server MUST keep the value the item holds.

**Tests:** `compliance/transfers.test.ts › keeps a value a blank cell holds unless the import clears blanks`.

### `transfers/refused-record`

If a record holds a value its target cannot take, then the server MUST list the record as refused and save the others.

**Tests:** `compliance/transfers.test.ts › lists a record that cannot be written as refused and saves the rest`.

### `transfers/failed-record`

If a write answers with a server failure, then the server MUST list the records it carried as failed and write the records that follow.

**Tests:** `compliance/transfers-pressure.test.ts › lists a record whose write failed on the server as failed and writes the rest`.

### `transfers/rate-limited`

If the server's own request for a transfer is answered `429` with `Retry-After`, then the server MUST wait that long and send it again.

**Tests:** `compliance/transfers-pressure.test.ts › waits out a 429 with Retry-After and saves what it was sent`.

### `transfers/new-table`

When a start names a new table with the kinds of its columns, the server MUST create the table with those kinds, write the rows, and report the row batch that undoes them.

**Tests:** `compliance/transfers.test.ts › writes into a new table with the kinds named, and undoes the row batch the report lists`.

### `transfers/item-links`

When a start names links, the server MUST write an edge from each imported item to the item its cell names and list the added links in the report.

**Tests:** `compliance/transfers-edges.test.ts › links each imported item to the item its cell names, and reports them`.

### `transfers/link-type-unregistered`

If a start names a link to a type that is not registered, then the server MUST end the transfer as `failed` with the error code `invalid_import` and a message that names the type, and save no item.

**Tests:** `compliance/transfers-edges.test.ts › fails as invalid_import and names the type`.

## Canceling

### `transfers/cancel-writing`

When the caller cancels a writing transfer, the server MUST send no further write, leave what was saved, and end the transfer as `canceled`.

**Tests:** `compliance/transfers-lifecycle.test.ts › sends no more of a writing transfer and leaves what was saved, then answers a cancel of an ended transfer with it unchanged`, `compliance/transfers-credential.test.ts › is sent when nothing comes during the save, and not sent when a cancel comes during it`.

### `transfers/cancel-previewed`

When the caller cancels a previewed transfer, the server MUST end it as `canceled` and save no item.

**Tests:** `compliance/transfers-lifecycle.test.ts › cancels a previewed transfer without saving anything`.

### `transfers/cancel-reading`

When the caller cancels a transfer while the server reads its file, the server MUST end the transfer as `canceled` and never answer it as `previewed`.

**Tests:** `compliance/transfers-lifecycle.test.ts › ends a transfer canceled while it reads its file, and never answers previewed`.

## Who may use a transfer

Only the credentials the item API accepts, an API key or an app's access token, may hold a transfer. The owner's browser session and the local control socket cannot: the API refuses their item and row writes, so a transfer they started would fail.

A key holds the transfers it starts. An app's access token holds a transfer for its refresh chain: the token that started it and every token a refresh issued from that token or from a later one. A refresh chain ends when it can present no unexpired access token and can refresh no further, which happens when its grant is withdrawn, its refresh token is revoked, a replay of its refresh token ends it, or its grant is narrowed below its scopes.

### `transfers/starter-only`

If a credential reads, confirms or cancels a transfer that neither it nor another access token of its refresh chain started, then the server MUST answer `404`.

**Reason:** a transfer holds the records of a file the starter could read, and nothing says another credential may.

**Tests:** `compliance/transfers-edges.test.ts › answers 404 to another credential that reads, confirms or cancels a transfer, and lets one that maintains the instance cancel it`, `compliance/transfers-credential.test.ts › answers 404 to a token of another refresh chain of the same app that reads, confirms or cancels it`.

### `transfers/chain-holds`

When an access token of the refresh chain whose token started a transfer reads, confirms or cancels the transfer, the server MUST answer it as it answers the token that started the transfer.

**Reason:** an app refreshes its access token about every hour, and an MCP client often sooner, so the token that confirms a preview is often not the one that started it.

**Tests:** `compliance/transfers-credential.test.ts › is read and confirmed by the token a refresh issued after its preview, and completes`.

### `transfers/credential-only`

If the owner's browser session or the local control socket starts a transfer, then the server MUST refuse it with the status, code and message that `POST /items/bulk` answers the same caller.

**Reason:** a transfer sends its writes through the API as the credential that started it, so a caller whose own item writes are refused would only start a transfer that fails.

**Tests:** `compliance/transfers-edges.test.ts › refuses a transfer to the owner's session and the local control socket as it refuses their item writes`.

### `transfers/maintainer-cancels`

Where a credential holds `instance.maintain`, the server MUST let it cancel a transfer another credential started.

**Tests:** `compliance/transfers-edges.test.ts › answers 404 to another credential that reads, confirms or cancels a transfer, and lets one that maintains the instance cancel it`.

### `transfers/chain-scopes`

Where an app's access token started a transfer, the server MUST NOT send a request for the transfer that reaches beyond the scopes of the starting token, of any access token of its refresh chain that has read, confirmed or canceled the transfer, or of the chain's newest access token when the request is sent.

**Reason:** a refresh may narrow a token, and a narrowed token must never lead to writes beyond it. The transfer keeps the narrowest scopes it has seen, so a later, wider token of the chain never widens it again.

**Tests:** `compliance/transfers-credential.test.ts › writes with the scopes of the access token that started it, and a token refreshed to read only writes nothing`, `› writes nothing when a token refreshed to read only confirms it, and writes when confirmed with the scopes it started with`, `› writes nothing once its refresh chain is refreshed to read only while it writes, and writes when released unrefreshed`.

### `transfers/chain-outlives-token`

While the refresh chain of the access token that started a transfer has not ended, the server MUST go on sending the transfer's requests after that access token expires or is revoked.

**Reason:** the app refreshes to a new token while its grant stands, as a bulk job goes on (`items/job-token-expiry`). The way to stop an app's work is to withdraw its grant or to revoke its refresh token, which ends the grant (`keys-and-oauth/revoke-refresh-token`).

**Tests:** `compliance/transfers-credential.test.ts › completes when the access token that started it expires while it writes, while its refresh chain stands`, `› goes on when only the access token that started it is revoked while it writes`.

### `transfers/credential-revoked`

If the key that started a transfer is revoked or expires, or the refresh chain of the access token that started it ends, while the transfer runs, then the server MUST send no further request for the transfer and end it as `failed` with the error code `credential_revoked`.

**Reason:** a transfer may do no more than a request presenting its credential, and a credential that has ended presents nothing the server accepts.

**Tests:** `compliance/transfers-lifecycle.test.ts › sends nothing more once its key is revoked while it writes, and no other credential reads it`, `compliance/transfers-credential.test.ts › sends nothing once its grant is withdrawn before it reads, and the same import without the withdrawal writes`, `› sends nothing more once its grant is narrowed below its refresh chain while it writes`, `› sends nothing more once its refresh token is revoked while it writes`, `› is not sent when the key that started the transfer is revoked during the save`, `› is not sent when the grant of the app that started the transfer is withdrawn during the save`.

## How many transfers run and stay open

### `transfers/one-at-a-time`

While a transfer runs, the server MUST leave every other transfer `queued`.

**Tests:** `compliance/transfers-edges.test.ts › keeps a transfer queued while the runner is held on another and reads it once the hold is cleared`.

### `transfers/open-limit`

If four transfers are open, then the server MUST answer a fifth start with `409 transfer_limit_reached`.

**Tests:** `compliance/transfers-lifecycle.test.ts › runs one transfer at a time and leaves the rest queued, and refuses a fifth open transfer with 409 transfer_limit_reached`.

### `transfers/files-limit`

If the files of the open transfers would pass 128 MiB with a new start's file, then the server MUST answer the start with `409 transfer_limit_reached`.

**Reason:** the server holds each open transfer's file and its preview in memory.

**Tests:** `compliance/transfers-lifecycle.test.ts › refuses a start that would take the files of open transfers past 128 MiB with 409 transfer_limit_reached`.

### `transfers/preview-expires`

When a preview has been neither read nor confirmed for 30 minutes, the server MUST end the transfer as `expired` and refuse its confirm.

**Tests:** `compliance/transfers-lifecycle.test.ts › expires a preview nobody confirms or reads for 30 minutes, and refuses its confirm`.

### `transfers/read-keeps-open`

When a caller reads a previewed transfer, the server MUST count the read as use, so that the preview stays open for another 30 minutes.

**Tests:** `compliance/transfers-lifecycle.test.ts › keeps a preview open while it is read`.

## When the server cannot save

### `transfers/progress-not-saved`

If the server cannot save a writing transfer's progress before a write, then the server MUST send no such write and end the transfer as `failed` with the error code `progress_not_saved` and a report that says why it stopped.

**Reason:** progress saved before a write is what lets a restart list that write's records as unsettled.

**Tests:** `compliance/transfers-lifecycle.test.ts › stops a writing transfer without sending a write whose progress could not be saved, and says why`.

### `transfers/end-not-saved`

If the server cannot save the end of a transfer, then the server MUST keep that transfer open and take no other transfer until the end is saved.

**Reason:** an ended transfer that still counts as open would hold its place against the limits, and a runner that went on would write while the instance reports a transfer still writing.

**Tests:** `compliance/transfers-lifecycle.test.ts › stays open, and no other transfer is taken until its end is saved`.

## When the server stops

### `transfers/stop-writing`

When the server stops while a transfer writes, the server MUST end the transfer as `failed` with the error code `server_stopped` and leave what was saved.

**Tests:** `compliance/transfers-lifecycle.test.ts › is failed with server_stopped when the server stops while it writes, and what was saved stands`.

### `transfers/killed-writing`

When the server is killed while a transfer writes, the server MUST on its next start end the transfer as `failed`, list the records of the request in flight as unsettled, and end a previewed transfer as `expired`.

**Tests:** `compliance/transfers-lifecycle.test.ts › is failed with its in-flight records unsettled when the server is killed while it writes, and a previewed one is expired`.

### `transfers/cancel-survives-restart`

When the server stops after a cancel was recorded for a reading or writing transfer, the server MUST on its next start end the transfer as `canceled` without running it again, with what was saved listed and the rest as not attempted.

**Reason:** a caller whose cancel was answered or awaited was told the transfer would send no more.

**Tests:** `compliance/transfers-lifecycle.test.ts › ends a transfer canceled while it reads, and one canceled while it writes, as canceled when the server is killed before they end`.
