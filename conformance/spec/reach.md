# Reach

A reach is the server's proof, for one credential, that an inventory, the direct reads and the event stream a working copy holds were all read under the same limits on what that credential may read. The server gives it in the markers of a copy stream, and a conditional read or a resumed copy stream presents it back. Ordinary reads and write receipts do not give it.

## The copy stream

A copy stream is `GET /events?edges=all&copy=true`. A working copy opens one without a cursor to hydrate, and with its last cursor and reach to resume.

### `reach/copy-bootstrap`

When a credential sends `GET /events?edges=all&copy=true` with neither `Last-Event-ID` nor `X-Marfa-Reach`, the server MUST open a copy stream.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`.

### `reach/copy-resume`

When a credential sends `GET /events?edges=all&copy=true` with one `Last-Event-ID` and one `X-Marfa-Reach` that equals its current reach, the server MUST open a copy stream that resumes after that cursor.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`, `› keeps the reach across content, metadata and write-only authority changes`.

### `reach/copy-query-refused`

If `GET /events` names `copy=true` and a query key other than `edges` and `copy`, a `type` filter, a repeated `edges` or `copy`, or no `edges` or an `edges` other than `all`, then the server MUST answer `400 validation_error` before a stream starts.

**Tests:** `compliance/reach.test.ts › rejects every alternate copy grammar before starting a stream`.

### `reach/copy-not-boolean`

If `GET /events` names a `copy` other than `true` or `false`, then the server MUST answer `400 validation_error` before a stream starts.

**Reason:** a boolean in the query is `true` or `false` and nothing else.

**Tests:** `compliance/reach.test.ts › rejects every alternate copy grammar before starting a stream`.

### `reach/copy-false-plain`

When `GET /events` names `copy=false`, the server MUST open the plain stream, as it does when the request names no `copy`.

**Tests:** `compliance/reach.test.ts › opens the plain stream for copy=false, with no reach in its markers`.

### `reach/copy-resume-unpaired`

If a copy-stream request names `Last-Event-ID` without `X-Marfa-Reach`, or `X-Marfa-Reach` without `Last-Event-ID`, then the server MUST answer `400 validation_error` before a stream starts.

**Tests:** `compliance/reach.test.ts › rejects every alternate copy grammar before starting a stream`.

### `reach/copy-cursor-refused`

If a copy-stream request names a `Last-Event-ID` that is empty, repeated, or not `0` or a decimal beginning with a nonzero digit and at most `9223372036854775807`, then the server MUST answer `400 validation_error` before a stream starts.

**Tests:** `compliance/reach.test.ts › rejects every alternate copy grammar before starting a stream`.

### `reach/copy-reach-refused`

If a copy-stream request names an `X-Marfa-Reach` that is empty, repeated, or not exactly 64 lowercase hexadecimal characters, then the server MUST answer `400 validation_error` before a stream starts.

**Tests:** `compliance/reach.test.ts › rejects every alternate copy grammar before starting a stream`.

### `reach/copy-reach-ordinary`

If a credential that reads some type sends `GET /events` naming `X-Marfa-Reach` and no `copy=true`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/reach.test.ts › rejects every alternate copy grammar before starting a stream`.

### `reach/copy-no-type`

If a key whose type map reaches no type sends `GET /events` naming `copy` and a query the copy grammar refuses, then the server MUST answer `403 type_not_permitted` and not `400`.

**Reason:** a key that may read nothing is told so before it is told how to spell a request it could not use.

**Tests:** `compliance/declared-refusals.test.ts › answers a copy stream request with a stray key 401, then 403 for a key that reads no type`.

### `reach/copy-refusal-order`

When a copy-stream request meets more than one of the answers this chapter gives it, the server MUST give the first in this order: no valid credential, `401`; a request the copy grammar refuses, `403` where the credential's type map reaches no type and `400` otherwise; a log that went back behind the cursor, `409 log_went_back`; a reach that differs from the credential's current one, `409 reach_changed`; a credential whose type map reaches no type, `403`.

**Tests:** `compliance/declared-refusals.test.ts › answers a copy stream request with a stray key 401, then 403 for a key that reads no type`, `compliance/reach-order.test.ts › answers 401 to a request with no credential before it asks the reach`, `› answers 400 to a request that is not well formed before it asks the reach`, `› answers 409 to a stale reach before it asks whether the key reaches any type, and 403 to the same key without one`, `compliance/server-restored-events.test.ts › tells a copy stream resumed under a stale reach that the log went back, once the restored server has written past its cursor`.

### `reach/log-checked-before-reach`

If a copy stream resumes with an event fingerprint in `X-Marfa-Cursor-Fingerprint` from a cursor the log went back behind (`events/resume-fingerprint-other`, `events/resume-fingerprint-ahead`), then the server MUST answer `409 log_went_back` whether or not its reach differs from the credential's current one.

**Reason:** a restore can move the reach too, and a client told only `reach_changed` rebuilds its copy and drops the writes the restored server lost.

**Tests:** `compliance/server-restored-events.test.ts › tells a copy stream resumed under a stale reach that the log went back, once the restored server has written past its cursor`.

## What a copy stream sends

### `reach/stream-no-header`

When a copy stream starts, the server MUST NOT carry `X-Marfa-Reach` on the response.

**Reason:** the reach of a stream is in its markers, where a client reads it with the cursor it belongs to.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`.

### `reach/marker-first`

When a copy stream starts, the server MUST send `stream_cursor` as its first event frame.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`, `compliance/event-retention.test.ts › ends a copy stream resumed behind the retained log with stream_cursor and then catchup_too_old`.

### `reach/marker-no-id`

The server MUST send `stream_cursor` and `stream_live` without an SSE `id`.

**Reason:** a marker is not an event of the log, so a client that resumes from the last `id` it saw never resumes from one.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`.

### `reach/marker-body`

When a copy-stream request carries no `X-Marfa-Cursor-Fingerprint`, the server MUST send the body of `stream_cursor` and of `stream_live` as an object of exactly the string members `event_type`, `cursor`, `instance_id` and `reach`.

**Reason:** a released device refuses a marker with any other member and expires its copy, so a new member reaches only a device that asks for it.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`, `device/hydrate-every-type-live.test.ts › holds every type registered before the hydration in one pass, and takes a later item of each by its event`.

### `reach/marker-body-fingerprinted`

When a copy-stream request carries `X-Marfa-Cursor-Fingerprint`, the server MUST send the body of `stream_cursor` and of `stream_live` as an object of exactly the members `event_type`, `cursor`, `cursor_fingerprint`, `instance_id` and `reach`, and `resume_checked` in a resumed `stream_cursor`.

**Tests:** `compliance/server-restored-events.test.ts › sends cursor_fingerprint on the markers only to a request that asks with X-Marfa-Cursor-Fingerprint`.

### `reach/marker-event-type`

The server MUST give `event_type` in the body of `stream_cursor` and of `stream_live` the name of the SSE event that carries it.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`.

### `reach/marker-cursor`

The server MUST give `cursor` in a marker as `0` or a decimal beginning with a nonzero digit, at most `9223372036854775807`.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`.

### `reach/marker-reach`

The server MUST give `reach` in a marker as exactly 64 lowercase hexadecimal characters.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`.

### `reach/marker-instance`

The server MUST give `instance_id` in a marker as the `instance_id` that `GET /` answers.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`.

### `reach/marker-same-reach`

When nothing changes between them, the server MUST give `stream_cursor` and `stream_live` of one copy stream the same `instance_id` and `reach`.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`.

### `reach/marker-live-bound`

The server MUST give the `cursor` of `stream_live` a value at least the `cursor` of `stream_cursor`, the resume cursor and the `id` of every event the stream sent.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`.

### `reach/marker-live-after-replay`

When a copy stream has events to replay or hold, the server MUST send `stream_live` after it has sent them.

**Reason:** only a live marker that follows complete replay certifies that a working copy holds everything up to its cursor.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`, `compliance/stream-copy-opening-faults.test.ts › delivers what is written while it waits before it announces stream_live under the reach it opened with`.

### `reach/resume-same-reach`

When a copy stream resumes under a matching reach, the server MUST repeat the `instance_id` and `reach` the request named in `stream_cursor` and in `stream_live`.

**Tests:** `compliance/reach.test.ts › bootstraps and resumes with one instance, cursor and opaque reach`, `› keeps the reach across content, metadata and write-only authority changes`.

### `reach/resume-ahead`

If a copy stream resumes from a cursor past the head of the log with no event fingerprint in `X-Marfa-Cursor-Fingerprint`, then the server MUST send `stream_cursor` and then a `cursor_ahead` frame without an `id`, carrying `requested` and `head`.

**Tests:** `compliance/reach.test.ts › ends a copy stream resumed past the head with cursor_ahead and no live marker`.

### `reach/resume-ahead-closes`

When a copy stream sends `cursor_ahead`, the server MUST close the stream and send no `stream_live`.

**Tests:** `compliance/reach.test.ts › ends a copy stream resumed past the head with cursor_ahead and no live marker`.

### `reach/resume-ahead-no-live`

If a copy stream resumes from a cursor past the head of the log, then the server MUST NOT send `stream_live`.

**Tests:** `compliance/reach.test.ts › ends a copy stream resumed past the head with cursor_ahead and no live marker`.

### `reach/resume-too-old`

If a copy stream resumes from a cursor after which the log no longer holds the events, then the server MUST send `stream_cursor` before it sends `catchup_too_old`.

**Reason:** a client reads the position and reach a copy stream was served under in `stream_cursor` before it learns that its cursor is gone, as it does for every other copy stream.

**Tests:** `compliance/event-retention.test.ts › ends a copy stream resumed behind the retained log with stream_cursor and then catchup_too_old`.

### `reach/opening-incomplete`

If the server cannot read the head of the log when a copy stream opens, then the server MUST send neither `stream_cursor` nor `stream_live` and end the stream with `stream_incomplete`.

**Reason:** a marker invented without a head would certify a head the server did not read.

**Tests:** `compliance/stream-copy-opening-faults.test.ts › ends a copy stream with stream_incomplete, and sends neither stream_cursor nor stream_live, when the read of the head fails`.

## What a reach is bound to

### `reach/per-credential`

When two working keys, or the access tokens of two apps, that read the same things each open a copy stream, the server MUST give them different reaches.

**Tests:** `compliance/reach.test.ts › answers 409 to a reach minted for another credential, on every door and on resume`, `compliance/reach-order.test.ts › is the same for the access tokens an app holds before and after a refresh, and differs for another app`.

### `reach/per-app`

When two access tokens of one app that hold the same scopes open a copy stream, the server MUST give them one reach.

**Reason:** a refresh changes the token, not what the app may read.

**Tests:** `compliance/reach-order.test.ts › is the same for the access tokens an app holds before and after a refresh, and differs for another app`.

### `reach/per-app-extension-reads`

When two access tokens of one app whose scopes read different extension namespaces each open a copy stream, the server MUST give them different reaches.

**Reason:** the working copy filled under one holds extension data the other may not read, or lacks data it may.

**Tests:** `compliance/extension-scopes.test.ts › differs once the app's extension reads widen or narrow, and is the same where only extension writes differ`.

### `reach/per-app-extension-writes`

When two access tokens of one app whose scopes differ only in which extension namespaces they write each open a copy stream, the server MUST give them one reach.

**Tests:** `compliance/extension-scopes.test.ts › differs once the app's extension reads widen or narrow, and is the same where only extension writes differ`.

### `reach/moves-type-reach`

When a key's read reach over item types narrows or widens, the server MUST give the key a different reach.

**Tests:** `compliance/reach.test.ts › refuses stale HTTP and resume proofs before resource lookup after retype, read narrowing or read widening`.

### `reach/moves-edge-reach`

When a key's read reach over edge types narrows or widens, the server MUST give the key a different reach.

**Tests:** `compliance/reach.test.ts › changes the reach when a key's edge reads narrow or widen, and keeps it when only edge writes change`.

### `reach/moves-metadata-reach`

When a key's read reach over metadata narrows or widens, the server MUST give the key a different reach.

**Tests:** `compliance/reach.test.ts › changes the reach when a key's metadata reads narrow or widen, and keeps it when only metadata writes change`.

### `reach/moves-extension-reach`

When a key's read reach over extensions narrows or widens, the server MUST give the key a different reach.

**Tests:** `compliance/reach.test.ts › changes the reach when a key's extension reads narrow or widen, and keeps it when only extension writes change`.

### `reach/moves-source-filter`

When the source filter that applies to a key changes, whether the instance's or the key's own, the server MUST give the key a different reach.

**Tests:** `compliance/reach.test.ts › classifies source-excluded direct items and neighbors without admitting them to a listed page`, `› changes the reach when a key's own source filter narrows, widens or clears`.

### `reach/moves-mapping-reads`

When the types a plugin's connector key reads through its connector's mapping change, or the sources whose items count as the owner's there (`plugins/reach-owner-source`), the server MUST give the key a different reach.

**Reason:** items leave or enter what the key reads with no write to them, so no event tells the key.

**Tests:** `compliance/reach-retype.test.ts › changes the reach of a plugin's connector key when what its mapping reads changes, and keeps it at a save that changes only a tier`.

### `reach/keeps-write-reach`

When a key's write reach changes and its read reach does not, the server MUST leave the key's reach as it was.

**Tests:** `compliance/reach.test.ts › keeps the reach across content, metadata and write-only authority changes`, `› changes the reach when a key's edge reads narrow or widen, and keeps it when only edge writes change`, `› changes the reach when a key's metadata reads narrow or widen, and keeps it when only metadata writes change`, `› changes the reach when a key's extension reads narrow or widen, and keeps it when only extension writes change`.

### `reach/keeps-content`

When a write that moves no item to another type changes an item's properties or its metadata, the server MUST leave the reach as it was.

**Tests:** `compliance/reach.test.ts › keeps the reach across content, metadata and write-only authority changes`.

### `reach/keeps-lifecycle`

When a write that moves no item to another type changes an item's tier or state, or moves it to the bin or restores it, the server MUST leave the reach as it was.

**Tests:** `compliance/reach.test.ts › keeps the reach across a tier change, a state change, a trash and a restore`.

### `reach/moves-retype-across`

When a write or a `POST /types/{id}/move` job moves an item from a type a credential may read to one it may not, or from one it may not to one it may, the server MUST give the credential a different reach.

**Reason:** the item leaves or enters what the credential reads, with the edges drawn from it (`edges/read-id-from`) and the table values that name it (`tables/rows-item-withheld`), and no event tells a credential that lost the item, since the event of the move names a type it may not read.

**Tests:** `compliance/reach-retype.test.ts › changes the reach of a key that reads only the type an item leaves, and of one that reads only the type it enters`, `› changes the reach of a key narrowed before a move and widened again after it`, `compliance/reach.test.ts › refuses stale HTTP and resume proofs before resource lookup after retype, read narrowing or read widening`, `› ends an open copy stream with a no-id detail-free terminal after a structural change`, `› changes the reach when a bulk write retypes an item, and keeps it when the type is unchanged`, `compliance/reach-order.test.ts › changes the reach for a PATCH that moves the item to another type and writes properties, and keeps it for one that writes properties alone`, `device/reach-live.test.ts › expires on real %s and rebuilds without losing unsent work`.

### `reach/moves-retype-filtered`

Where the source filter that applies to a credential names a type, when a write or a `POST /types/{id}/move` job moves an item to another type, the server MUST give the credential a different reach.

**Reason:** the move can take the item out of what the filter hides, and the listing then gives the edges drawn from it (`edges/read-source-filter`), which no event announces.

**Tests:** `compliance/reach-retype.test.ts › changes the reach of a key under a source filter when an item moves between two types it reads`.

### `reach/moves-retype-mapped`

When a write or a `POST /types/{id}/move` job moves an item to another type, the server MUST give a plugin's connector key a different reach.

**Reason:** the key's mapping decides by an item's source as well as its type (`plugins/reach-target-own-source`, `plugins/reach-owner-source`), so its type map alone does not tell whether the move took the item out of what the key reads or brought it in.

**Tests:** `compliance/reach-retype.test.ts › changes the reach of a plugin's connector key at every move, its own item's out of the type its mapping reads included`.

### `reach/keeps-retype-within`

Where a credential is not a plugin's connector key and no source filter that names a type applies to it, when a write or a `POST /types/{id}/move` job moves an item between two types the credential may read, or between two it may not, the server MUST leave the credential's reach as it was.

**Reason:** a credential that reads both types is sent the move as `item.updated` (`events/update-announced`, `types/move-announced`), from which a device holds the item at its new type, lets it go (`device/catch-up-leaves-slice`) or brings it in (`device/catch-up-entering-edges`). A credential that reads neither could not read the item before the move or after it.

**Tests:** `compliance/reach-retype.test.ts › keeps the reach of a key that reads both types and of one that reads neither, by PATCH, by a bulk write and by a type move`, `› sends a key that reads both types the move on its open copy stream`, `device/retype-live.test.ts › takes another client's change of type from its event, reading no listing page`.

### `reach/keeps-same-type`

When a write names the type the item already has, the server MUST leave the reach as it was.

**Tests:** `compliance/reach.test.ts › changes the reach when a bulk write retypes an item, and keeps it when the type is unchanged`.

### `reach/moves-edge-from-across`

When `PATCH /edges/{id}` moves an edge from an item whose type a credential may read to one whose type it may not, or from one whose type it may not to one whose type it may, the server MUST give the credential a different reach.

**Reason:** the edge leaves or enters what the credential reads (`edges/read-id-from`), and no event tells a credential that lost it, since the event of the move names the new from item alone (`edges/move-announced-no-old-end`).

**Tests:** `compliance/reach-retype.test.ts › changes the reach of a key that reads the type of only one of the two from items, as the key loses the edge or gains it`, `device/retype-live.test.ts › expires where its key reads only one of an edge's two from items, and fills again without the edge or with it`.

### `reach/moves-edge-from-filtered`

Where the source filter that applies to a credential names a type, when `PATCH /edges/{id}` moves the from item of an edge, the server MUST give the credential a different reach.

**Reason:** the filter decides by an item's source as well as its type, so the move can bring the edge into what the listing gives, or take it out, though both from items have one type (`edges/read-source-filter`).

**Tests:** `compliance/reach-retype.test.ts › changes the reach of a key under a source filter and of a plugin's connector key, though both from items have one type`.

### `reach/moves-edge-from-mapped`

When `PATCH /edges/{id}` moves the from item of an edge, the server MUST give a plugin's connector key a different reach.

**Reason:** the key's mapping decides by an item's source as well as its type (`plugins/reach-target-own-source`, `plugins/reach-owner-source`), so its type map alone does not tell whether the edge left what the key reads or entered it.

**Tests:** `compliance/reach-retype.test.ts › changes the reach of a key under a source filter and of a plugin's connector key, though both from items have one type`.

### `reach/keeps-edge-from-within`

Where a credential is not a plugin's connector key and no source filter that names a type applies to it, when `PATCH /edges/{id}` moves an edge between two from items whose types the credential may read, or between two whose types it may not, the server MUST leave the credential's reach as it was.

**Reason:** a credential that reads both is sent the move as `edge.updated` (`edges/move-announced`), from which a device holds the edge at its new from item (`device/catch-up-edge-from`) or lets it go (`device/catch-up-edge-moved-out`). A note filed under another parent moves between two items of one type.

**Tests:** `compliance/reach-retype.test.ts › keeps the reach of a key that reads both from items and of one that reads neither, between two types and within one`, `› sends a key that reads both from items the move on its open copy stream`, `compliance/reach.test.ts › keeps the reach when an edge is created or deleted, and when either end of it moves among items the key reads`, `device/retype-live.test.ts › takes another client's move of a note to another parent from its event, reading no listing page`.

### `reach/keeps-edge-writes`

When a write that moves no item to another type creates or deletes an edge, or `PATCH /edges/{id}` moves only the to item of an edge, the server MUST leave the reach as it was.

**Tests:** `compliance/reach.test.ts › keeps the reach when an edge is created or deleted, and when either end of it moves among items the key reads`.

### `reach/moves-type-topology`

When a type is registered or deleted, or a replacement gives a type another `parent`, the server MUST change the reach.

**Tests:** `compliance/reach.test.ts › changes the reach when a custom type is created, re-parented or deleted, and keeps it when an update keeps the parent`.

### `reach/keeps-type-update`

When a replacement of a type keeps its `parent`, the server MUST leave the reach as it was.

**Tests:** `compliance/reach.test.ts › changes the reach when a custom type is created, re-parented or deleted, and keeps it when an update keeps the parent`.

### `reach/moves-edge-type`

When an edge type is registered or deleted, the server MUST change the reach.

**Tests:** `compliance/reach.test.ts › changes the reach when a custom edge type is created or deleted`.

### `reach/keeps-purge`

When a request or a retention sweep purges an item, the server MUST leave the reach as it was.

**Reason:** a purge reaches a working copy through its `item.purged` and `edge.deleted` events (`items/purge-announced`, `items/purge-edges`, `events/sweep-purge-announced`, `events/sweep-purge-edges`), so a copy that drops the item from them holds what the server holds.

**Tests:** `compliance/reach-sweep.test.ts › keeps the reach across a requested purge and a sweep that purges an item`, `device/sweep-purge-live.test.ts › takes a sweep's purge as events, as a requested purge, without expiring a copy or reading a listing page`.

### `reach/change-before-answer`

When the server answers a write that changes the reach, the server MUST already refuse the earlier reach with `409 reach_changed`.

**Reason:** a working copy that read data after the write under the earlier reach would adopt data the reach no longer covers.

**Tests:** `compliance/reach.test.ts › refuses stale HTTP and resume proofs before resource lookup after retype, read narrowing or read widening`.

### `reach/keeps-on-rollback`

If `PATCH /items/{id}` moving an item to another type is refused `409 link_taken`, then the server MUST leave the reach as it was.

**Tests:** `compliance/reach-order.test.ts › answers link_taken to a move onto a link another item holds and leaves the reach as it was, and changes it for a move onto a free link`.

## Conditional reads

A conditional read is one of `GET /items`, `GET /items/{id}`, `GET /items/{id}/edges`, `GET /items/{id}/tables`, `GET /items/{id}/tables/{table}/rows`, `GET /edges`, `GET /edges/{id}`, `GET /types`, `GET /edge-types`, `GET /keys/current` and `POST /items/bulk-get` that carries one `X-Marfa-Reach` header. A path is one of those of the conditional reads when it has the shape of one with any value in place of `{id}` and `{table}`, so `GET /items/stats` has the path of `GET /items/{id}` and is not a conditional read.

### `reach/conditional-certified`

When a credential sends a conditional read whose header equals its current reach and the read answers `2xx`, the server MUST carry `X-Marfa-Reach` on the answer with that value.

**Tests:** `compliance/reach.test.ts › walks conditional metadata pages to explicit null and certifies every supported read door`, `› refuses stale HTTP and resume proofs before resource lookup after retype, read narrowing or read widening`, `› certifies a bulk read by id and answers listed for each item it returns, in order, false for a source-excluded one`, `› certifies the table doors a copy fills from, and an absent item or table, and refuses them under an earlier reach`.

### `reach/conditional-no-store`

When a conditional read carries `X-Marfa-Reach` on its answer, the server MUST carry `Cache-Control: no-store` with it.

**Tests:** `compliance/reach.test.ts › walks conditional metadata pages to explicit null and certifies every supported read door`, `› certifies matching resource absence without certifying generic validation or authentication failures`, `› certifies a bulk read by id and answers listed for each item it returns, in order, false for a source-excluded one`, `› certifies the table doors a copy fills from, and an absent item or table, and refuses them under an earlier reach`.

### `reach/conditional-no-body-reach`

When a conditional read answers, the server MUST NOT carry a reach in the body.

**Tests:** `compliance/reach.test.ts › walks conditional metadata pages to explicit null and certifies every supported read door`, `› certifies matching resource absence without certifying generic validation or authentication failures`, `› certifies a bulk read by id and answers listed for each item it returns, in order, false for a source-excluded one`, `› certifies the table doors a copy fills from, and an absent item or table, and refuses them under an earlier reach`.

### `reach/conditional-ordinary`

When a credential sends `GET /items?include=metadata`, `GET /items/{id}` or `POST /items/bulk-get` without `X-Marfa-Reach`, the server MUST answer it as an ordinary read, without `X-Marfa-Reach`.

**Tests:** `compliance/reach.test.ts › walks conditional metadata pages to explicit null and certifies every supported read door`, `› certifies a bulk read by id and answers listed for each item it returns, in order, false for a source-excluded one`, `› answers a system item to a bulk read under a reach only when include names hidden`.

### `reach/conditional-item-page`

If `GET /items` names `X-Marfa-Reach` and no `include` that holds `metadata`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/reach.test.ts › rejects unsupported conditional doors, malformed proofs and metadata-free item pages`, `compliance/reach-order.test.ts › is refused as one whose include lacks metadata is, under a reach that matches`.

### `reach/unconditional-reach-refused`

If a `GET` other than `GET /events` names `X-Marfa-Reach` on an operation that is not a conditional read, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/reach.test.ts › rejects unsupported conditional doors, malformed proofs and metadata-free item pages`, `› answers 400 outside the supported doors before asking who is calling, and 401 first on an unsupported door inside them`, `compliance/version-reach.test.ts › answers 400 validation_error to the X-Marfa-Reach header on a history`.

### `reach/write-header-ignored`

When a write names `X-Marfa-Reach`, the server MUST answer it as it answers the same write without the header.

**Reason:** a reach certifies reads; a write is held to its `version`, not to what the writer could read.

**Tests:** `compliance/reach-order.test.ts › answers a write carrying a stale, a malformed or a matching reach as it answers one without the header`.

### `reach/write-header-replay`

When a write repeats an `Idempotency-Key` and its body under another `X-Marfa-Reach`, the server MUST replay the first answer.

**Tests:** `compliance/reach-order.test.ts › replays a write under one Idempotency-Key whatever reach header it carries, and still refuses the key for another body`.

### `reach/conditional-reach-refused`

If a conditional read names an `X-Marfa-Reach` that is empty, repeated, or not exactly 64 lowercase hexadecimal characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/reach.test.ts › rejects unsupported conditional doors, malformed proofs and metadata-free item pages`, `compliance/reach-order.test.ts › answers 401, then 400 to a malformed reach, then 409 to a stale one before it checks the ids or asks whether the key reaches any type`.

### `reach/conditional-query-ordinary`

If a conditional read whose header equals the credential's current reach names a query the ordinary read refuses, then the server MUST answer the ordinary `400 validation_error`.

**Tests:** `compliance/reach.test.ts › answers 409 before a validation 400 and before a resource 403 under a stale reach`.

### `reach/conditional-order`

When a `GET` other than `GET /events`, or a `POST /items/bulk-get` whose body is within its operation's cap, nested at most 64 levels and holds no surrogate escape without a partner, names `X-Marfa-Reach` and meets more than one of the answers this chapter gives it, the server MUST give the first in this order: a path outside those of the conditional reads, `400`; no valid credential, `401`; an operation that is not a conditional read, `400`; a header that is not one 64-character lowercase hexadecimal value, `400`; an item page without `metadata`, `400`; a reach that differs from the credential's current one, `409`; then the answers of the ordinary read.

**Reason:** a stale reach is refused before the query, the credential's reach or the resource is judged, so that the refusal says nothing about them.

**Tests:** `compliance/reach.test.ts › answers 400 outside the supported doors before asking who is calling, and 401 first on an unsupported door inside them`, `› answers 409 before a validation 400 and before a resource 403 under a stale reach`, `› refuses stale HTTP and resume proofs before resource lookup after retype, read narrowing or read widening`, `compliance/reach-order.test.ts › answers 400 to a malformed copy of a stale reach, and 409 to the stale reach itself`, `› answers 400 to an item page that asks for no metadata, though its reach is stale`, `› answers 401, then 400 to a malformed reach, then 409 to a stale one before it checks the ids or asks whether the key reaches any type`.

### `reach/conditional-coherent`

While a write that changes the reach lands, the server MUST NOT answer a conditional read with a body that mixes what the item set held before the write and after it.

**Tests:** `compliance/reach-coherent.test.ts › answers 409, or an answer that is wholly before the write or wholly after it`.

## What a conditional read certifies

### `reach/certified-absent`

When a conditional read whose header equals the credential's current reach answers `404 item_not_found`, `404 edge_not_found` or `404 table_not_found`, the server MUST carry `X-Marfa-Reach` and `Cache-Control: no-store` on the answer.

**Tests:** `compliance/reach.test.ts › certifies matching resource absence without certifying generic validation or authentication failures`, `› certifies type not permitted, edge permission denied and a hidden-type absence under the matching reach`, `› certifies the table doors a copy fills from, and an absent item or table, and refuses them under an earlier reach`.

### `reach/certified-type-refused`

When a conditional read whose header equals the credential's current reach answers `403 type_not_permitted`, the server MUST carry `X-Marfa-Reach` and `Cache-Control: no-store` on the answer.

**Tests:** `compliance/reach.test.ts › certifies type not permitted, edge permission denied and a hidden-type absence under the matching reach`, `› answers 409 before a validation 400 and before a resource 403 under a stale reach`.

### `reach/certified-edge-refused`

When a conditional read whose header equals the credential's current reach answers `403 edge_type_not_permitted`, the server MUST carry `X-Marfa-Reach` and `Cache-Control: no-store` on the answer.

**Tests:** `compliance/reach.test.ts › certifies type not permitted, edge permission denied and a hidden-type absence under the matching reach`, `› answers 409 before a validation 400 and before a resource 403 under a stale reach`.

### `reach/certified-keys-current`

When an app's access token sends `GET /keys/current` with a header that equals its current reach, the server MUST answer `403 forbidden` with `X-Marfa-Reach` and `Cache-Control: no-store`.

**Reason:** an app can read the content of a working copy and is refused this operation by its kind of credential, which the matching reach lets it tell from a refusal of what it may read.

**Tests:** `compliance/reach.test.ts › certifies an approved app's current-key refusal under its matching reach`, `› answers 409 before a validation 400 and before a resource 403 under a stale reach`.

### `reach/uncertified-failures`

When the server answers a request that names `X-Marfa-Reach` with other than a `2xx`, `404 item_not_found`, `404 edge_not_found`, `404 table_not_found`, `403 type_not_permitted`, `403 edge_type_not_permitted`, or `403 forbidden` on `GET /keys/current`, the server MUST NOT carry `X-Marfa-Reach` on the answer.

**Tests:** `compliance/reach.test.ts › certifies matching resource absence without certifying generic validation or authentication failures`, `› rejects unsupported conditional doors, malformed proofs and metadata-free item pages`, `› answers 409 before a validation 400 and before a resource 403 under a stale reach`, `compliance/reach-order.test.ts › carries none on a 400 or a 409 to a conditional read, and carries one on the same door when the read succeeds`, `› answers 401, then 400 to a malformed reach, then 409 to a stale one before it checks the ids or asks whether the key reaches any type`.

## Which items a reach lists

### `reach/page-next-cursor`

When a credential sends `GET /items` with a matching `X-Marfa-Reach` and `include=metadata`, the server MUST carry `next_cursor` on every page, a string until the last page and `null` on it.

**Reason:** a walk of the pages ends only at an explicit `null`.

**Tests:** `compliance/reach.test.ts › walks conditional metadata pages to explicit null and certifies every supported read door`.

### `reach/page-items`

When a credential sends `GET /items` with a matching `X-Marfa-Reach` and `include=metadata`, the server MUST answer each item with `item`, `metadata` and `listed` `true`.

**Tests:** `compliance/reach.test.ts › walks conditional metadata pages to explicit null and certifies every supported read door`.

### `reach/page-excludes`

When the source filter that applies to a credential excludes an item, the server MUST leave the item out of a conditional metadata page of `GET /items`.

**Tests:** `compliance/reach.test.ts › classifies source-excluded direct items and neighbors without admitting them to a listed page`.

### `reach/listed-direct`

When a credential sends `GET /items/{id}` with a matching `X-Marfa-Reach` for an item it may read, the server MUST carry a boolean `listed` beside the `item`.

**Tests:** `compliance/reach.test.ts › classifies source-excluded direct items and neighbors without admitting them to a listed page`, `› delivers source-excluded update, metadata, delete and restore carriers with listed false`, `› changes the reach when a key's own source filter narrows, widens or clears`.

### `reach/listed-neighbor`

When a credential sends `GET /items/{id}` with a matching `X-Marfa-Reach` and `include=neighbors`, the server MUST carry a boolean `listed` on each neighbor.

**Tests:** `compliance/reach.test.ts › classifies source-excluded direct items and neighbors without admitting them to a listed page`.

### `reach/listed-definition`

When the server answers `listed`, the server MUST answer `false` for an item whose type the source filter that applies to the credential names and whose source it does not name, and `true` for any other item.

**Reason:** `listed` says whether the item belongs to the working copy's inventory, before the device slices it by type or tier.

**Tests:** `compliance/reach.test.ts › classifies source-excluded direct items and neighbors without admitting them to a listed page`, `› changes the reach when a key's own source filter narrows, widens or clears`, `› certifies a bulk read by id and answers listed for each item it returns, in order, false for a source-excluded one`.

### `reach/listed-by-id`

When a credential sends `GET /items/{id}` with a matching `X-Marfa-Reach` for an item it may read that the source filter excludes, the server MUST answer `200` with `listed` `false`.

**Reason:** a read by id is not narrowed by the source filter (`types/source-filter-by-id`), so a device that holds the item can still refresh it.

**Tests:** `compliance/reach.test.ts › classifies source-excluded direct items and neighbors without admitting them to a listed page`.

### `reach/listed-bulk-get`

When a credential sends `POST /items/bulk-get` with a matching `X-Marfa-Reach`, the server MUST answer a `listed` list holding a boolean for each answered item, in the order of `data`.

**Reason:** the source filter does not narrow a read by id (`types/source-filter-by-id`), so `listed` is how a device that reads many items by id at once learns which of them belong to its inventory.

**Tests:** `compliance/reach.test.ts › certifies a bulk read by id and answers listed for each item it returns, in order, false for a source-excluded one`, `› answers a system item to a bulk read under a reach only when include names hidden`.

### `reach/listed-not-on-edges`

When a conditional read answers an edge, the server MUST NOT carry `listed` on it.

**Tests:** `compliance/reach.test.ts › walks conditional metadata pages to explicit null and certifies every supported read door`.

## Write receipts

### `reach/receipt-uncertified`

When `POST /items`, `POST /edges`, `POST /folders` or `POST /views` creates an item or edge, the server MUST answer it without `X-Marfa-Reach` and without a reach in the body.

**Reason:** a receipt says what the write did, and not what a key's reach covers, so a device reads under its reach again before it adopts what the write left.

**Tests:** `compliance/reach.test.ts › returns item, edge and view write receipts without a reach certificate`, `compliance/reach-folder-receipt.test.ts › returns a folder write receipt without a reach certificate`.

## A reach that changed

### `reach/changed-conditional`

If a conditional read names an `X-Marfa-Reach` of the right form that differs from the credential's current reach, then the server MUST answer `409 reach_changed`.

**Tests:** `compliance/reach.test.ts › rejects every alternate copy grammar before starting a stream`, `› classifies source-excluded direct items and neighbors without admitting them to a listed page`, `› refuses stale HTTP and resume proofs before resource lookup after retype, read narrowing or read widening`, `› answers 409 to a reach minted for another credential, on every door and on resume`, `› certifies a bulk read by id and answers listed for each item it returns, in order, false for a source-excluded one`, `› certifies the table doors a copy fills from, and an absent item or table, and refuses them under an earlier reach`.

### `reach/changed-resume`

If a copy-stream request resumes under an `X-Marfa-Reach` of the right form that differs from the credential's current reach, then the server MUST answer `409 reach_changed` as an HTTP answer and not as a stream.

**Tests:** `compliance/reach.test.ts › rejects every alternate copy grammar before starting a stream`, `› refuses stale HTTP and resume proofs before resource lookup after retype, read narrowing or read widening`, `› answers 409 to a reach minted for another credential, on every door and on resume`.

### `reach/changed-body`

When the server answers `409 reach_changed`, the server MUST send exactly the body `{"error":{"code":"reach_changed","message":"The reach changed. Rebuild the working copy."}}`.

**Reason:** the body names no policy and no resource, so a key learns nothing about what it may no longer read.

**Tests:** `compliance/reach.test.ts › rejects every alternate copy grammar before starting a stream`, `› refuses stale HTTP and resume proofs before resource lookup after retype, read narrowing or read widening`, `› answers 409 to a reach minted for another credential, on every door and on resume`.

### `reach/changed-uncertified`

When the server answers `409 reach_changed`, the server MUST NOT carry `X-Marfa-Reach` on the answer.

**Tests:** `compliance/reach.test.ts › refuses stale HTTP and resume proofs before resource lookup after retype, read narrowing or read widening`, `› answers 409 to a reach minted for another credential, on every door and on resume`.

### `reach/terminal-frame`

When the reach of a copy stream changes after the stream has started, the server MUST send one frame with `event: reach_changed`, no `id` and the data `{"event_type":"reach_changed"}`.

**Reason:** the data holds no cursor, certificate, instance or resource, so a stream that may no longer read what it carried is told nothing more.

**Tests:** `compliance/reach.test.ts › ends an open copy stream with a no-id detail-free terminal after a structural change`.

### `reach/terminal-closes`

When the server has sent `reach_changed` on a copy stream, the server MUST close the stream without sending another frame, `stream_live` included.

**Tests:** `compliance/reach.test.ts › ends an open copy stream with a no-id detail-free terminal after a structural change`.

### `reach/terminal-withholds`

When the reach of a copy stream changes after the stream has started, the server MUST NOT send the frame that announced the change.

**Tests:** `compliance/reach.test.ts › ends an open copy stream with a no-id detail-free terminal after a structural change`.

### `reach/terminal-races`

While a copy stream replays, has a frame written while it opened still to send, or is about to announce `stream_live`, if the reach changes, then the server MUST end the stream with `reach_changed`.

**Reason:** a change counts once it has committed before the read of the page or the marker, because each is read in one snapshot under the reach that held there. A change committed after that read is caught by the next read, by a resume or by any conditional read.

**Tests:** `compliance/copy-stream-races.test.ts › ends with reach_changed and sends no replayed frame and no stream_live`, `› ends with reach_changed and sends neither the frame written while it opened nor stream_live`, `› ends with reach_changed and does not announce stream_live`.

### `reach/terminal-races-silent`

While a copy stream replays, has a frame written while it opened still to send, or is about to announce `stream_live`, if the reach changes, then the server MUST send neither `stream_live` nor a frame of the changed data.

**Tests:** `compliance/copy-stream-races.test.ts › ends with reach_changed and sends no replayed frame and no stream_live`, `› ends with reach_changed and sends neither the frame written while it opened nor stream_live`, `› ends with reach_changed and does not announce stream_live`.

## What a copy stream says about each item

### `reach/frame-listed`

When a copy stream sends `item.created`, `item.updated`, `item.state_changed`, `item.trashed`, `item.restored`, `item.purged` or `metadata.changed`, the server MUST carry a boolean `listed` in the frame, on a live stream and on a replayed one.

**Tests:** `compliance/reach.test.ts › sends listed on created, state changed and purged frames, live and replayed`, `› delivers source-excluded update, metadata, delete and restore carriers with listed false`, `› ends an open copy stream with a no-id detail-free terminal after a structural change`.

### `reach/frame-excluded`

When the source filter that applies to a credential excludes an item the credential may read, the server MUST still send the item's frames on a copy stream, each with `listed` `false` and an `id`.

**Reason:** a device that already holds the item has to process what happens to it.

**Tests:** `compliance/reach.test.ts › delivers source-excluded update, metadata, delete and restore carriers with listed false`, `› sends listed on created, state changed and purged frames, live and replayed`.

### `reach/frame-edge-shape`

When a copy stream sends `edge.created`, `edge.updated` or `edge.deleted`, the server MUST send the frame with `event_type`, `edge` and `from_type` and without `listed`, on a live stream and on a replayed one.

**Tests:** `compliance/reach.test.ts › sends edge frames on a copy stream in their ordinary shape, live and replayed`.
