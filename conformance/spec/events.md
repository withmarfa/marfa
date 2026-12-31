# Events

`GET /events` is a server-sent event stream of the writes to items and edges, resumable by cursor, and outbound webhooks deliver those events to a URL, except the writes `items/bulk-fanout` holds back and the items of hidden types a webhook does not ask for (`items/hidden-types-webhooks`). The audit log, which records the writes the events announce, closes the chapter.

Every rule about a stream is about the plain stream unless it says otherwise. The copy stream, `GET /events?edges=all&copy=true`, is `reach/copy-bootstrap` and the rules after it in `reach.md`. What a stream does when the server stops is `instance/stop-ends-streams` and the rules after it. The answer to a viewer past the instance's cap is `errors/stream-capacity`.

## Event types

Every event and stream frame the server sends is a row of the table below, which is written from the server's own event names and so cannot differ from them. An event is also the `event:` of its frame. A row's last column names the statements that hold the event, including any that say when it is not sent, and each of them has a fixture. A write that no row names announces nothing: those the contract states are the writes of `events/settings-silent`, `connectors/agreements-silent-live` and `inbound-webhooks/receipt-no-event`, and a write that changes nothing (`versions/unchanged-silent`).

<!-- event-types-table:start -->

| Event                | Sent to              | When it is sent                                                                                                                                            | Statements                                                                                                                                                                |
| -------------------- | -------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `item.created`       | Streams and webhooks | A write creates an item.                                                                                                                                   | `events/create-announced`                                                                                                                                                 |
| `item.updated`       | Streams and webhooks | A write changes an item.                                                                                                                                   | `events/update-announced`, `events/update-edges-only-announced`, `housekeeping/enrichment-announced`, `types/move-announced`, `items/folder-announced`, `views/announced` |
| `item.trashed`       | Streams and webhooks | An item moves to the bin, or a cascade revokes a `system.*` item.                                                                                          | `items/delete-announced`, `items/trash-cascade-announced`, `events/owner-trash-announced`, `housekeeping/feed-expiry-announced`, `events/cascade-revoke-announced`        |
| `item.restored`      | Streams and webhooks | An item in the bin is restored.                                                                                                                            | `items/restore-announced`, `events/owner-trash-announced`                                                                                                                 |
| `item.purged`        | Streams and webhooks | An item is destroyed.                                                                                                                                      | `items/purge-announced`, `events/owner-trash-announced`, `events/sweep-purge-announced`, `views/delete-announced`                                                         |
| `item.state_changed` | Streams and webhooks | A transition moves the item it names to another state, into and out of the bin included, or a key revokes a folder. A delete and a restore do not send it. | `items/transition-announced`, `events/job-announced`, `items/folder-announced`, `events/delete-no-state-change`, `events/restore-no-state-change`                         |
| `metadata.changed`   | Streams and webhooks | A tag operation commits for an item, whether or not it changes the tags, or an extension namespace is written or deleted.                                  | `items/tag-announced`, `items/extension-announced`                                                                                                                        |
| `rows.changed`       | Streams and webhooks | A batch changes the rows of one table of an item, on a copy stream too.                                                                                    | `tables/rows-event`, `tables/rows-event-copy-sent`                                                                                                                        |
| `edge.created`       | Streams and webhooks | An edge is created.                                                                                                                                        | `edges/create-announced`, `events/edge-bulk-announced`, `events/edge-inline-announced`, `versions/copy-edges-announced`                                                   |
| `edge.updated`       | Streams and webhooks | An edge is written: its properties, or one of its ends moving to another item.                                                                             | `edges/update-announced`, `edges/move-announced`, `events/edge-bulk-announced`                                                                                            |
| `edge.deleted`       | Streams and webhooks | An edge is deleted.                                                                                                                                        | `edges/delete-announced`, `events/edge-inline-announced`, `items/purge-edges`, `events/sweep-purge-edges`                                                                 |
| `attention.raised`   | Streams and webhooks | A check of what needs the owner's attention first finds an entry, or the server first meets a fault.                                                       | `events/attention-raised`, `events/attention-fault-at-once`                                                                                                               |
| `stream_cursor`      | Streams              | First, when the stream read the log as it opened: where the log stood then.                                                                                | None                                                                                                                                                                      |
| `cloud_link.changed` | Streams              | A link to Marfa Cloud starts, links, fails or ends, or the sign-in address it moves changes state.                                                         | `cloud/event`, `cloud/event-reader`                                                                                                                                       |
| `stream_live`        | Streams              | Once the catch-up is over: everything up to its cursor has been sent or withheld, and what follows is live.                                                | None                                                                                                                                                                      |
| `stream_incomplete`  | Streams              | Last, when the stream can no longer deliver what it opened with.                                                                                           | None                                                                                                                                                                      |
| `catchup_too_old`    | Streams              | Last, when the log no longer holds the events after the `Last-Event-ID` the client sent.                                                                   | None                                                                                                                                                                      |
| `cursor_ahead`       | Streams              | Last, when the `Last-Event-ID` the client sent is past the latest event in the log.                                                                        | None                                                                                                                                                                      |
| `reach_changed`      | Streams              | Last on a copy stream, when its reach changes.                                                                                                             | None                                                                                                                                                                      |

<!-- event-types-table:end -->

## Opening a stream

### `events/stream-opens`

When a credential that reads at least one type sends `GET /events`, the server MUST answer `200` with `Content-Type` `text/event-stream`.

**Tests:** `compliance/events-contract.test.ts › opens with a stream_cursor frame naming the log head`.

### `events/stream-unauthenticated`

If `GET /events` carries no credential, or a bearer value no credential holds, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/events-contract.test.ts › answers 401 to a request with no usable credential, ahead of every fault in the request`, `compliance/unauthenticated.test.ts › answers 401 unauthorized on each of them`, `compliance/events-contract.test.ts › refuses a subscription with no credential`.

### `events/stream-reads-no-type`

If a credential whose type map reaches no type sends `GET /events`, then the server MUST answer `403 type_not_permitted`.

**Reason:** a stream such a credential opened would never carry an event.

**Tests:** `compliance/events-contract.test.ts › answers 403 type_not_permitted to a credential that reads no type, ahead of every fault in the request`.

### `events/stream-undeclared-key`

If `GET /events` names a query key the operation does not declare and that does not start with an underscore, then the server MUST answer `400 validation_error` with the key in `details.unknown_parameters`.

**Reason:** a misspelled `type` would otherwise open a stream of every type.

**Tests:** `compliance/events-contract.test.ts › names an undeclared query key ahead of the type, the edges and the cursor`, `compliance/declared-refusals.test.ts › names a misspelled key on the event stream rather than opening it unfiltered`.

### `events/stream-refusal-order`

When one `GET /events` request meets more than one refusal, the server MUST answer the first of these: no usable credential, `401`; a credential whose type map reaches no type, `403`; `X-Marfa-Reach`, `400`; a query key the operation does not declare and that does not start with an underscore, `400`; `type`, `400` or `403`; `edges`, `400`; `Last-Event-ID`, `400`; `X-Marfa-Cursor-Fingerprint`, `400`; a log that went back behind the cursor, `409`; and a viewer past the instance's cap, `503`.

**Reason:** a caller is told of a fault it can fix before it is told to wait.

**Tests:** `compliance/events-contract.test.ts › answers 401 to a request with no usable credential, ahead of every fault in the request`, `› answers 403 type_not_permitted to a credential that reads no type, ahead of every fault in the request`, `› names an undeclared query key ahead of the type, the edges and the cursor`, `› reads the type, then the edges, then the cursor, and names the first fault it meets`, `compliance/stream-capacity.test.ts › answers the fault in a request ahead of 503, so a viewer past the cap learns of a fault it can fix`, `compliance/server-restored-events.test.ts › refuses a cursor fingerprint that is not 32 lowercase hexadecimal characters, or that comes without Last-Event-ID, with 400`.

### `events/writes-while-open`

While an event stream is open, the server MUST accept writes.

**Tests:** `compliance/edge-events.test.ts › accepts writes while an event stream is open`.

## What a stream sends first

A stream opens with `stream_cursor`, replays the events after the cursor a client resumed from, and marks the end of the replay with `stream_live`.

### `events/stream-cursor-first`

When the server opens a stream having read the log's head, the server MUST send `stream_cursor` as the first typed frame, with `event_type` `stream_cursor`.

**Tests:** `compliance/events-contract.test.ts › opens with a stream_cursor frame naming the log head`.

### `events/stream-cursor-no-id`

The server MUST send `stream_cursor` without an `id:` line.

**Reason:** a client that resumes from the last `id:` it received never resumes from a frame that is not an event.

**Tests:** `compliance/events-contract.test.ts › opens with a stream_cursor frame naming the log head`.

### `events/stream-cursor-head`

The server MUST give the `cursor` of `stream_cursor` as the id, in decimal, of the last event the log holds.

**Tests:** `compliance/events-contract.test.ts › opens with a stream_cursor frame naming the log head`.

### `events/stream-cursor-empty-log`

While the log holds no event, the server MUST give the `cursor` of `stream_cursor` as `"0"`.

**Tests:** `sync/stream-contract.test.ts › announces cursor 0 on a log that holds no event`.

### `events/stream-cursor-resumable`

When a client resumes from the `cursor` of `stream_cursor`, the server MUST send every event written after the announcement and none written before it.

**Tests:** `sync/stream-contract.test.ts › announces a cursor a client can resume from`.

### `events/stream-sends-after-cursor`

While a stream stays open after it has sent `stream_cursor`, the server MUST send on it every event written after the head the frame names, within the stream's filter and the caller's reach.

**Reason:** a client that waits for `stream_cursor` before it writes has no other way to know its write will be seen, and a server that read the head before it began to follow the log would drop the first events silently.

**Tests:** `compliance/events-contract.test.ts › sends an event written the moment stream_cursor arrives`.

### `events/stream-live-after-replay`

When a stream has sent the replay, the server MUST send `stream_live` before any frame after it.

**Reason:** `stream_live` is how a client learns it has caught up, and a frame the filter or the credential withheld means the last frame it was sent may be well behind the head.

**Tests:** `sync/stream-contract.test.ts › marks the end of the replay with a cursor a filtered reader can resume from`.

### `events/stream-live-no-id`

The server MUST send `stream_live` without an `id:` line.

**Tests:** `sync/stream-contract.test.ts › marks the end of the replay with a cursor a filtered reader can resume from`.

### `events/stream-live-cursor`

The server MUST give the `cursor` of `stream_live` as a string at or past the head it announced.

**Tests:** `sync/stream-contract.test.ts › marks the end of the replay with a cursor a filtered reader can resume from`.

### `events/stream-live-skips-covered`

When a client resumes from the `cursor` of `stream_live`, the server MUST NOT send it what the replay covered, the events the filter or the credential withheld included.

**Tests:** `sync/stream-contract.test.ts › marks the end of the replay with a cursor a filtered reader can resume from`.

### `events/stream-live-resumes-later`

When a client resumes from the `cursor` of `stream_live`, the server MUST send it every event written after the marker.

**Tests:** `sync/stream-contract.test.ts › marks the end of the replay with a cursor a filtered reader can resume from`.

## Cursors

A cursor is the id of the last event a client applied. A stream resumes after it.

### `events/resume-replays-after`

When `Last-Event-ID` names a cursor whose next event the log still holds, the server MUST replay every retained event after it, and not the event at the cursor.

**Tests:** `sync/replay.test.ts › carries a bulk write, so a catch-up after an import is complete`, `sync/resume.test.ts › a reader that closes at the head and resumes from its last id misses nothing and repeats nothing`, `compliance/catchup-too-old.test.ts › answers 200 and a terminal catchup_too_old frame naming the oldest retained id and the cursor, and delivers a cursor still in the log`.

### `events/cursor-malformed`

If `Last-Event-ID` is not a decimal number written without a sign, spaces, leading zeros or another base, or is larger than `9223372036854775807`, then the server MUST answer `400 validation_error`.

**Reason:** a cursor the log never issued, read as no cursor, would replay nothing and hide the client's mistake.

**Tests:** `compliance/events-contract.test.ts › refuses a cursor that is not a decimal event id`, `› reads an empty Last-Event-ID as no cursor, and refuses one with an embedded space, twenty digits or an exponent`.

### `events/cursor-malformed-path`

If `Last-Event-ID` is refused as malformed, then the server MUST name `Last-Event-ID` in `details.errors[].path`.

**Tests:** `compliance/events-contract.test.ts › refuses a cursor that is not a decimal event id`, `› reads an empty Last-Event-ID as no cursor, and refuses one with an embedded space, twenty digits or an exponent`.

### `events/cursor-empty`

When `Last-Event-ID` is empty, the server MUST treat the request as one with no cursor.

**Reason:** an SSE client that holds no id sends the header empty.

**Tests:** `compliance/events-contract.test.ts › reads an empty Last-Event-ID as no cursor, and refuses one with an embedded space, twenty digits or an exponent`.

### `events/cursor-zero`

When `Last-Event-ID` is `0` and the log's first event is `1`, the server MUST replay from the first event rather than refuse the cursor.

**Reason:** a cursor names the last event applied and not the first one wanted, and `0` is the cursor of every device that hydrated an instance with an empty log.

**Tests:** `compliance/catchup-too-old.test.ts › replays from a cursor of zero when the log begins at one`.

### `events/cursor-ahead`

When `Last-Event-ID` names a cursor past the log's head and the request carries no event fingerprint in `X-Marfa-Cursor-Fingerprint`, the server MUST answer `200` with a terminal `cursor_ahead` frame carrying `requested` and `head`.

**Reason:** a cursor past the head is one the log never issued, which a client holds after the instance is restored behind it, and replaying from it would skip every new event up to its number. The client reads its state again from the API. Once the restored server writes past the cursor, only the cursor's fingerprint tells the client its log went back (`events/resume-fingerprint-other`).

**Tests:** `compliance/events-contract.test.ts › refuses a cursor past the log's head with a terminal cursor_ahead frame`.

### `events/cursor-ahead-cursor-first`

When `Last-Event-ID` names a cursor past the log's head, the server MUST send `stream_cursor` carrying the log's head before it sends `cursor_ahead`, on a copy stream as on any other.

**Reason:** a stream opens the same way whatever it ends with, so a client that reads the first frame for where the log stands finds it there. `reach/resume-ahead` says the same of a copy stream.

**Tests:** `compliance/events-contract.test.ts › refuses a cursor past the log's head with a terminal cursor_ahead frame`, `compliance/reach.test.ts › ends a copy stream resumed past the head with cursor_ahead and no live marker`.

### `events/cursor-ahead-no-id`

The server MUST send `cursor_ahead` without an `id:` line.

**Reason:** a client that does not read the frame, such as a browser `EventSource`, reconnects with the last `id:` it received, and an `id:` on this frame would become the cursor it resumes from.

**Tests:** `compliance/events-contract.test.ts › refuses a cursor past the log's head with a terminal cursor_ahead frame`.

### `events/cursor-ahead-closes`

When the server has sent `cursor_ahead`, the server MUST close the stream.

**Tests:** `compliance/events-contract.test.ts › refuses a cursor past the log's head with a terminal cursor_ahead frame`.

### `events/cursor-ahead-no-live`

When the server ends a stream with `cursor_ahead`, the server MUST NOT send `stream_live`.

**Tests:** `compliance/events-contract.test.ts › refuses a cursor past the log's head with a terminal cursor_ahead frame`.

### `events/catchup-too-old`

If the oldest event the log retains has an id greater than the cursor plus one, then the server MUST answer `200` with a terminal `catchup_too_old` frame carrying `min_retained_id` and `requested`.

**Reason:** the event after the cursor is gone, so a replay would leave a gap the client could not see. The client reads its state again from the API.

**Tests:** `compliance/catchup-too-old.test.ts › answers 200 and a terminal catchup_too_old frame naming the oldest retained id and the cursor, and delivers a cursor still in the log`.

### `events/catchup-too-old-cursor-first`

If the oldest event the log retains has an id greater than the cursor plus one when the stream opens, then the server MUST send `stream_cursor` carrying the log's head before it sends `catchup_too_old`, on a copy stream as on any other.

**Reason:** the same as `events/cursor-ahead-cursor-first`. `reach/resume-too-old` says the same of a copy stream.

**Tests:** `compliance/catchup-too-old.test.ts › answers 200 and a terminal catchup_too_old frame naming the oldest retained id and the cursor, and delivers a cursor still in the log`, `compliance/event-retention.test.ts › ends a copy stream resumed behind the retained log with stream_cursor and then catchup_too_old`.

### `events/catchup-too-old-no-id`

The server MUST send `catchup_too_old` without an `id:` line.

**Reason:** the same as `events/cursor-ahead-no-id`: an `id:` would carry a reconnect past the gap, and the client would never be told to read its state again.

**Tests:** `compliance/catchup-too-old.test.ts › answers 200 and a terminal catchup_too_old frame naming the oldest retained id and the cursor, and delivers a cursor still in the log`.

### `events/catchup-too-old-closes`

When the server has sent `catchup_too_old`, the server MUST close the stream.

**Tests:** `compliance/catchup-too-old.test.ts › answers 200 and a terminal catchup_too_old frame naming the oldest retained id and the cursor, and delivers a cursor still in the log`.

### `events/catchup-too-old-no-live`

When the server ends a stream with `catchup_too_old`, the server MUST NOT send `stream_live`.

**Tests:** `compliance/catchup-too-old.test.ts › answers 200 and a terminal catchup_too_old frame naming the oldest retained id and the cursor, and delivers a cursor still in the log`.

### `events/catchup-boundary`

When the oldest event the log retains has an id exactly one above the cursor, the server MUST replay from that event rather than refuse the cursor.

**Tests:** `compliance/catchup-too-old.test.ts › answers 200 and a terminal catchup_too_old frame naming the oldest retained id and the cursor, and delivers a cursor still in the log`.

### `events/catchup-sweep-overtakes`

If the retention sweep retires the next events of a replay while it reads, then the server MUST end the stream with `catchup_too_old` rather than replay over the gap.

**Tests:** `compliance/stream-prologue-holds.test.ts › ends with catchup_too_old instead of replaying over the gap`.

### `events/retention-prefix`

When the server retires events from the log, the server MUST retire an event only together with every event before it.

**Reason:** a hole in the middle of the log would let a cursor look valid while the events after it were gone.

**Tests:** `compliance/event-retention.test.ts › retires the oldest events together, keeping every event from the oldest one within the window`, `› never leaves a hole: an event past the window that stands above one within it is kept`.

### `events/retention-keeps-newest`

The server MUST NOT retire the newest event the log holds.

**Reason:** the oldest retained id is then always there for a reader to check a cursor against.

**Tests:** `compliance/event-retention.test.ts › keeps the newest event however old it is`.

## Telling one event from another after a restore

A data directory restored from an earlier copy issues again the event ids its copy had not reached. An event's fingerprint tells it from another event the server wrote at the same id, and a client that resumes with its cursor's fingerprint learns that the log went back behind it. `X-Marfa-Cursor-Fingerprint` carries an event fingerprint, or `none` from a client that holds none yet and asks for the markers to carry them.

### `events/fingerprint-frame`

The server MUST carry `event_fingerprint` in the data of every frame that has an `id:` line, as 32 lowercase hexadecimal characters.

**Tests:** `compliance/server-restored-events.test.ts › gives an event written after a restore the id of an event the server lost, with another fingerprint, in its frame and in its delivery`, `› resumes a stream and a copy stream from their cursor and fingerprint after an ordinary restart, and says it compared them`.

### `events/fingerprint-one-per-event`

The server MUST give an event the same `event_fingerprint` on every stream that sends it, live or replayed.

**Reason:** a client compares the fingerprint it kept with its cursor against the one the server gives the event now.

**Tests:** `compliance/server-restored-events.test.ts › resumes a stream and a copy stream from their cursor and fingerprint after an ordinary restart, and says it compared them`.

### `events/fingerprint-after-restore`

When the server writes an event at an id that an event in an earlier copy of its data directory held, the server MUST give it an `event_fingerprint` other than that event's.

**Reason:** a restored server numbers its next events from its copy's head, so a client or a receiver cannot tell the new event from the lost one by its id alone. Nothing the restored server holds tells it which ids an earlier run issued, so the server is not required to keep a later event's id above every id it gave before.

**Tests:** `compliance/server-restored-events.test.ts › gives an event written after a restore the id of an event the server lost, with another fingerprint, in its frame and in its delivery`.

### `events/fingerprint-marker`

When a request carries `X-Marfa-Cursor-Fingerprint`, the server MUST carry `cursor_fingerprint` in `stream_cursor` and in `stream_live`, as the `event_fingerprint` of the event at the marker's `cursor`, or `null` where the log holds no event at it.

**Reason:** a client that resumes from a marker's `cursor` sends this with it.

**Tests:** `compliance/server-restored-events.test.ts › resumes a stream and a copy stream from their cursor and fingerprint after an ordinary restart, and says it compared them`, `› resumes normally from the stream_live marker of a stream the log grew under while it replayed`, `› sends cursor_fingerprint on the markers only to a request that asks with X-Marfa-Cursor-Fingerprint`.

### `events/fingerprint-marker-unasked`

When a request carries no `X-Marfa-Cursor-Fingerprint`, the server MUST NOT carry `cursor_fingerprint` in `stream_cursor` or in `stream_live`.

**Reason:** a device released before the member refuses a copy-stream marker that carries a member it does not know (`reach/marker-body`), and expires its copy.

**Tests:** `compliance/server-restored-events.test.ts › sends cursor_fingerprint on the markers only to a request that asks with X-Marfa-Cursor-Fingerprint`.

### `events/resume-fingerprint-match`

When a client resumes with `Last-Event-ID` and, in `X-Marfa-Cursor-Fingerprint`, the event fingerprint of the event the log holds at that cursor, the server MUST replay after the cursor as it does for `Last-Event-ID` alone.

**Tests:** `compliance/server-restored-events.test.ts › resumes a stream and a copy stream from their cursor and fingerprint after an ordinary restart, and says it compared them`, `› resumes normally from the stream_live marker of a stream the log grew under while it replayed`.

### `events/resume-checked`

When a client resumes with `Last-Event-ID` and an event fingerprint in `X-Marfa-Cursor-Fingerprint` and the log holds an event at that cursor, the server MUST carry `resume_checked` as `true` in `stream_cursor`.

**Reason:** a client that sent a fingerprint and is not told it was compared, such as behind a proxy that drops a header it does not know, cannot trust that its log is intact.

**Tests:** `compliance/server-restored-events.test.ts › resumes a stream and a copy stream from their cursor and fingerprint after an ordinary restart, and says it compared them`, `› resumes normally from the stream_live marker of a stream the log grew under while it replayed`.

### `events/resume-fingerprint-retired`

When a client resumes with `Last-Event-ID` and an event fingerprint in `X-Marfa-Cursor-Fingerprint` and neither the log holds the event at that cursor nor the server its fingerprint (`events/resume-fingerprint-kept`), the server MUST carry `resume_checked` as `false` in `stream_cursor`.

**Reason:** retention took the event, so nothing is left to compare, and the cursor is answered as `Last-Event-ID` alone is, by `events/catchup-too-old` or `events/catchup-boundary`. The answer is the same for the newest event that retention took where the server could not read it, or where an earlier release that keeps no fingerprint took it.

**Tests:** `compliance/server-restored-events.test.ts › compares a resume with the newest event retention took, and nothing with the one before it`.

### `events/resume-fingerprint-kept`

While the newest event retired from the log is one that the server could read, and a release that keeps fingerprints retired it, the server MUST answer a resume at that event with an event fingerprint in `X-Marfa-Cursor-Fingerprint` as it does while the log holds the event (`events/resume-checked`, `events/resume-fingerprint-match`, `events/resume-fingerprint-other`).

**Reason:** the log still holds every event after that one, so a client that took it last has missed nothing (`events/catchup-boundary`) and needs only the proof that the server was not put back to an earlier copy of its data. Without it, the client reads its state again after every long absence.

**Tests:** `compliance/server-restored-events.test.ts › compares a resume with the newest event retention took, and nothing with the one before it`, `› answers 409 log_went_back to a stream resumed after an event the restored server lost, where retention took the event it wrote at that cursor last`.

### `events/resume-fingerprint-none`

When a client resumes with `Last-Event-ID` and `X-Marfa-Cursor-Fingerprint: none`, the server MUST carry `resume_checked` as `false` in `stream_cursor` and answer the cursor as it answers `Last-Event-ID` alone.

**Reason:** `none` names no event, so nothing is compared, and a cursor past the head ends in `cursor_ahead` (`events/cursor-ahead`).

**Tests:** `compliance/server-restored-events.test.ts › sends cursor_fingerprint on the markers only to a request that asks with X-Marfa-Cursor-Fingerprint`.

### `events/resume-checked-absent`

When a stream opens on a request that carries no `X-Marfa-Cursor-Fingerprint`, the server MUST NOT carry `resume_checked` in `stream_cursor`.

**Tests:** `compliance/server-restored-events.test.ts › resumes a stream and a copy stream from their cursor and fingerprint after an ordinary restart, and says it compared them`, `› answers 409 log_went_back to a stream resumed with the cursor and fingerprint of an event the restored server lost, and replays from the cursor alone as before`.

### `events/resume-fingerprint-other`

If a client resumes with `Last-Event-ID` and an event fingerprint in `X-Marfa-Cursor-Fingerprint` and the log holds at that cursor an event with another fingerprint, then the server MUST answer `409 log_went_back`.

**Reason:** the server was put back to an earlier copy of its data and has since written another event at the cursor, so a replay after it would skip what the client holds and the server lost.

**Tests:** `compliance/server-restored-events.test.ts › answers 409 log_went_back to a stream resumed with the cursor and fingerprint of an event the restored server lost, and replays from the cursor alone as before`, `› tells a copy stream resumed under a stale reach that the log went back, once the restored server has written past its cursor`.

### `events/resume-fingerprint-ahead`

If a client resumes with `Last-Event-ID` past the log's head and an event fingerprint in `X-Marfa-Cursor-Fingerprint`, then the server MUST answer `409 log_went_back`.

**Reason:** a client that sends a fingerprint is told of a restore the same way before and after the restored server writes past its cursor.

**Tests:** `compliance/server-restored-events.test.ts › answers 409 log_went_back to a stream resumed with the cursor and fingerprint of an event the restored server lost, and replays from the cursor alone as before`.

### `events/log-went-back-body`

When the server answers `409 log_went_back`, the server MUST carry in `details.head` the id of the last event the log holds, as a decimal string.

**Tests:** `compliance/server-restored-events.test.ts › answers 409 log_went_back to a stream resumed with the cursor and fingerprint of an event the restored server lost, and replays from the cursor alone as before`.

### `events/resume-fingerprint-malformed`

If `X-Marfa-Cursor-Fingerprint` is not one value, either `none` or an event fingerprint of 32 lowercase hexadecimal characters, or is an event fingerprint that comes without a `Last-Event-ID` that names a cursor, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/server-restored-events.test.ts › refuses a cursor fingerprint that is not 32 lowercase hexadecimal characters, or that comes without Last-Event-ID, with 400`.

## Order and exactly once

### `events/ids-ascending`

The server MUST send the event frames of one stream in ascending id order, edge frames among item frames.

**Tests:** `sync/resume.test.ts › a reader that closes at the head and resumes from its last id misses nothing and repeats nothing`, `› a purge's edge.deleted frames carry lower ids than its item.purged frame, live and replayed`.

### `events/purge-edges-before-item`

When a purge announces the edges it took and the item, the server MUST give each `edge.deleted` a lower id than the `item.purged`, on the live stream and on a replay.

**Reason:** a purge announces the item's edges before the item.

**Tests:** `sync/resume.test.ts › a purge's edge.deleted frames carry lower ids than its item.purged frame, live and replayed`.

### `events/resume-exactly-once`

When a client closes a stream and resumes from the last id it received, the server MUST send every event after that id exactly once.

**Tests:** `sync/resume.test.ts › a reader that closes at the head and resumes from its last id misses nothing and repeats nothing`.

### `events/restart-keeps-ids`

When the server restarts, the server MUST keep the id of every event it announced.

**Reason:** a cursor is a sound resume point across a deploy or a crash only if the same event keeps the same id.

**Tests:** `sync/restart-resume.test.ts › keeps the id of every event it announced, and numbers the next write after the last`.

### `events/restart-numbers-after`

When the server restarts, the server MUST give the first write after it an id above the last event announced before it.

**Tests:** `sync/restart-resume.test.ts › keeps the id of every event it announced, and numbers the next write after the last`.

### `events/restart-resume-once`

When a client resumes after a restart from the last id it received before it, the server MUST send each later event exactly once and none at or below that id.

**Tests:** `sync/restart-resume.test.ts › delivers nothing twice to a stream that resumes from the last id it received before the restart`.

### `events/live-no-repeat`

The server MUST NOT send a stream an event at or below an id it has already sent it.

**Reason:** a client keeps the last id it applied as its cursor, so an event sent again at or below it would be applied twice or out of order.

**Tests:** `compliance/stream-prologue-holds.test.ts › sends an event written while the replay waited once, and none at or below an id it has sent`, `› does not send an event a stream opened between the commit and the next write again`.

### `events/unreadable-row-not-replayed`

If a stream reaches an event in the log that the server can no longer read, then the server MUST end the stream with a terminal `catchup_too_old` frame in place of that event and of every event after it.

**Reason:** the event is gone from the stream's point of view, so sending what follows it would leave a gap the client could not see, which is what `events/catchup-too-old` refuses. The log is the only carrier of an event, so the client reads its state again from the API.

**Tests:** `compliance/stream-unreadable-rows.test.ts › ends with catchup_too_old at an event it cannot read, and does not send it`.

### `events/unreadable-row-too-old-fields`

When the server ends a stream with `catchup_too_old` because the stream reached an event it cannot read, the server MUST give `min_retained_id` the id of the oldest event the log holds and `requested` the `Last-Event-ID` the client sent, or the log's head when the stream opened with none.

**Reason:** the fields say what is true of the log and of the request, so a client that reads them is not told that the log lost events it still holds. The event that cannot be read is in the log's retained range, so `min_retained_id` may be at or below `requested` plus one, and the client still reads its state again.

**Tests:** `compliance/stream-unreadable-rows.test.ts › ends with catchup_too_old at an event it cannot read, and does not send it`.

## Filters

### `events/type-subtree`

When `type` names a type, the server MUST send, live and on a replay, only the events whose item is of that type or a subtype of it.

**Tests:** `sync/replay.test.ts › resolves a type filter through the same subtree the live stream does`, `› delivers a subtype's events live to a stream filtered by its parent type, and withholds an unrelated type`.

### `events/type-wildcard`

When `type` is a pattern such as `core.*`, the server MUST send the events of the types it matches that the credential may read and withhold the rest.

**Tests:** `compliance/unreadable-type-filter.test.ts › GET /events streams the readable types a wildcard matches and withholds the rest`.

### `events/type-wildcard-none-read`

When `type` is a pattern that matches no type the credential reads, the server MUST open the stream.

**Reason:** the credential may read nothing under it yet, so the stream is empty and not refused.

**Tests:** `compliance/unreadable-type-filter.test.ts › a wildcard over types the key reads none of is an empty page, not a refusal`.

### `events/type-list-union`

When `type` is a comma-separated list, the server MUST send the events of every entry's type and subtypes and of no other type.

**Tests:** `sync/replay.test.ts › takes a list of types as their union, up to ten entries and not eleven`.

### `events/type-list-within-limit`

When `type` holds at most ten entries, blank entries not counted, the server MUST NOT refuse it for the number of entries.

**Tests:** `sync/replay.test.ts › takes a list of types as their union, up to ten entries and not eleven`.

### `events/type-list-over-limit`

If `type` holds more than ten entries, blank entries not counted, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/events-contract.test.ts › refuses a wildcard type filter, a type outside the grammar, an unknown edges value and more than ten types`, `sync/replay.test.ts › takes a list of types as their union, up to ten entries and not eleven`.

### `events/type-wildcard-refused`

If a `type` entry is `*`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/events-contract.test.ts › refuses a wildcard type filter, a type outside the grammar, an unknown edges value and more than ten types`.

### `events/type-grammar-refused`

If a `type` entry is outside the type identifier grammar, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/events-contract.test.ts › refuses a wildcard type filter, a type outside the grammar, an unknown edges value and more than ten types`.

### `events/type-refusal-path`

If a `type` entry is refused with `400 validation_error`, then the server MUST name `type` in `details.errors[].path`.

**Tests:** `compliance/events-contract.test.ts › reads the type, then the edges, then the cursor, and names the first fault it meets`.

### `events/type-unknown`

If a `type` entry is a concrete identifier no type registers and the credential's type map reads it, then the server MUST answer `400 unknown_type`.

**Tests:** `compliance/events-contract.test.ts › answers 400 unknown_type to a type nothing registers and 403 type_not_permitted to one the key may not read, taking the entries of a list in order`, `compliance/unreadable-type-filter.test.ts › GET /events holds each entry of a list to the rule`.

### `events/type-unreadable`

If a `type` entry is a registered type the credential may not read and reads no subtype of, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/events-contract.test.ts › answers 400 unknown_type to a type nothing registers and 403 type_not_permitted to one the key may not read, taking the entries of a list in order`, `compliance/unreadable-type-filter.test.ts › GET /events holds each entry of a list to the rule`.

### `events/type-entry-order`

When more than one `type` entry is refused, the server MUST answer for the first in the list.

**Tests:** `compliance/events-contract.test.ts › answers 400 unknown_type to a type nothing registers and 403 type_not_permitted to one the key may not read, taking the entries of a list in order`.

### `events/edges-none`

When `edges` is `none`, the server MUST withhold edge events and still send item events.

**Tests:** `compliance/events-contract.test.ts › withholds edge events under edges=none and announces them under edges=all`.

### `events/edges-all`

When `edges` is `all`, the server MUST send edge events the credential may read.

**Tests:** `compliance/events-contract.test.ts › withholds edge events under edges=none and announces them under edges=all`.

### `events/edges-default`

When `GET /events` names no `edges`, the server MUST send edge events the credential may read.

**Tests:** `compliance/edge-events.test.ts › SSE delivers edge.created and edge.deleted`.

### `events/edges-invalid`

If `edges` is neither `all` nor `none`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/events-contract.test.ts › refuses a wildcard type filter, a type outside the grammar, an unknown edges value and more than ten types`.

### `events/edges-ignore-type`

While `type` is set and `edges` is not `none`, the server MUST send every edge event the credential may read, whatever the types of the edge's ends.

**Reason:** `type` selects item frames; an edge is selected by `edges` and by what the credential may read.

**Tests:** `sync/stream-contract.test.ts › delivers edge events to a stream filtered by item type`, `› sends an edge event under a type filter whatever the types of its ends`.

## What an event frame carries

The cascade marks `trashed_by_cascade`, `trashed_with`, `restored_with` and `purged_with` are stated with the operations that set them, `items/cascade-mark` and the rules after it, `items/restored-with` and `items/purge-edges`. The mark `trashed_by_server`, which says whether an item in the bin records no mover, is stated with `items/server-mark` and the rules after it.

### `events/item-events`

The server MUST send an item event as `item.created`, `item.updated`, `item.trashed`, `item.restored`, `item.purged` or `item.state_changed`, with `event_type` naming it and `item` holding the item.

**Tests:** `sync/identity.test.ts › keeps the id a client mints for an item, on the item and on the event`, `sync/post-commit.test.ts › a write that rolls back announces nothing, while one that commits does`, `compliance/cascade-marks.test.ts › marks an item a cascade trashed with the item named, and no item trashed on its own`, `compliance/events-contract.test.ts › announces item.restored when a trashed item comes back`, `› announces item.state_changed on a lifecycle transition`, `sync/deletions.test.ts › announces a purge, so a client offline across it learns the item is gone`, `compliance/events-contract.test.ts › names the event in event_type on an item frame and on an edge frame`.

### `events/item-frame-metadata`

The server MUST carry on every item event `metadata`, holding the item's tags and the extension namespaces the subscriber may read, as the item held them after the write, or before the purge for `item.purged`.

**Reason:** a working copy holds the tags of an item an event brings in from the frame (`device/catch-up-entering-tags`), and reads the item only when the frame carries none (`device/catch-up-entering-read-tags`), so a frame without them leaves an item created with tags in the copy with none.

**Tests:** `compliance/event-frame-metadata.test.ts › carries on every item event the tags and extensions the write left, only the namespaces the subscriber may read, on a live stream`, `› carries the same metadata on an event a stream replays`.

### `events/deleted-trashed-at`

When the server sends `item.trashed`, the server MUST set the `trashed_at` of the frame's `item` to the time the move to the bin recorded on that item, for the item a delete or a transition named and for each item a cascade took with it.

**Reason:** a working copy keeps the frame's item (`device/bin-held-event`), and orders its bin by that item's `trashed_at` (`device/bin-local-order`). A frame still holding the item as it was before the move says `null`, so a copy that heard another client bin an item could not place it in the bin.

**Tests:** `compliance/cascade-marks.test.ts › holds the time the listing answers, for the item named and the item a cascade took, by DELETE and by transition`.

### `events/metadata-event`

When a tag write or an extension write commits, the server MUST send `metadata.changed` carrying `item` and `metadata`, whatever the extension's namespace.

**Tests:** `compliance/events-contract.test.ts › announces metadata.changed on a tag write`, `› announces metadata.changed on an extension write under any namespace`.

### `events/metadata-namespaces`

When the server sends a frame carrying `metadata`, the server MUST include only the extension namespaces the subscriber may read.

**Reason:** `keys-and-oauth/extension-map-only` gates every operation that answers extension data.

**Tests:** `compliance/events-contract.test.ts › carries on a metadata.changed frame only the extension namespaces the subscriber may read`.

### `events/replay-same-frame`

When a stream replays an event, the server MUST give the subscriber the frame the live stream gave that subscriber, the marks it names included.

**Reason:** the log stores each frame once and answers every subscriber from it when it is sent, so a catch-up discloses nothing a live stream would not.

**Tests:** `compliance/cascade-marks.test.ts › names the item trashed only to a key that may read its type, and says a cascade took the item to any key that reads it`, `› names the item restored only to a key that may read its type`.

### `events/edge-events`

The server MUST send an edge event as `edge.created`, `edge.updated` or `edge.deleted`, with `event_type` naming it and `edge` holding the edge.

**Tests:** `compliance/edge-events.test.ts › SSE delivers edge.created and edge.deleted`, `compliance/events-contract.test.ts › announces edge.updated when an edge's properties change`, `› names the event in event_type on an item frame and on an edge frame`.

### `events/edge-from-type`

The server MUST carry on an edge event `from_type`, the type its from item had when the event was published.

**Reason:** `from_type` decides who is told about the event, and a purge takes the source item before the event is read.

**Tests:** `compliance/edge-events.test.ts › carries the from item's type on every edge frame`.

### `events/purged-with-only-purge`

The server MUST NOT carry `purged_with` on an `edge.deleted` for an edge deleted other than by a purge.

**Tests:** `compliance/cascade-marks.test.ts › names the purged item on each edge its purge took, and on no edge deleted by its own door`.

### `events/job-announced`

When a bulk action transitions an item, the server MUST send `item.state_changed` for it, to a live stream and on a replay.

**Tests:** `sync/replay.test.ts › announces what a bulk-action job changes to a live stream and to a replay`, `compliance/events-contract.test.ts › announces a transition as item.state_changed, single or by bulk action, with item.trashed or item.restored when it crosses the bin`.

## Writes and their events

What a refused write leaves is `items/refusal-writes-nothing`.

### `events/commit-announces`

When a write commits, the server MUST send its event to the streams open at the time.

**Tests:** `sync/post-commit.test.ts › a write that rolls back announces nothing, while one that commits does`.

### `events/rollback-silent`

If a write rolls back, then the server MUST NOT send an event for it to any stream.

**Reason:** an event for a write that never happened tells a client about an item that does not exist.

**Tests:** `sync/post-commit.test.ts › a write that rolls back announces nothing, while one that commits does`.

### `events/rollback-not-logged`

If a write rolls back, then the server MUST NOT log an event for it, so a replay from before it carries none.

**Tests:** `sync/post-commit.test.ts › a write that rolls back leaves no event in the log, so a replay from before it carries none`.

### `events/contention-no-event`

If the server refuses a write with `503 write_contention`, then the server MUST NOT send or log an event for it.

**Reason:** a `5xx` tells the caller nothing was written, so it sends the write again, and an event for the refused write would announce a change that then happens twice.

**Tests:** `compliance/write-contention.test.ts › announces nothing and keeps no item for a write it refused with 503, on the stream open at the time and on a replay`.

### `events/committed-not-failed`

If a change has committed, then the server MUST NOT answer it with a `5xx` status.

**Reason:** a `5xx` tells the caller nothing was written, so it sends the change again. No idempotency key catches it, because an operation that takes one releases it on a `5xx`, and `POST /edges/bulk` takes none.

**Tests:** `compliance/write-faults.test.ts › is never answered with a 5xx: a single write whose commit answer is lost answers 201 and is stored once`, `compliance/write-faults.test.ts › is never answered with a 5xx: a page under atomic: false whose commit answer is lost reports its entries created, and answers 200`, `compliance/write-faults.test.ts › is never answered with a 5xx: an edge page under atomic: false whose commit answer is lost reports its entries created`, `compliance/write-faults.test.ts › is never answered with a 5xx: an atomic page whose commit answer is lost answers 200 and is stored once`.

### `events/sweep-purge-announced`

When a retention job purges an item, the server MUST send `item.purged` for it.

**Reason:** the log's retention and the bin's are set independently, and a device resuming from a cursor inside the log's retention would otherwise keep an item the instance has dropped.

**Tests:** `compliance/event-retention.test.ts › announces item.purged for an item the retention job purges`.

### `events/sweep-purge-edges`

When a retention job purges an item, the server MUST send `edge.deleted` for each edge the item had, with `purged_with` naming the item.

**Tests:** `compliance/event-retention.test.ts › announces edge.deleted for each edge of an item the retention job purges, naming the item`.

### `events/keyed-repeat-silent`

When a request repeats under an `Idempotency-Key` the server kept the answer for, the server MUST NOT send a second event for it, on the create, update, edge create and delete operations.

**Tests:** `sync/idempotency.test.ts › announces nothing for a repeated request under a key, on the create, update, edge create and delete doors`.

### `events/create-announced`

When a write creates an item, the server MUST announce `item.created` for it.

**Tests:** `compliance/events-contract.test.ts › announces item.created for an item POST /items or a POST /items/bulk entry creates`.

### `events/update-announced`

When `PATCH /items/{id}`, a `POST /items` that lands on an item by its natural key, a `POST /items/bulk` entry that lands on an item, or a bulk `update_properties`, `update_occurred_at` or `update_tier` action changes an item, the server MUST announce `item.updated` for it.

**Reason:** a write that changes nothing stores nothing and announces nothing (`versions/unchanged-silent`). An edge to an item, which `marfa_bulk_save` can add, is no change to it (`mcp/bulk-reverse-quiet`).

**Tests:** `compliance/events-contract.test.ts › announces item.updated once for each write that changes an item`.

### `events/update-edges-only-announced`

When `PATCH /items/{id}` carries only `edges` that add an edge to the item or remove one it holds, the server MUST announce `item.updated` for the item, carrying the version the item held before the write (`versions/update-edges-only`).

**Reason:** an edges-only write whose edges the item already holds changes nothing, so it announces nothing (`versions/unchanged-silent`).

**Tests:** `compliance/events-contract.test.ts › announces item.updated at the version it held for a PATCH that carries only edges`, `› announces nothing for a PATCH that carries only edges the item already holds`.

### `events/delete-no-state-change`

When `DELETE /items/{id}` or `POST /items/trash` moves an item into the bin, the server MUST NOT announce `item.state_changed` for it.

**Tests:** `compliance/events-contract.test.ts › announces a delete only as item.trashed and a restore only as item.restored`, `compliance/owner-trash.test.ts › announces the owner's trash, restore, purge and emptying of the bin as the item events, and nothing else`.

### `events/restore-no-state-change`

When `POST /items/{id}/restore` brings an item back, the server MUST NOT announce `item.state_changed` for it.

**Tests:** `compliance/events-contract.test.ts › announces a delete only as item.trashed and a restore only as item.restored`, `compliance/owner-trash.test.ts › announces the owner's trash, restore, purge and emptying of the bin as the item events, and nothing else`.

### `events/owner-trash-announced`

When the private local command moves an item to the bin with `DELETE /items/{id}`, restores it with `POST /items/{id}/restore`, or purges it with `POST /items/{id}/purge` or `POST /trash/empty`, the server MUST announce `item.trashed`, `item.restored` or `item.purged` for it.

**Tests:** `compliance/owner-trash.test.ts › announces the owner's trash, restore, purge and emptying of the bin as the item events, and nothing else`.

### `events/cascade-revoke-announced`

When a cascade moves a `system.*` item to `revoked`, the server MUST announce `item.trashed` for it, with `state` `revoked`.

**Tests:** `compliance/cascade-marks.test.ts › marks no item a cascade revokes rather than trashes`.

### `events/edge-bulk-announced`

When a `POST /edges/bulk` entry creates an edge or writes the edge that holds its triple, the server MUST announce `edge.created` or `edge.updated` for it, however little the write changes.

**Tests:** `compliance/events-contract.test.ts › announces each edge a POST /edges/bulk entry creates or writes, however little it changes`.

### `events/edge-inline-announced`

When the `edges` of `POST /items`, `POST /items/bulk` or `PATCH /items/{id}` create or remove an edge, the server MUST announce `edge.created` or `edge.deleted` for it.

**Tests:** `compliance/events-contract.test.ts › announces each edge the edges of an item write create or remove`, `› announces each edge the edges of a POST /items/bulk entry create or remove`.

### `events/settings-silent`

When a write changes a type, an edge type, a source, a key, the instance's configuration or a webhook subscription, or uploads a blob, the server MUST NOT send an event for it.

**Reason:** every event names an item or an edge.

**Tests:** `compliance/events-silent-writes.test.ts › sends nothing for a write to a type, an edge type, a source, a key, the configuration or a webhook, or for a blob upload, and sends the item write after them`.

## Edge events and who is told

An edge event is held to the two permissions `GET /edges/{id}` asks for, `edges/read-id-kind` and `edges/read-id-from`.

### `events/edge-frame-kind`

The server MUST withhold an edge event from a subscriber that may not read the edge's type.

**Tests:** `compliance/edge-events.test.ts › withholds a live edge frame the credential could not read singly`, `› withholds the same frames on a replay from a cursor`.

### `events/edge-frame-from`

The server MUST withhold an edge event from a subscriber that may not read the type the edge's from item had when the event was published.

**Tests:** `compliance/edge-events.test.ts › withholds a live edge frame the credential could not read singly`, `› withholds the same frames on a replay from a cursor`.

### `events/edge-frame-stays-open`

When the server withholds an edge event from a subscriber, the server MUST keep the stream open.

**Tests:** `compliance/edge-events.test.ts › withholds a live edge frame the credential could not read singly`.

### `events/edge-frame-replay`

When a stream replays from a cursor, the server MUST withhold the edge events it withheld on the live stream.

**Tests:** `compliance/edge-events.test.ts › withholds the same frames on a replay from a cursor`.

### `events/edge-frame-published-type`

When a purge has taken an edge's from item, the server MUST withhold the edge's `edge.deleted` from a subscriber that may not read the type the from item had when the event was published.

**Tests:** `compliance/edge-events.test.ts › withholds a purged item's edges from a subscriber that could not read it, live and on a replay`.

## What needs the owner's attention

A check of what needs the owner's attention (`GET /attention`, and the `attention-check` housekeeping job) announces each entry it finds that no earlier check announced, and a fault's entry is announced as the fault happens.

### `events/attention-raised`

When a check of what needs the owner's attention finds an entry with a `kind` and `reference` that the last check did not list, the server MUST announce one `attention.raised` event carrying in `attention` the entry's `kind` and `reference` and a `description` fixed for its kind.

**Reason:** an app follows the instance's health from the stream or a webhook rather than reading the list again and again.

**Tests:** `compliance/attention-events.test.ts › sends a new attention entry once on the stream of a credential holding instance.read, and to no other`, `› announces an entry from the attention-check job when nobody reads the list`.

### `events/attention-no-detail`

The server MUST NOT put an entry's `title`, or the `description` `GET /attention` gives it, in an `attention.raised` event.

**Reason:** a description can name a file path or an error from a store or a job, and a webhook sends the event to an address outside the instance, so the event names the entry and `GET /attention` gives the rest.

**Tests:** `compliance/attention-events.test.ts › sends an entry's kind, reference and a fixed description, never the path the list names`.

### `events/attention-once`

While an entry stays in what needs the owner's attention, the server MUST NOT announce it again at a later check.

**Reason:** the event says an entry appeared, so one that stays is told once, and one that goes away and comes back is told again.

**Tests:** `compliance/attention-events.test.ts › sends a new attention entry once on the stream of a credential holding instance.read, and to no other`.

### `events/attention-newest-check`

If a check of what needs the owner's attention comes to record what it found after a check that began later has finished looking, then the server MUST NOT announce any entry from the earlier check.

**Reason:** the later check saw a newer state, so an entry it no longer found is not announced from an older look.

**Tests:** `compliance/attention-events.test.ts › announces nothing from a check older than one that has since looked`.

### `events/attention-covered-job`

While the health check of what needs the owner's attention cannot answer, the server MUST NOT announce an entry of kind `job` for the `backup` or `blob-replicate` job.

**Reason:** once the health check answers, a backup entry tells those jobs' failures, so one fault is announced once.

**Tests:** `compliance/attention-events.test.ts › announces no failed backup job while the health check cannot answer`.

### `events/attention-reader`

The server MUST send an `attention.raised` event only to a stream or a webhook whose credential holds `instance.read`.

**Tests:** `compliance/attention-events.test.ts › sends a new attention entry once on the stream of a credential holding instance.read, and to no other`.

### `events/attention-unfiltered`

The server MUST NOT send an `attention.raised` event on a stream that names a `type` or is a copy stream.

**Reason:** the entry is about the instance, not an item of any type, and a device's copy stream carries only what its working copy holds.

**Tests:** `compliance/attention-events.test.ts › sends no attention entry on a stream that names a type`.

### `events/attention-webhook`

When a webhook subscribed to `attention.raised`, whose maker holds `instance.read`, is active as an entry is announced, the server MUST deliver the event to it, whatever its `type_filter`.

**Tests:** `compliance/attention-events.test.ts › delivers a new attention entry to a webhook subscribed to attention.raised`.

### `events/attention-fault-at-once`

When the server reports an unhandled fault and lists a new entry of kind `fault` for it (`instance/attention-fault`), the server MUST announce the entry's `attention.raised` without waiting for a check of what needs the owner's attention.

**Reason:** a fault is met as it happens, and an owner who follows `attention.raised` hears of it then.

**Tests:** `compliance/attention-faults.test.ts › lists a fault once for where it happened, with a fixed description, counting each time it happens`.

### `events/attention-connector-report`

Where exception reports are on (`instance/telemetry-exception-report`), when the server announces a new entry of kind `connector` for a connector whose last run failed, the server MUST send one exception report of type `ConnectorRunFailed` with the value `A connector reported that its last run failed.`

**Reason:** a connector that cannot report to Marfa's owner as it fails still shows in error tracking, with nothing that names it or its data.

**Tests:** `compliance/connector-fault-reports.test.ts › sends one ConnectorRunFailed report for a connector's failed run, naming nothing of it, and none for problems or silence`.

### `events/attention-connector-report-bare`

The server MUST NOT carry a connector's id, name or error, a request id or a path in a `ConnectorRunFailed` exception report.

**Tests:** `compliance/connector-fault-reports.test.ts › sends one ConnectorRunFailed report for a connector's failed run, naming nothing of it, and none for problems or silence`.

### `events/attention-connector-report-quiet`

The server MUST NOT send a `ConnectorRunFailed` exception report for an entry of kind `connector` whose connector reports problems or has gone quiet but whose last run did not fail.

**Tests:** `compliance/connector-fault-reports.test.ts › sends one ConnectorRunFailed report for a connector's failed run, naming nothing of it, and none for problems or silence`.

## A new entry while the database fails

When the write that announces a new entry in what needs the owner's attention fails in the database, the server sends the entry's `attention.raised` from memory, straight to the webhooks that may hear it. This covers a fault's entry and every entry a check finds, such as the health entry for a full volume. The event is in no log, so it carries no `event_id`, an open stream does not receive it and `Last-Event-ID` cannot replay it. The delivery is not recorded, so no delivery list shows it and nothing redelivers it. The subscriptions the server sends to are the ones its last committed state gave, so a server that starts while its database cannot be read has none. An entry no webhook could hear, or one past too many waiting, waits for the log. The `attention-check` housekeeping job still runs while every write fails, without a record of the run, so it finds a new entry that no fault or read of `GET /attention` has. While reads fail too, the server cannot tell which entries are new, so only a fault's entry goes from memory, and `GET /attention` answers only through the private local listener, since a credential cannot be read.

### `events/attention-memory`

When the write that announces a new entry in what needs the owner's attention fails because the database refuses it or fails its commit, the server MUST deliver the entry's `attention.raised` to each active webhook subscribed to it whose maker holds `webhooks.manage` and `instance.read`.

**Reason:** the database failing is the fault an owner most needs to hear of, and a connector reading Marfa cannot tell them, so only the server can. A full volume and a disk that fails both fail a write at its commit.

**Tests:** `compliance/attention-faults.test.ts › sends a fault from memory while writes fail, signed, to each webhook that may read it and no other, and not again once writes land`, `› sends a fault from memory when the commit of its announcement fails, and not again once writes land`, `› sends the health entry from memory while the database volume is full, and lists no fault for the refused write`.

### `events/attention-check-unclaimed`

While every write fails for a reason other than a restore holding writes, the server MUST run the `attention-check` housekeeping job each time its interval passes, without recording the run, including after a run whose record could not be written.

**Reason:** the server records that a job has started before it runs it, and that record is a write. A job that waited for it would not run on a full volume, which is when an owner most needs to hear of it. The job only reads, and its announcement already handles a failed write (`events/attention-memory`).

**Tests:** `compliance/attention-faults.test.ts › sends the health entry the attention check finds from memory while every write fails, with nobody reading the list`.

### `events/attention-memory-reader`

The server MUST send an `attention.raised` from memory only to a subscription that, in the last state the server committed, is active and subscribed to `attention.raised`, and whose maker stands with `webhooks.manage` and `instance.read` and, where its key expires, has not expired at the attempt.

**Reason:** a delivery from memory decides who may hear it by the rules a delivery from the log follows (`events/attention-reader`). A revocation the database could not commit is unknown to the server, which then sends at most one notice, naming no data, to its maker.

**Tests:** `compliance/attention-faults.test.ts › sends a fault from memory while writes fail, signed, to each webhook that may read it and no other, and not again once writes land`.

### `events/attention-memory-private`

Where the instance does not allow private addresses, the server MUST NOT send an `attention.raised` from memory to a receiver whose address, at the attempt, is not public.

**Tests:** `compliance/attention-faults.test.ts › sends nothing from memory to a receiver whose address is not public`.

### `events/attention-memory-body`

When the server sends an `attention.raised` from memory, the server MUST sign it as `events/delivery-signature` says and carry in its body `event_type`, `attention`, `delivery_id` and `delivered_at`, with no `event_id` and no `event_fingerprint`.

**Reason:** no log holds the event, so it has no id there, and no fingerprint to tell it from another event at an id.

**Tests:** `compliance/attention-faults.test.ts › sends a fault from memory while writes fail, signed, to each webhook that may read it and no other, and not again once writes land`.

### `events/attention-memory-secret`

When the server sends an `attention.raised` from memory, the server MUST sign each request with the secret its list of subscriptions holds once its connection to the receiver is ready.

**Reason:** the list follows the last state the server committed, and a send first waits briefly for it to follow a commit already made. Once the connection is ready, the server reads the list again and hands the request to the connection with no wait between the two. If the list then holds a different secret than the one that signed the request, the server sends nothing and signs again at once, up to four times in a row, without using one of the delivery's four attempts. A fifth replacement in a row ends that attempt. A replacement the list reads after that check does not change or recall the request. Until the list reads a replacement, a request can still go out under the old secret.

**Tests:** `compliance/attention-faults.test.ts › signs a fault sent from memory with the secret a replacement committed before the writes failed`.

### `events/attention-memory-unlisted`

The server MUST NOT list a delivery it sent from memory in `GET /webhooks/{id}/deliveries`.

**Tests:** `compliance/attention-faults.test.ts › sends a fault from memory while writes fail, signed, to each webhook that may read it and no other, and not again once writes land`.

### `events/attention-memory-once`

While the server has not restarted since it sent an entry's `attention.raised` from memory, when writes land again and the failed write that announces the entry did not commit, the server MUST NOT announce that entry again while it is listed.

**Reason:** the owner was told once, and a second delivery would read as a second fault. What the server sent from memory is not kept across a restart, so after each restart the entry can be sent once more: from the log if writes land, or from memory if they still fail. The notice names no data, so one more is accepted over a record that a failing database cannot keep.

**Tests:** `compliance/attention-faults.test.ts › sends a fault from memory while writes fail, signed, to each webhook that may read it and no other, and not again once writes land`, `› sends a fault from memory when the commit of its announcement fails, and not again once writes land`, `› sends the health entry from memory while the database volume is full, and lists no fault for the refused write`.

### `events/attention-memory-landed`

If the commit of the write that announces a new entry fails but lands, then the server MUST NOT deliver that entry's `attention.raised` to a webhook more than twice, once from memory and once from the log.

**Reason:** the server cannot tell at the time whether a failed commit landed, and the notice names no data, so one repeated notice is accepted over silence.

**Tests:** `compliance/attention-faults.test.ts › sends a fault from memory and once more from the log when the commit of its announcement fails but lands`.

### `events/attention-memory-logged`

When the server has finished sending an entry's `attention.raised` from memory, the server MUST write a log line with the message `An attention entry was sent from memory`, the entry's `reference`, and the counts `delivered` and `undelivered` of the subscriptions it tried.

**Reason:** nothing records a delivery from memory, so the log is where an operator sees whether the notice left.

**Tests:** `compliance/attention-faults.test.ts › sends a fault from memory while writes fail, signed, to each webhook that may read it and no other, and not again once writes land`, `› sends nothing from memory to a receiver whose address is not public`.

## A stream and the source filter

The source filter is `enforcement.source_filter` as it holds for the stream's credential: its own override's if the override names one, and else the instance's (`types/source-filter`). A copy stream is held to `reach/frame-excluded` instead.

### `events/source-filter-item`

Where the source filter names an item's type or a type above it and does not name the item's source, the server MUST withhold the item's events from a stream that is not a copy stream, live and on a replay from a cursor.

**Reason:** a stream frame carries the whole item, so a stream that sent it would hand over an item every listing leaves out.

**Tests:** `compliance/stream-source-filter.test.ts › leaves out of a live stream the items and edges whose from item the filter hides, and nothing else`, `› leaves the same frames out of a replay from a cursor`.

### `events/source-filter-edge`

Where the source filter applies to a stream that is not a copy stream, the server MUST withhold an edge event from it, live and on a replay from a cursor, when the filter leaves out the from item the event carried when it was published, and not when it leaves out only the edge's to item.

**Reason:** an edge listing decides an edge by its from item (`edges/read-source-filter`), and a stream frame is the same disclosure.

**Tests:** `compliance/stream-source-filter.test.ts › leaves out of a live stream the items and edges whose from item the filter hides, and nothing else`, `› leaves the same frames out of a replay from a cursor`.

### `events/source-filter-current`

When the source filter that holds for an open stream's credential changes, the server MUST judge each frame it sends after the change by the filter as changed.

**Tests:** `compliance/stream-source-filter.test.ts › narrows an open stream when the key's own source filter changes`.

### `events/source-filter-copy`

Where the source filter leaves out an item the credential may read, the server MUST still send the item's events on a copy stream, with `listed` `false`.

**Reason:** `reach/frame-excluded` holds the copy stream to every item a device may hold.

**Tests:** `compliance/stream-source-filter.test.ts › still sends an item the filter hides on a copy stream, with listed false`.

## A stream and its credential

### `events/page-judged`

The server MUST judge each frame of a stream by the stream's credential as it stands when the page of the log that holds the frame is read.

**Reason:** authority can widen or narrow while a stream waits, and the credential that reads a page is the one that decides whether its frames are sent. A frame withheld stays withheld, and `stream_live` covers it.

**Tests:** `compliance/stream-prologue-holds.test.ts › sends a frame the credential has come to read by the time its page is read`, `› withholds a frame the credential has come to lose by the time its page is read, and covers it with stream_live`, `› withholds a frame the credential never read, and sends the key's readable frames after it`.

### `events/credential-narrowed`

When `PATCH /keys/{id}` narrows a key that holds a stream open, the server MUST withhold from the stream the events of a type the key may no longer read.

**Tests:** `compliance/stream-credential.test.ts › stops delivering a type the key is narrowed away from`.

### `events/credential-revoked`

When a key that holds a stream open is revoked, the server MUST end the stream with a terminal `stream_incomplete` frame whose `reason` is `credential_ended`.

**Tests:** `compliance/stream-credential.test.ts › ends with credential_ended when the key is revoked, and sends nothing after`, `compliance/stream-bytes.test.ts › leave a stream that waits its :ping comments, and end it when its key is revoked`.

### `events/credential-grant-revoked`

When the grant of an app whose access token holds a stream open is revoked, the server MUST end the stream with a terminal `stream_incomplete` frame whose `reason` is `credential_ended`.

**Tests:** `compliance/stream-credential.test.ts › ends a stream with credential_ended when its app's grant is revoked`.

### `events/credential-token-revoked`

When the access token that holds a stream open is revoked, the server MUST end the stream with a terminal `stream_incomplete` frame whose `reason` is `credential_ended`.

**Tests:** `compliance/stream-credential.test.ts › ends a stream with credential_ended when its access token is revoked`.

### `events/credential-heartbeat`

If a stream's credential no longer stands, then the server MUST end the stream with `credential_ended` within 30 seconds, whether or not any frame is published.

**Reason:** the credential is read again at each heartbeat as well as before each batch, so a quiet stream does not outlive its credential.

**Tests:** `compliance/stream-credential.test.ts › ends a quiet stream with credential_ended within 30 seconds of its key's revocation`.

### `events/heartbeat`

While a stream is open and holds no frame its reader has not taken, the server MUST send a `:ping` comment line every 30 seconds.

**Reason:** a proxy that closes an idle connection sees traffic, and a client that hears nothing for longer knows the connection is gone.

**Tests:** `compliance/stream-credential.test.ts › sends a :ping comment on a quiet stream every 30 seconds`, `compliance/stream-bytes.test.ts › leave a stream that waits its :ping comments, and end it when its key is revoked`.

### `events/credential-nothing-after`

When a key that holds a stream open is revoked, the server MUST NOT send the stream an event written after the revocation.

**Tests:** `compliance/stream-credential.test.ts › ends with credential_ended when the key is revoked, and sends nothing after`.

### `events/credential-expired`

When a key that holds a stream open passes its `expires_at`, the server MUST end the stream with a terminal `stream_incomplete` frame whose `reason` is `credential_ended`.

**Tests:** `compliance/stream-credential.test.ts › ends a stream with credential_ended once its key expires`.

### `events/credential-token-expired`

When the sign-in token that holds a stream open passes its expiry, the server MUST end the stream with a terminal `stream_incomplete` frame whose `reason` is `credential_ended`.

**Tests:** `compliance/stream-credential.test.ts › ends a stream with credential_ended once its access token expires`.

### `events/credential-reconnect`

If a client opens `GET /events` with a key that has been revoked, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/stream-credential.test.ts › names the last event it sent in the cursor of credential_ended, and refuses a reconnect with the revoked key 401`.

## A reader that takes nothing

### `events/reader-stalled`

If a stream's reader takes nothing for a ping interval, 30 seconds, while the server holds a frame for it, then the server MUST close the stream.

**Reason:** a stalled reader would otherwise hold the server's connection and the stream's task without end. The server keeps no copy of what the reader did not take, so the reader reconnects from the last id it took and the log serves the rest. A reader takes bytes when its own system does, as `instance/unread-response-ends` says.

**Tests:** `compliance/stream-stalled-reader.test.ts › is closed once it has taken nothing for a ping interval, and resumes from the last id it took`.

## Large events a reader has yet to take

### `events/large-event-waits`

If an event of more than 65536 bytes would take the events that the server holds for the streams of one credential past 67108864 bytes together, then the server MUST hold it back until enough of them are read or their streams end, and then send it.

**Reason:** the server holds an event for each stream until its reader has taken it, so what the streams of one credential hold is bounded together. A client that reads as it goes gets the event a moment later, whatever the number of its streams.

**Tests:** `compliance/stream-bytes.test.ts › have a large one wait past 64 MiB until others are read, and then reach the stream whole and in order, while everything else is answered`, `› all reach 40 streams that read, whatever they come to together`.

### `events/large-event-order`

When a stream has waited under `events/large-event-waits`, the server MUST send it every event after the last one it sent that the stream selects, each once and in ascending order of `id`.

**Tests:** `compliance/stream-bytes.test.ts › have a large one wait past 64 MiB until others are read, and then reach the stream whole and in order, while everything else is answered`.

### `events/large-event-alone`

While a stream waits under `events/large-event-waits`, the server MUST answer every other request of its credential, send the credential's other streams their events of 65536 bytes or fewer, and send another credential's streams all of theirs, without a wait.

**Tests:** `compliance/stream-bytes.test.ts › have a large one wait past 64 MiB until others are read, and then reach the stream whole and in order, while everything else is answered`.

### `events/large-event-returned`

When a stream ends, the server MUST stop counting what it held for the stream's reader toward its credential's 67108864 bytes.

**Reason:** a reader that takes nothing is ended under `events/reader-stalled`, so it holds the room of the credential's other streams no longer than that.

**Tests:** `compliance/stream-bytes.test.ts › make room for one that waits once a stream that takes nothing is ended`.

## How a stream ends

`stream_incomplete` ends a stream that can no longer deliver what it opened with. Everything after the event it names is still in the log, so the recovery is to reconnect from its `cursor`. `credential_ended` is `events/credential-revoked`, `read_failed` is `events/read-failed` and `server_stopping` is `instance/stop-stream-reason`.

### `events/incomplete-cursor`

When the server ends a stream with `stream_incomplete`, the server MUST give `cursor` as the id of the last event the stream sent, or `null` when it sent none.

**Tests:** `compliance/stream-credential.test.ts › names the last event it sent in the cursor of credential_ended, and refuses a reconnect with the revoked key 401`, `compliance/stream-shutdown.test.ts › names the last event the stream sent as the cursor of its closing frame`.

### `events/incomplete-no-id`

The server MUST send `stream_incomplete` without an `id:` line.

**Reason:** the same as `events/cursor-ahead-no-id`: an `id:` would become the cursor a reconnect resumes from.

**Tests:** `compliance/stream-credential.test.ts › ends with credential_ended when the key is revoked, and sends nothing after`, `compliance/stream-shutdown.test.ts › ends the stream with stream_incomplete and server_stopping, closes it, and stops within ten seconds`.

### `events/incomplete-closes`

When the server has sent `stream_incomplete`, the server MUST close the stream.

**Tests:** `compliance/stream-credential.test.ts › ends with credential_ended when the key is revoked, and sends nothing after`, `compliance/stream-shutdown.test.ts › ends the stream with stream_incomplete and server_stopping, closes it, and stops within ten seconds`.

### `events/read-failed`

If the server's read of the log fails when a stream opens or while it replays, or the read of the stream's credential before a page of the log or at a heartbeat fails, then the server MUST end the stream with a terminal `stream_incomplete` frame whose `reason` is `read_failed`.

**Reason:** a stream that cannot read the log or its credential can no longer say what it has not sent, so it ends and the client reconnects from its `cursor`.

**Tests:** `compliance/stream-opening-faults.test.ts › ends with read_failed when the read of the head fails as it opens`, `› ends with read_failed and a null cursor when the first replay page fails`, `› ends with read_failed when the read of its credential before a page of the replay fails`, `› ends with read_failed when the read of its credential before a batch fails`, `› ends with read_failed when the read of its credential at a heartbeat fails`, `compliance/stream-copy-opening-faults.test.ts › ends a copy stream with stream_incomplete, and sends neither stream_cursor nor stream_live, when the read of the head fails`, `› ends a copy stream's replay with read_failed when a read of the log fails`, `› ends a copy stream's replay with read_failed when its credential cannot be read`, `› ends a copy stream with read_failed when the read of its credential before a batch fails`.

## Registering a subscription

An outbound webhook is a subscription: a `url`, the `events` it wants and, optionally, a `type_filter`. The events a subscription may name are `item.created`, `item.updated`, `item.trashed`, `item.restored`, `item.purged`, `item.state_changed`, `metadata.changed`, `rows.changed`, `edge.created`, `edge.updated`, `edge.deleted` and `attention.raised`, which only a subscription whose credential holds `instance.read` receives (`events/attention-webhook`).

### `events/webhook-create`

When a credential holding `webhooks.manage` sends `POST /webhooks` with a `url` and `events` from the vocabulary, the server MUST answer `201` with the subscription, `active` true.

**Tests:** `compliance/webhooks.test.ts › registers a subscription and returns the secret once`.

### `events/webhook-secret-shown`

When the server answers `POST /webhooks` with `201`, the server MUST carry the subscription's `secret` in plaintext.

**Tests:** `compliance/webhooks.test.ts › registers a subscription and returns the secret once`.

### `events/webhook-secret-redacted`

When the server answers a read or an update of a subscription, the server MUST redact its `secret` to `****` followed by its last four characters.

**Reason:** the plaintext is shown once, in the answer to the create or replacement that set it.

**Tests:** `compliance/webhooks.test.ts › registers a subscription and returns the secret once`, `compliance/webhook-delivery.test.ts › shows subscription configuration with maker identity on reads`.

### `events/webhook-secret-generated`

When `POST /webhooks` names no `secret`, the server MUST generate one of 64 hexadecimal characters.

**Tests:** `compliance/webhooks.test.ts › registers a subscription and returns the secret once`.

### `events/webhook-secret-supplied`

When `POST /webhooks` names a `secret` of at least 32 characters, the server MUST answer it whole on creation.

**Tests:** `compliance/webhook-delivery.test.ts › signs deliveries under a secret the caller supplied, returned whole on creation, at the time of the attempt`, `compliance/webhooks.test.ts › refuses a secret shorter than 32 characters, the empty one included`.

### `events/webhook-secret-short`

If `POST /webhooks` names a `secret` shorter than 32 characters, the empty string included, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhooks.test.ts › refuses a secret shorter than 32 characters, the empty one included`.

### `events/webhook-shape`

The server MUST answer a subscription with the members `id`, `url`, `events`, `type_filter`, `secret`, `active`, `version`, `created_at` and `updated_at`, adding `maker` only on list and get responses.

**Reason:** the subscription's position in the event log and its birth are not part of what an owner sees.

**Tests:** `compliance/webhook-delivery.test.ts › shows subscription configuration with maker identity on reads`.

### `events/webhook-list`

When a credential holding `webhooks.manage` and not `keys.manage` sends `GET /webhooks`, the server MUST answer the subscriptions the requesting key registered, or for a signed-in app those any token of its grant registered, with `next_cursor` `null`.

**Tests:** `compliance/webhooks.test.ts › answers a subscription another credential registered as an unknown id on every door`, `compliance/webhook-delivery.test.ts › shows subscription configuration with maker identity on reads`, `compliance/webhooks-owner-reach.test.ts › keeps a webhooks.manage key to its own subscriptions, answering 404 on another's`.

### `events/webhook-owner-list`

When a credential holding both `webhooks.manage` and `keys.manage` sends `GET /webhooks`, the server MUST answer every subscription, whichever key or app registered it, with `next_cursor` `null`.

**Reason:** `keys.manage` reaches every key, and a subscription sends events out under the credential that registered it, so the owner sees every subscription and who made it, including one whose maker was revoked or has expired.

**Tests:** `compliance/webhooks-owner-reach.test.ts › lists and gets another key's and an app's subscriptions with their maker`, `› reaches every maker from an app that holds keys.manage and webhooks.manage`, `cli/instance.test.ts › lists another key's webhooks with their maker and removes them, from an owner's key and through the private socket`.

### `events/webhook-owner-read`

When a credential holding both `webhooks.manage` and `keys.manage` sends `GET /webhooks/{id}` or `GET /webhooks/{id}/deliveries` for a subscription another key or app registered, the server MUST answer it as it answers the subscription's maker.

**Reason:** the delivery log response carries status, event type, the receiver's status code and a fixed error message, but omits the stored event payload, type and source. It exposes no content guarded by the maker's reach.

**Tests:** `compliance/webhooks-owner-reach.test.ts › lists and gets another key's and an app's subscriptions with their maker`.

### `events/webhook-owner-delete`

When a credential holding both `webhooks.manage` and `keys.manage` sends `DELETE /webhooks/{id}` for a subscription another key or app registered, the server MUST remove it, whether or not its maker is revoked, has expired or still holds `webhooks.manage`.

**Reason:** a revoked or expired key keeps no claim on its subscriptions, and a move of a type a subscription names is refused to every credential but its maker until the subscription goes (`types/move-settings-authority`).

**Tests:** `compliance/webhooks-owner-reach.test.ts › deletes another key's subscription, and the key's own list no longer holds it`, `› deletes an app's subscription`, `› reaches every maker from an app that holds keys.manage and webhooks.manage`, `› deletes a revoked key's subscription, after which a type move it blocked goes through`, `› deletes an expired key's subscription`, `cli/instance.test.ts › lists another key's webhooks with their maker and removes them, from an owner's key and through the private socket`.

### `events/webhook-owner-no-change`

If a credential holding both `webhooks.manage` and `keys.manage` sends `PATCH /webhooks/{id}`, `POST /webhooks/{id}/secret` or a redelivery for a subscription another key or app registered, then the server MUST answer `403 forbidden`.

**Reason:** a change or a redelivery sends events to an address under the maker's credential, and a receiver that checks signatures refuses deliveries until its maker gives it the new secret, so only the maker makes one. The owner ends a subscription instead of changing it.

**Tests:** `compliance/webhooks-owner-reach.test.ts › is refused an update and a redelivery of another maker's subscription with 403 forbidden, leaving it as it was`, `compliance/webhook-secret.test.ts › lets only the subscription's maker replace its secret`.

### `events/webhook-direct-read`

When private local authority sends `GET /webhooks`, `GET /webhooks/{id}` or `GET /webhooks/{id}/deliveries`, the server MUST admit reads across every maker without creating a credential.

**Tests:** `compliance/webhooks-owner.test.ts › reads every maker through local authority while ordinary keys stay isolated`.

### `events/webhook-not-a-session`

If the owner's browser session sends a request to any `/webhooks` door, then the server MUST answer `401 unauthorized`.

**Reason:** a subscription belongs to the key or app that registered it, and a browser's session is neither. Its sign-in proves the owner is present now, which says nothing about whether the maker may still read what a redelivery would send. The private local socket keeps the owner's direct reads, redelivery and removal, and a key the owner approves with `keys.manage` reads and removes every subscription.

**Tests:** `compliance/webhooks-owner.test.ts › refuses an owner's browser session on every webhook door with 401`.

### `events/webhook-maker`

When the server lists or gets a subscription, the server MUST include its maker's `kind` (`key` or `app`), `id` (key ID or OAuth client ID) and current `name`, with `null` for a name no longer available.

**Tests:** `compliance/webhooks-owner.test.ts › reads every maker through local authority while ordinary keys stay isolated`.

### `events/webhook-direct-retry`

When private local authority requests redelivery, the server MUST apply the same live subscription, maker and retention checks as a request by the subscription's maker.

**Reason:** local authority can request another attempt, but cannot restore the maker's revoked access or send content the maker can no longer read.

**Tests:** `compliance/webhooks-owner.test.ts › retries a failed delivery through local authority without exposing its frame`.

### `events/webhook-direct-mutations`

When private local authority sends a subscription create, update or secret replacement, the server MUST refuse it with `401 unauthorized`.

**Reason:** a subscription sends events under the credential that registered it, and local authority is no credential.

**Tests:** `compliance/webhooks-owner.test.ts › reads every maker through local authority while ordinary keys stay isolated`, `compliance/webhooks-owner-reach.test.ts › deletes any maker's subscription through local authority, and still refuses a create and an update`, `compliance/webhook-secret.test.ts › lets only the subscription's maker replace its secret`.

### `events/webhook-direct-delete`

When private local authority sends `DELETE /webhooks/{id}`, the server MUST remove the subscription, whichever key or app registered it.

**Tests:** `compliance/webhooks-owner-reach.test.ts › deletes any maker's subscription through local authority, and still refuses a create and an update`, `cli/instance.test.ts › lists another key's webhooks with their maker and removes them, from an owner's key and through the private socket`.

### `events/webhook-update`

When `PATCH /webhooks/{id}` names `url`, `events`, `type_filter` or `active`, the server MUST change each in place, so that the next read answers it.

**Tests:** `compliance/webhooks.test.ts › updates the url, events, type filter and active flag in place`.

### `events/webhook-version-start`

When the server creates a subscription, the server MUST answer it at `version` 1.

**Tests:** `compliance/webhook-delivery.test.ts › starts a subscription at version 1, advances it only with a change to url, events, type_filter or active, and not with a delivery outcome`.

### `events/webhook-version-advance`

When a write changes a subscription's `url`, `events`, `type_filter`, `active` or `secret`, the server MUST advance its `version` by 1, once however many of them the write changes.

**Reason:** the version stands for what an owner configures, so an app that read it can tell that another app changed the subscription since. A type move that rewrites a `type_filter` is such a write.

**Tests:** `compliance/webhook-delivery.test.ts › starts a subscription at version 1, advances it only with a change to url, events, type_filter or active, and not with a delivery outcome`, `compliance/type-move.test.ts › rewrites the folders, views and webhooks that name the type once every item has moved`, `compliance/webhook-secret.test.ts › advances the version, refuses a stale one with 409 version_conflict and takes one that names none`.

### `events/webhook-version-steady`

If a write to a subscription changes none of its `url`, `events`, `type_filter`, `active` and `secret`, then the server MUST leave its `version` and `updated_at` as they were.

**Tests:** `compliance/webhook-delivery.test.ts › starts a subscription at version 1, advances it only with a change to url, events, type_filter or active, and not with a delivery outcome`, `compliance/webhook-secret.test.ts › advances the version, refuses a stale one with 409 version_conflict and takes one that names none`.

### `events/webhook-version-delivery`

When the server records the outcome of a delivery, the server MUST leave its subscription's `version` as it was.

**Reason:** a subscription that is busy sending, or failing, would otherwise change its version by itself, and an app holding what it read would be refused for a change nobody made.

**Tests:** `compliance/webhook-delivery.test.ts › starts a subscription at version 1, advances it only with a change to url, events, type_filter or active, and not with a delivery outcome`.

### `events/webhook-version-conflict`

If `PATCH /webhooks/{id}` or `POST /webhooks/{id}/secret` names a `version` other than the subscription's current one, then the server MUST answer `409 version_conflict` with `details.version` the current version.

**Reason:** the app that sent it read the subscription before another write changed it, and applying its change would overwrite that write unseen. The app reads the subscription again and sends its change over what it holds now.

**Tests:** `compliance/webhook-delivery.test.ts › changes a subscription whose version the change names, and refuses a stale version with 409 version_conflict, changing nothing`, `compliance/webhook-secret.test.ts › advances the version, refuses a stale one with 409 version_conflict and takes one that names none`.

### `events/webhook-version-refused`

If `PATCH /webhooks/{id}` or `POST /webhooks/{id}/secret` is refused with `409 version_conflict`, then the server MUST leave the subscription, its secret, its pending deliveries and the audit log as they were.

**Tests:** `compliance/webhook-delivery.test.ts › changes a subscription whose version the change names, and refuses a stale version with 409 version_conflict, changing nothing`, `compliance/webhook-secret.test.ts › advances the version, refuses a stale one with 409 version_conflict and takes one that names none`.

### `events/webhook-version-current`

When `PATCH /webhooks/{id}` or `POST /webhooks/{id}/secret` names the subscription's current `version`, the server MUST apply the change.

**Tests:** `compliance/webhook-delivery.test.ts › changes a subscription whose version the change names, and refuses a stale version with 409 version_conflict, changing nothing`, `compliance/webhook-secret.test.ts › advances the version, refuses a stale one with 409 version_conflict and takes one that names none`.

### `events/webhook-version-required`

If `PATCH /webhooks/{id}` names no `version`, then the server MUST answer `400 missing_required_field` with `details.field` `version`.

**Reason:** a writer that names none can overwrite another writer's change without either being told.

**Tests:** `compliance/webhook-delivery.test.ts › refuses a change that names no version with 400 missing_required_field, changing nothing`.

### `events/webhook-version-required-unchanged`

If the server refuses a `PATCH /webhooks/{id}` because it names no `version`, then the server MUST leave the subscription as it was.

**Tests:** `compliance/webhook-delivery.test.ts › refuses a change that names no version with 400 missing_required_field, changing nothing`.

### `events/webhook-secret-version-absent`

When `POST /webhooks/{id}/secret` names no `version`, the server MUST replace the secret whatever the subscription's version.

**Reason:** a replacement changes only the secret, and an owner whose secret leaked must be able to replace it without first reading the subscription.

**Tests:** `compliance/webhook-secret.test.ts › advances the version, refuses a stale one with 409 version_conflict and takes one that names none`.

### `events/webhook-version-invalid`

If `PATCH /webhooks/{id}` or `POST /webhooks/{id}/secret` names a `version` that is not a whole number from 1 to 9007199254740991, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhook-delivery.test.ts › changes a subscription whose version the change names, and refuses a stale version with 409 version_conflict, changing nothing`, `compliance/webhook-secret.test.ts › advances the version, refuses a stale one with 409 version_conflict and takes one that names none`.

### `events/webhook-version-whole`

When `PATCH /webhooks/{id}` or `POST /webhooks/{id}/secret` names a `version` written as a whole number with a fraction of zero, such as `1.0`, the server MUST read it as that whole number.

**Reason:** items and edges read a version this way, and an app's JSON writer may emit a whole number with a fraction.

**Tests:** `compliance/webhook-delivery.test.ts › changes a subscription whose version the change names, and refuses a stale version with 409 version_conflict, changing nothing`, `compliance/webhook-secret.test.ts › advances the version, refuses a stale one with 409 version_conflict and takes one that names none`.

### `events/webhook-update-undeclared-key`

If `PATCH /webhooks/{id}` carries a top-level body key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a misspelled `active` would otherwise be dropped, and a subscription the caller meant to stop would keep sending.

**Tests:** `compliance/undeclared-body-keys.test.ts › refuses %j as undeclared, naming each key, and writes nothing`.

### `events/webhook-delete`

When `DELETE /webhooks/{id}` names a subscription the credential holds, the server MUST remove it, so that every later request for it is answered `404 webhook_not_found`.

**Tests:** `compliance/webhooks.test.ts › deletes a subscription and answers 404 for it afterwards`.

### `events/webhook-unknown`

If an operation that names a subscription is given an id that names no subscription the credential reaches, then the server MUST answer `404 webhook_not_found`.

**Tests:** `compliance/webhooks.test.ts › answers 404 for an unknown subscription on every door`, `› deletes a subscription and answers 404 for it afterwards`.

### `events/webhook-update-order`

If `PATCH /webhooks/{id}` carries a body the server refuses, then the server MUST answer that refusal whether or not a subscription of the credential holds the id.

**Tests:** `compliance/webhooks.test.ts › refuses an update's body before it looks for the subscription`.

### `events/webhook-events-refused`

If `events` names an event outside the vocabulary, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhooks.test.ts › refuses an event name outside the vocabulary`.

### `events/webhook-events-empty`

If `events` is an empty list, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhooks.test.ts › refuses a body with no url or no events`.

### `events/webhook-wildcard-refused`

If `events` names `*`, then the server MUST answer `400 validation_error` with `details.errors[].path` naming the entry's position.

**Reason:** `*` is not in the vocabulary, and a stored wildcard would be a subscription that could never fire.

**Tests:** `compliance/webhooks.test.ts › refuses a wildcard subscription while a named one on the same event is delivered`.

### `events/webhook-wildcard-update`

If `PATCH /webhooks/{id}` names `*` in `events`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhooks.test.ts › refuses a wildcard on the update door, leaving the stored events alone`.

### `events/webhook-missing-field`

If `POST /webhooks` names no `url` or no `events`, then the server MUST answer `400 missing_required_field` with `details.field` naming the first missing field.

**Tests:** `compliance/webhooks.test.ts › refuses a body with no url or no events`.

### `events/webhook-create-undeclared-key`

If `POST /webhooks` carries a top-level body key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a misspelled `type_filter` would otherwise be dropped, and the subscription would send item events of types nobody asked for.

**Tests:** `compliance/undeclared-body-keys.test.ts › refuses %j as undeclared, naming each key, and writes nothing`.

### `events/webhook-cap`

If a key, or an app's grant, already holds 100 subscriptions and sends `POST /webhooks`, then the server MUST answer `409 conflict` with `details.reason` `webhook_cap` and `details.cap` `100`.

**Reason:** every subscription is an event the server must queue and send, so the number one credential holds is bounded. A caller told the cap can delete one it no longer needs.

**Tests:** `compliance/webhooks-owner.test.ts › refuses the 101st subscription of a key or an app with 409 conflict naming the cap, and accepts one again once one is deleted`.

### `events/webhook-cap-own`

The server MUST count toward the cap of `events/webhook-cap` only the subscriptions the requesting key, or the requesting app's grant, registered.

**Tests:** `compliance/webhooks-owner.test.ts › refuses the 101st subscription of a key or an app with 409 conflict naming the cap, and accepts one again once one is deleted`.

### `events/webhook-cap-frees`

When a key or an app deletes a subscription it registered, the server MUST accept the next `POST /webhooks` from that key or app that the cap alone would have refused.

**Tests:** `compliance/webhooks-owner.test.ts › refuses the 101st subscription of a key or an app with 409 conflict naming the cap, and accepts one again once one is deleted`.

### `events/webhook-refused-keeps`

If `PATCH /webhooks/{id}` is refused, then the server MUST leave the subscription's stored `url`, `events` and `type_filter` as they were.

**Tests:** `compliance/webhooks.test.ts › refuses a wildcard on the update door, leaving the stored events alone`, `› normalizes one item filter and preserves it after refused updates`, `compliance/webhook-addresses.test.ts › refuses to point a subscription at an address that is not public, leaving the stored url`.

### `events/webhook-url-scheme`

If `url` is not `http` or `https`, or carries a user name or password, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhooks.test.ts › refuses a URL that is not http or https, or carries credentials`.

### `events/webhook-filter-trimmed`

When `type_filter` names one item type pattern with spaces around it, the server MUST keep it without them.

**Tests:** `compliance/webhooks.test.ts › normalizes one item filter and preserves it after refused updates`.

### `events/webhook-filter-accepted`

When `type_filter` is a qualified wildcard such as `core.*` or an identifier no type registers, the server MUST accept it.

**Tests:** `compliance/webhooks.test.ts › normalizes one item filter and preserves it after refused updates`, `› refuses a type_filter that is not one item pattern with validation_error naming type_filter, on create and on update`.

### `events/webhook-filter-refused`

If `type_filter` is `*`, a malformed identifier or a comma-separated list, then the server MUST answer `400 validation_error` with `details.errors[].path` naming `/type_filter`, on create and on update.

**Tests:** `compliance/webhooks.test.ts › refuses a type_filter that is not one item pattern with validation_error naming type_filter, on create and on update`.

### `events/webhook-filter-blank`

When `PATCH /webhooks/{id}` sets `type_filter` to blank text or `null`, the server MUST read the subscription as having no filter.

**Tests:** `compliance/webhooks.test.ts › normalizes one item filter and preserves it after refused updates`.

### `events/webhook-filter-matches`

When a subscription has a `type_filter`, the server MUST deliver an item event or a `metadata.changed` only where the filter selects the item's type, declared subtypes and dotted children included.

**Tests:** `compliance/webhooks.test.ts › delivers only the events whose item type a type_filter selects, declared subtypes and dotted children included`, `compliance/webhook-delivery.test.ts › settles a pending delivery unsent when its events or type_filter no longer select it, and sends one they select at the attempt`.

### `events/webhook-filter-edges`

When a subscription has a `type_filter`, the server MUST NOT hold the edge events it names to that filter.

**Tests:** `compliance/webhook-delivery.test.ts › delivers an edge event under a type_filter that selects neither of its items`.

## Replacing a subscription's secret

`POST /webhooks/{id}/secret` gives a subscription a new signing secret and keeps everything else it holds. It takes no `Idempotency-Key`, and the answer is the only one that carries the secret. A caller that loses the answer replaces the secret again. A caller that names its own secret holds it before it asks.

### `events/webhook-secret-replace`

When the key or app that registered a subscription sends `POST /webhooks/{id}/secret`, the server MUST replace the subscription's secret.

**Reason:** without it, a secret that has leaked is dealt with only by deleting the subscription, which takes its pending deliveries and its history with it. Who may replace a secret is who may change the subscription (`events/webhook-owner-only`, `events/webhook-owner-no-change`, `events/webhook-direct-mutations`).

**Tests:** `compliance/webhook-secret.test.ts › replaces the secret, answers the new one once and signs what is sent afterwards with it`, `› lets only the subscription's maker replace its secret`.

### `events/webhook-secret-replace-shown`

When the server answers `POST /webhooks/{id}/secret` with `200`, the server MUST answer the subscription with its new `secret` in plaintext.

**Tests:** `compliance/webhook-secret.test.ts › replaces the secret, answers the new one once and signs what is sent afterwards with it`.

### `events/webhook-secret-replace-generated`

When `POST /webhooks/{id}/secret` names no `secret`, the server MUST generate one of 64 hexadecimal characters.

**Tests:** `compliance/webhook-secret.test.ts › replaces the secret, answers the new one once and signs what is sent afterwards with it`.

### `events/webhook-secret-replace-supplied`

When `POST /webhooks/{id}/secret` names a `secret` of at least 32 characters, the server MUST make it the subscription's secret.

**Reason:** a receiver that accepts two secrets for a while can be given the new one before Marfa signs with it.

**Tests:** `compliance/webhook-secret.test.ts › uses a secret the caller names, refuses one shorter than 32 characters and keeps the old one`.

### `events/webhook-secret-replace-short`

If `POST /webhooks/{id}/secret` names a `secret` shorter than 32 characters, the empty string included, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhook-secret.test.ts › uses a secret the caller names, refuses one shorter than 32 characters and keeps the old one`.

### `events/webhook-secret-replace-keeps`

When the server replaces a subscription's secret, the server MUST leave its `url`, `events`, `type_filter`, `active`, pending deliveries and delivery log as they were.

**Reason:** the receiver is the same, and what was queued for it is still owed. An inactive subscription's secret is replaced the same way and it stays inactive.

**Tests:** `compliance/webhook-secret.test.ts › keeps the subscription's configuration, pending deliveries and history, inactive or not`.

### `events/webhook-secret-replace-concurrent`

When the server has answered two replacements of one subscription's secret and no other replacement follows, the server MUST hold the secret of the answer that carries the higher `version`.

**Reason:** both callers are answered a secret, and only one of the two holds. The version says which.

**Tests:** `compliance/webhook-secret.test.ts › holds one secret after two replacements at once, and each answer names its version`.

### `events/webhook-secret-replace-deleted`

If `POST /webhooks/{id}/secret` names a subscription that has been deleted, then the server MUST answer `404 webhook_not_found`.

**Tests:** `compliance/webhook-secret.test.ts › answers 404 for a replacement on a deleted subscription`.

### `events/webhook-secret-replace-audit`

When the server accepts a replacement of a subscription's secret, the server MUST record a `webhook.secret.replace` entry with `resource_type` `webhook` and the subscription's id as `resource_id`.

**Tests:** `compliance/webhook-secret.test.ts › records the replacement in the audit log, with no secret there or in an event`.

### `events/webhook-secret-kept-out`

The server MUST NOT put a subscription's secret in an audit entry or an event.

**Tests:** `compliance/webhook-secret.test.ts › records the replacement in the audit log, with no secret there or in an event`.

### `events/webhook-secret-sealed`

The server MUST NOT write a subscription's signing secret into its database file other than sealed with the settings key it keeps in `marfa.settings.key` beside the database.

**Reason:** a copy of the database, which a backup or a careless copy can make, then holds no secret that would let anyone sign a delivery the subscription's receiver accepts.

**Tests:** `compliance/webhook-secret.test.ts › writes no signing secret made or replaced over HTTP or MCP into the database file but sealed, where the webhook's URL is there as sent`.

## Who may use a subscription

### `events/webhook-needs-permission`

If a credential without `webhooks.manage` sends a request to a webhook operation, then the server MUST answer `403 forbidden` with `details.required_scope` `webhooks.manage`, before it checks anything else the request names.

**Tests:** `compliance/webhooks.test.ts › refuses a key without webhooks.manage`.

### `events/webhook-unauthenticated`

If a request to a webhook operation carries neither a credential nor local authority, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/unauthenticated.test.ts › answers 401 unauthorized on each of them`, `compliance/webhooks.test.ts › refuses every door without a credential`.

### `events/webhook-any-reach`

When a credential holding `webhooks.manage` registers a subscription, the server MUST accept it whatever types the credential may read.

**Tests:** `compliance/webhooks.test.ts › delivers to a credential that reads part of what is stored only that part`.

### `events/webhook-owner-only`

When a key or app request from a credential that does not hold `keys.manage` names a subscription that neither the requesting key nor the requesting app's grant registered, the server MUST answer `404 webhook_not_found` on `GET`, `PATCH`, `DELETE`, the secret replacement and the delivery log.

**Reason:** to another credential the subscription is an id nobody holds.

**Tests:** `compliance/webhooks.test.ts › answers a subscription another credential registered as an unknown id on every door`, `compliance/webhooks-owner-reach.test.ts › keeps a webhooks.manage key to its own subscriptions, answering 404 on another's`, `compliance/webhook-secret.test.ts › lets only the subscription's maker replace its secret`.

### `events/webhook-redeliver-owner-only`

When a key or app redelivery from a credential that does not hold `keys.manage` names a subscription that neither the requesting key nor the requesting app's grant registered, the server MUST answer `404 webhook_not_found`.

**Tests:** `compliance/webhook-delivery.test.ts › answers a redelivery on a subscription another credential registered 404 webhook_not_found, and accepts the owner's`, `compliance/webhooks-owner-reach.test.ts › keeps a webhooks.manage key to its own subscriptions, answering 404 on another's`.

### `events/webhook-revoked-silent`

When the key that registered a subscription is revoked, the server MUST deliver nothing more to it.

**Tests:** `compliance/webhooks.test.ts › stops delivering once the credential that registered it is revoked`.

### `events/webhook-manage-removed`

When the key that registered a subscription no longer holds `webhooks.manage`, the server MUST settle its pending deliveries unsent.

**Tests:** `compliance/webhook-delivery.test.ts › settles a pending delivery unsent when its key no longer holds webhooks.manage`.

### `events/webhook-checked-once-connected`

If the key that registered a subscription is revoked, or no longer holds `webhooks.manage`, before the server's connection to a delivery's receiver is ready, then the server MUST NOT send any part of that delivery's request, its headers and its body included.

**Reason:** looking up the receiver's name, connecting to it and, for an `https` address, the TLS handshake can each take seconds. Once the connection is ready, the server reads the key's standing on committed state and only then hands the request to the connection, with nothing between the two that waits on the network. A request handed to the connection is in flight and is not recalled. A delivery not sent for this reason is settled unsent, as `events/webhook-manage-removed` says.

**Tests:** `compliance/webhook-lookup-slots.test.ts › sends no delivery whose key is revoked or loses webhooks.manage while its receiver's name is looked up, and sends one whose key stands`, `compliance/webhook-lookup-slots.test.ts › sends nothing of a delivery whose key is revoked or loses webhooks.manage once its connection is ready, cancels it, and sends one whose key stands`.

### `events/webhook-key-unread`

If the stored record of the key that registered a subscription does not read when the server reaches a pending delivery of the subscription, then the server MUST settle the delivery as `failed` with `The credential the subscription belongs to could not be read, so the event was not sent.` as its `error`, without sending it or counting an attempt.

**Reason:** a delivery left `pending` for a key that cannot be judged would be reached again and again, and would hold back every later delivery of its subscription, which are sent one at a time. `failed` leaves the delivery's payload for a redelivery once the key reads.

**Tests:** `compliance/webhook-owner-standing.test.ts › settles each pending delivery as failed when the stored record of its key does not read, and delivers again once the key reads`.

### `events/webhook-secret-unread`

If a subscription's stored signing secret does not read when the server reaches a pending delivery of the subscription, then the server MUST settle the delivery as `failed` with `The subscription's signing secret could not be read, so the event was not sent. Replace the secret to send again.` as its `error`, without sending it or counting an attempt.

**Reason:** a delivery sent unsigned or signed with another secret would fail its receiver's check. `failed` keeps the delivery's payload, so replacing the secret sends it again (`events/webhook-secret-unread-resent`).

**Tests:** `compliance/webhook-secret.test.ts › fails each delivery unsent while the signing secret does not read, and sends it and the next event signed with the secret that replaces it`.

### `events/webhook-secret-unread-resent`

When the key or app that registered an active subscription replaces its signing secret, the server MUST put back to `pending`, oldest first, each delivery of the subscription that `events/webhook-secret-unread` settled as `failed`, except one older than the instance's audit retention or one that would take the subscription past `webhook_backlog_deliveries` or `webhook_backlog_bytes`.

**Reason:** those deliveries were never sent, and the `error` each carries says that replacing the secret sends it again. The exceptions are the ones a redelivery refuses (`events/redeliver-conflict-reason`), so one left `failed` for want of room can be redelivered once there is room.

**Tests:** `compliance/webhook-secret.test.ts › fails each delivery unsent while the signing secret does not read, and sends it and the next event signed with the secret that replaces it`, `› puts back, oldest first, the deliveries an unread secret failed as far as the backlog allows once the secret is replaced, and none of a webhook turned off`, `compliance/webhook-history.test.ts › leaves failed a delivery an unread signing secret failed once it is older than the audit retention, when the secret is replaced`.

### `events/webhook-secret-unread-attention`

While the stored signing secret of an active subscription does not read, when `GET /attention` completes its checks, the server MUST include one entry of kind `setting` whose `reference` is `webhooks/`, the subscription's `id` and `/secret`, and whose `description` names `POST /webhooks/{id}/secret` with that `id`.

**Reason:** every delivery to the subscription fails unsent until the key or app that registered it replaces the secret, which the owner cannot do in its place (`events/webhook-owner-no-change`), so the entry says who can and what else mends it.

**Tests:** `compliance/webhook-secret.test.ts › lists each active webhook whose signing secret does not read for its maker to replace, until it is replaced, turned off or deleted`.

### `events/webhook-secret-attention-clears`

When the signing secret of a subscription is replaced, or the subscription is turned off or deleted, the server MUST leave the entry of `events/webhook-secret-unread-attention` for it out of `GET /attention`.

**Tests:** `compliance/webhook-secret.test.ts › lists each active webhook whose signing secret does not read for its maker to replace, until it is replaced, turned off or deleted`.

### `events/webhook-expired-silent`

When the key that registered a subscription passes its `expires_at`, the server MUST deliver nothing more to it, its pending deliveries included.

**Tests:** `compliance/webhook-owner-standing.test.ts › delivers nothing more once the key that registered the subscription expires`.

### `events/webhook-grant-revoked`

When the grant of an app that registered a subscription is revoked, the server MUST delete the subscription.

**Reason:** an app's subscriptions belong to its grant, and `events/cancel-deleted` then sends none of the subscription's pending deliveries.

**Tests:** `compliance/webhook-owner-standing.test.ts › deletes an app's subscriptions when its grant is revoked`, `compliance/app-widening.test.ts › ends an app's subscriptions when it revokes its refresh token, as a widening does not`.

### `events/webhook-grant-widened`

When a person approves more access for the client whose grant registered a subscription, the server MUST keep the subscription, its `maker` and its pending deliveries.

**Reason:** An app's subscriptions belong to its grant, and a subscription's `maker` names the grant's client. A widening keeps the grant (`keys-and-oauth/consent-wider-keeps-grant`), so `events/webhook-grant-revoked`, which ends the subscription with the grant, does not apply.

**Tests:** `compliance/app-widening.test.ts › keeps an app's subscription, its maker and its pending delivery`.

### `events/webhook-chain-ended`

When the refresh chain that holds an app's subscription ends while the app's grant stands, the server MUST go on delivering to the subscription what its scopes and the grant allow.

**Reason:** a chain ends on ordinary events, such as an access token issued without `offline_access` expiring, or a refresh token left unused until it expires. Stopping the app's subscriptions there would stop them without a word while the person's approval stands. The grant bounds them (`events/delivery-app-grant`), and its revocation deletes them (`events/webhook-grant-revoked`).

**Tests:** `compliance/app-standing-scopes.test.ts › goes on delivering to a webhook after its chain ends, while its grant stands`.

### `events/webhook-save-scopes`

When an app's access token creates or updates a subscription, the server MUST hold the subscription by that token's refresh chain, with that token's scopes within the grant and the chain's newest live access token, in place of the chain and scopes that held it before.

**Reason:** an app saves its subscription again to have it read what its current token may read, including more than an earlier, narrower token of the chain.

**Tests:** `compliance/app-standing-scopes.test.ts › delivers a webhook what a wider token of its chain may read once that token saves it`.

### `events/webhook-save-moves-chain`

When an access token of another refresh chain of the same grant updates an app's subscription, the server MUST judge the subscription by that token's chain from then on, and not by the chain that held it before.

**Reason:** a person who signs the app in again on another device starts another chain, and a refresh of the earlier chain no longer speaks for the subscription that the later chain saved.

**Tests:** `compliance/app-standing-scopes.test.ts › moves a webhook to the refresh chain of the token that saves it`.

### `events/webhook-narrowed-at-refresh`

When a refresh issues an access token with fewer scopes than an app's subscription that the token's chain holds, the server MUST NOT deliver to the subscription anything that access token may not read, also after that access token expires and is removed.

**Reason:** the server narrows the subscription's stored scopes in the same write as the refresh, so it never falls back to wider scopes once the narrower token is gone.

**Tests:** `compliance/app-standing-scopes.test.ts › delivers a webhook no more than a narrowing refresh allowed, after that token expires and is removed`.

## What a delivery is

### `events/delivery-matches`

When an event that fans out is one an active subscription names, the subscription's `type_filter` and credential admit it (`items/hidden-types-webhooks`), and its delivery would take the subscription past neither `webhook_backlog_deliveries` nor `webhook_backlog_bytes` (`events/backlog-deliveries`, `events/backlog-bytes`), the server MUST deliver it to the subscription's `url`.

**Tests:** `compliance/webhooks.test.ts › delivers a matching event to the URL with a verifiable signature`.

### `events/delivery-unmatched`

The server MUST NOT deliver an event the subscription's `events` does not name.

**Tests:** `compliance/webhooks.test.ts › does not deliver an event outside the subscription`, `compliance/webhook-delivery.test.ts › settles a pending delivery unsent when its events or type_filter no longer select it, and sends one they select at the attempt`.

### `events/delivery-post-json`

The server MUST send a delivery as an HTTP `POST` whose body is JSON, with `Content-Type` `application/json`.

**Tests:** `compliance/webhooks.test.ts › delivers a matching event to the URL with a verifiable signature`.

### `events/delivery-event-type`

The server MUST carry `event_type`, the event's name, in a delivery's body and in its `X-Marfa-Event-Type` header.

**Tests:** `compliance/webhooks.test.ts › delivers a matching event to the URL with a verifiable signature`, `compliance/edge-events.test.ts › delivers edge.created and edge.deleted to a webhook with a valid signature`.

### `events/delivery-event-id`

Where a delivery carries an event from the log, which every delivery but one sent from memory does (`events/attention-memory-body`), the server MUST carry `event_id` in its body, as the id of the event in the log written as a canonical decimal string, equal to the `id:` the stream gave it.

**Tests:** `compliance/webhooks.test.ts › delivers a matching event to the URL with a verifiable signature`.

### `events/delivery-event-id-order`

When the server writes one event after another with no restore of its data directory from an earlier copy between them, the server MUST give the later event's delivery an `event_id` greater than the earlier event's.

**Reason:** a receiver is not promised its deliveries in event order (`events/retry-no-hold-back`), and `event_id` is what gives the order. After a data directory is restored from an earlier copy, a later event may carry a smaller or a repeated `event_id` (`events/fingerprint-after-restore`), so a receiver orders and deduplicates by `event_id` and `event_fingerprint` together. A delivery still pending in the restored copy is sent again under its `delivery_id`.

**Tests:** `compliance/webhook-attempts.test.ts › sends a later event before the retry of an earlier one, whose event_id gives the order`.

### `events/delivery-event-fingerprint`

Where a delivery carries `event_id`, which a delivery sent from memory does not (`events/attention-memory-body`), the server MUST carry `event_fingerprint` in its body, equal to the `event_fingerprint` the stream gave the event.

**Tests:** `compliance/server-restored-events.test.ts › gives an event written after a restore the id of an event the server lost, with another fingerprint, in its frame and in its delivery`.

### `events/delivery-id`

The server MUST carry `delivery_id` in a delivery's body, the same on every attempt and, except in a delivery sent from memory (`events/attention-memory-unlisted`), equal to the `id` of the delivery's entry in `GET /webhooks/{id}/deliveries`.

**Tests:** `compliance/webhooks.test.ts › delivers a matching event to the URL with a verifiable signature`, `compliance/webhook-delivery.test.ts › leaves a delivery pending after a 500 and retries it with the same ids`.

### `events/delivery-at`

The server MUST carry `delivered_at` in a delivery's body, as the instant of that attempt.

**Tests:** `compliance/webhook-delivery.test.ts › leaves a delivery pending after a 500 and retries it with the same ids`, `compliance/webhooks.test.ts › redelivers a retained failed delivery to the current address with stable identity`.

### `events/delivery-payload`

The server MUST carry in a delivery's body the payload of the stream frame for the event, as the subscription's credential may read it.

**Tests:** `compliance/webhooks.test.ts › delivers a matching event to the URL with a verifiable signature`, `› delivers to a credential that reads part of what is stored only that part`, `› delivers only the extension namespaces the credential may read`.

### `events/delivery-signature`

The server MUST carry in a delivery an `X-Marfa-Signature` header of the form `t=<unix seconds>,v1=<hex sha256>`, where `v1` is the HMAC-SHA-256 of `<t>.<raw body>` under the subscription's secret.

**Tests:** `compliance/webhooks.test.ts › delivers a matching event to the URL with a verifiable signature`, `compliance/edge-events.test.ts › delivers edge.created and edge.deleted to a webhook with a valid signature`.

### `events/delivery-secret-current`

Where a delivery carries an event from the log, the server MUST sign each request with the secret it reads from committed state once its connection to the receiver is ready.

**Reason:** an attempt that reads the secret after a replacement commits uses the new one, retries and redeliveries of older events included. Nothing between that read and handing the request to the connection waits on the network. A replacement that commits after the read does not change or recall the request; its retry reads the secret again.

**Tests:** `compliance/webhook-secret.test.ts › signs a request with a secret replaced before its check on the ready connection, and sends none under the old one`, `› leaves a request already sent as it was signed, and signs its retry and a redelivery with the new secret`.

### `events/delivery-signature-time`

The server MUST give the `t` of `X-Marfa-Signature` as the time of the attempt.

**Tests:** `compliance/webhook-delivery.test.ts › signs deliveries under a secret the caller supplied, returned whole on creation, at the time of the attempt`, `› leaves a delivery pending after a 500 and retries it with the same ids`.

### `events/delivery-marks`

The server MUST carry in a delivery the marks the stream frame carries, `trashed_by_cascade`, `trashed_with`, `trashed_by_server`, `restored_with` and `purged_with` among them.

**Tests:** `compliance/cascade-marks.test.ts › delivers the item.trashed of an item a cascade trashed with its mark, and the item trashed's own without one`, `compliance/trashed-by-server.test.ts › marks the item.trashed of an expired item, of its child and of its part, live, replayed and delivered to a webhook, and answers false on that of an item a key moved`, `compliance/webhook-delivery.test.ts › delivers the marks of a stream frame, naming another item only to an owner who may read its type`, `› sends no edge.deleted for an edge a purge took to an owner who may not read the purged item's type, and sends it for a type the owner reads`.

### `events/delivery-marks-named`

When a delivery carries a mark that names another item, the server MUST name it only where the subscription's credential may read that item's type.

**Tests:** `compliance/webhook-delivery.test.ts › delivers the marks of a stream frame, naming another item only to an owner who may read its type`.

## What a subscription's credential may read

### `events/delivery-reach-item`

The server MUST deliver an item event only where the subscription's credential may read the item's type.

**Tests:** `compliance/webhooks.test.ts › delivers to a credential that reads part of what is stored only that part`.

### `events/delivery-app-chain-newest`

While the refresh chain that holds an app's subscription has a live access token, the server MUST NOT deliver to the subscription anything that chain's newest access token may not read.

**Tests:** `compliance/app-standing-scopes.test.ts › stops delivering a webhook a type once its chain's newest token cannot read it`, `compliance/app-standing-scopes.test.ts › delivers a webhook only the types the registering token can read`.

### `events/delivery-app-saving-token`

Where an app's access token created or last updated a subscription, the server MUST NOT deliver to the subscription anything that access token could not read, even when a later token of its refresh chain may read it.

**Tests:** `compliance/app-standing-scopes.test.ts › delivers a webhook no more than the token that last saved it could read`.

### `events/delivery-app-grant`

The server MUST NOT deliver to an app's subscription anything the app's grant does not allow, also after the owner narrows the grant.

**Reason:** narrowing a grant ends the refresh chains that hold more than it allows, and the subscriptions those chains held go on within the narrowed grant (`events/webhook-chain-ended`).

**Tests:** `compliance/app-standing-scopes.test.ts › delivers a webhook only what its grant allows once the owner narrows the grant`.

### `events/delivery-reach-edge-kind`

The server MUST NOT deliver an edge event to a subscription whose credential may not read the edge's kind.

**Tests:** `compliance/webhook-delivery.test.ts › delivers an edge event only where the key may read the edge's kind`.

### `events/delivery-reach-edge-from`

The server MUST NOT deliver an edge event to a subscription whose credential may not read the type the edge's from item had when the event was published.

**Reason:** the stream holds the same rule, `events/edge-frame-from`, and a later retype of the from item changes nothing about who may be told of the event.

**Tests:** `compliance/webhook-delivery.test.ts › delivers an edge event only where the key may read the type its from item had when the event was published`.

### `events/delivery-reach-namespaces`

When the server delivers `metadata.changed`, the server MUST include only the extension namespaces the subscription's credential may read.

**Tests:** `compliance/webhooks.test.ts › delivers only the extension namespaces the credential may read`.

### `events/delivery-edge-purged-from`

When a purge has taken an edge's from item, the server MUST withhold the edge's `edge.deleted` from a webhook whose credential may not read the type the from item had when the event was published.

**Reason:** the stream holds the same rule, `events/edge-frame-published-type`, and a webhook that told its owner what the stream would not would disclose an edge's ends.

**Tests:** `compliance/webhook-delivery.test.ts › sends no edge.deleted for an edge a purge took to an owner who may not read the purged item's type, and sends it for a type the owner reads`.

### `events/delivery-source-filter-item`

Where the `enforcement.source_filter` that holds for a subscription's credential names an item's type or a type above it and does not name the item's source, the server MUST NOT deliver the item's events to the subscription.

**Reason:** the stream holds the same rule, `events/source-filter-item`.

**Tests:** `compliance/webhook-delivery.test.ts › delivers no item or edge event whose source item the filter hides`.

### `events/delivery-source-filter-edge`

Where an `enforcement.source_filter` holds for a subscription's credential, the server MUST withhold an edge event from the subscription when the filter leaves out the from item the event carried when it was published, and not when it leaves out only the edge's to item.

**Reason:** the stream holds the same rule, `events/source-filter-edge`.

**Tests:** `compliance/webhook-delivery.test.ts › delivers no item or edge event whose source item the filter hides`.

### `events/delivery-source-filter-current`

When the `enforcement.source_filter` that holds for a subscription's credential comes to leave out the item of an event whose delivery is pending, the server MUST settle that delivery unsent.

**Reason:** a delivery is decided at each attempt, by the credential as it stands then (`events/delivery-credential-current`).

**Tests:** `compliance/webhook-delivery.test.ts › settles unsent a pending delivery whose source the credential's filter comes to hide, and sends nothing later from that source`.

### `events/delivery-credential-current`

When a credential is narrowed after an event, the server MUST carry in each later attempt of its pending delivery only what the credential may read now.

**Tests:** `compliance/webhook-delivery.test.ts › narrows what a retry carries to the credential as it stands after the event`.

### `events/delivery-narrowed-settles`

When a credential is narrowed away from the type of an event whose delivery is pending, the server MUST settle that delivery unsent.

**Tests:** `compliance/webhook-delivery.test.ts › settles a pending delivery unsent when the credential is narrowed away from its type`.

## The delivery record

`GET /webhooks/{id}/deliveries` lists a subscription's deliveries. Its paging is the paging every list shares, in `search-and-filters/page-envelope`.

### `events/record-status`

The server MUST answer a delivery's `status` as `pending`, `succeeded`, `failed` or `canceled`.

**Tests:** `compliance/webhooks.test.ts › delivers a matching event to the URL with a verifiable signature`, `compliance/webhook-delivery.test.ts › leaves a delivery pending after a 500 and retries it with the same ids`, `› retries a 408 and a 429, and gives up at once on any other 4xx answer`, `› settles a pending delivery unsent when its subscription is repointed, turned off or deleted, and keeps its last answer`.

### `events/record-status-code`

The server MUST answer a delivery's `status_code` as the HTTP status the receiver answered on the latest attempt whose outcome it recorded, and `null` where that attempt got no answer or no attempt has been recorded.

**Tests:** `compliance/webhook-delivery.test.ts › leaves a delivery pending after a 500 and retries it with the same ids`, `› records an unreachable receiver and one that does not answer as pending, naming no address`.

### `events/record-attempt`

The server MUST answer a delivery's `attempt` as the number of attempts whose outcome it has recorded.

**Tests:** `compliance/webhook-delivery.test.ts › leaves a delivery pending after a 500 and retries it with the same ids`, `› waits for the Retry-After a receiver names, and never less than the ordinary wait`.

### `events/record-succeeded`

The server MUST answer a delivery's `succeeded` as `true` for `succeeded` and `false` for every other `status`.

**Tests:** `compliance/webhook-delivery.test.ts › leaves a delivery pending after a 500 and retries it with the same ids`, `› retries a 408 and a 429, and gives up at once on any other 4xx answer`, `› settles a pending delivery unsent when its subscription is repointed, turned off or deleted, and keeps its last answer`.

### `events/record-error-http`

When a receiver answers with a status that is neither `2xx` nor `3xx`, the server MUST record `HTTP <status>`, with the status the receiver answered, as the delivery's `error`.

**Tests:** `compliance/webhook-delivery.test.ts › leaves a delivery pending after a 500 and retries it with the same ids`, `› retries a 408 and a 429, and gives up at once on any other 4xx answer`.

### `events/record-error-unreachable`

When a receiver cannot be reached on an attempt before the last of its cycle, the server MUST record `The receiver could not be reached.`, or the longer text `events/record-error-own-untried` gives, as the delivery's `error` and leave it `pending`.

**Tests:** `compliance/webhook-delivery.test.ts › records an unreachable receiver and one that does not answer as pending, naming no address`.

### `events/record-error-own-untried`

Where the instance does not allow private addresses, if a receiver cannot be reached on an attempt that left out an address of its name as `events/address-own-left-out` states, then the server MUST record `The receiver could not be reached. Its address in this server's own IPv6 network was not tried, because allow_private_addresses is false.` as the delivery's `error`.

**Reason:** a receiver on the server's own network can have a public IPv4 address that its router does not send back inside, so the person reading the delivery log learns that another address was there and which setting has the server try it.

**Tests:** `compliance/webhook-addresses.test.ts › records that an address in the machine's own IPv6 network was not tried when the receiver cannot be reached at the others`.

### `events/record-error-timeout`

When an attempt ends as not answered in time (`events/attempt-answer-bound`) before the last of its cycle, the server MUST record `The receiver did not answer in time.` as the delivery's `error` and leave it `pending`.

**Tests:** `compliance/webhook-delivery.test.ts › records an unreachable receiver and one that does not answer as pending, naming no address`.

### `events/record-error-no-address`

The server MUST NOT name the address or the port it tried in the `error` of a delivery.

**Reason:** a webhook is a way to probe a network, and an error that said where it failed would tell its owner what lies behind the address.

**Tests:** `compliance/webhook-delivery.test.ts › records an unreachable receiver and one that does not answer as pending, naming no address`.

### `events/record-error-cleared`

When an attempt succeeds, the server MUST clear the `error` an earlier attempt recorded.

**Tests:** `compliance/webhook-delivery.test.ts › clears the error a failed attempt recorded when a later attempt succeeds`.

### `events/record-newest-first`

The server MUST list a subscription's deliveries newest first.

**Tests:** `compliance/webhook-delivery.test.ts › lists a subscription's deliveries newest first`.

### `events/record-paged`

When `limit` cuts the list of deliveries short, the server MUST answer a `next_cursor` that, followed, reaches every delivery once.

**Tests:** `compliance/webhooks.test.ts › pages its delivery log by cursor, every delivery once`.

### `events/record-limit-default`

When `GET /webhooks/{id}/deliveries` names no `limit`, the server MUST answer the page that a `limit` of 50 answers.

**Tests:** `compliance/page-limits.test.ts › $door answers its default page where it names no limit`.

### `events/record-limit-bounds`

If `GET /webhooks/{id}/deliveries` names a `limit` that is not a whole number of 1 to 200, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`, `› $door takes its largest page and refuses a limit past it or a fraction`.

## Retries

A delivery is attempted again when its receiver does not take it. The server attempts a pending delivery when its wait ends, with no job to run.

### `events/retry-no-hold-back`

When a subscription has a delivery waiting for its next attempt and a later event's delivery due, the server MUST attempt the later delivery without waiting for the earlier one.

**Reason:** a retry waits for its own time, so a receiver may take a later event before the retry of an earlier one. The server promises no event order, and a receiver that needs one orders by `event_id` (`events/delivery-event-id-order`).

**Tests:** `compliance/webhook-attempts.test.ts › sends a later event before the retry of an earlier one, whose event_id gives the order`.

### `events/attempt-one-in-flight`

The server MUST NOT have more than one delivery attempt in flight for a subscription.

**Reason:** a receiver takes one request of a subscription at a time, so it need not guard against two deliveries of one subscription being worked on at once. The limits of `events/receiver-isolation` hold across subscriptions.

**Tests:** `compliance/webhook-attempts.test.ts › holds at most one attempt in flight for a subscription, and one for each of two`.

### `events/attempt-settles-own-delivery`

When a delivery attempt ends, the server MUST record its outcome only on the delivery the attempt was made for, and on no delivery made later, including one made for a new subscription after the attempt's subscription was deleted.

**Reason:** a deleted subscription's attempt may still be in flight when a new subscription's delivery is made, and the new delivery must not take its outcome, its attempt count or the loss of its stored event.

**Tests:** `compliance/webhook-attempt-identity.test.ts › counts no attempt on a delivery that did not make it when several attempts to a receiver that never answers end after subscriptions are deleted and made again`.

### `events/attempt-deleted-no-hold`

While an attempt for a deleted subscription is in flight, the server MUST NOT hold back an attempt for a delivery of a subscription made afterwards.

**Reason:** `events/attempt-one-in-flight` limits the attempts of one subscription, and a deleted subscription's attempt is no part of any later subscription.

**Tests:** `compliance/webhook-attempt-identity.test.ts › settles a delivery only by its own attempt after a subscription is deleted during an attempt and made again`, `› counts no attempt on a delivery that did not make it when several attempts to a receiver that never answers end after subscriptions are deleted and made again`.

### `events/attempt-answer-bound`

If a receiver that has accepted the connection has not answered an attempt 10 seconds after the server began to connect to it, then the server MUST end the attempt as not answered in time.

**Reason:** the bound runs from the start of the connection, after the lookup of the receiver's name, which has its own bound (`events/lookup-limit-starts-at-slot`). A receiver that accepts the connection and then says nothing holds a subscription's turn for 10 seconds at most. The bound covers connecting, the check of the key's standing once connected (`events/webhook-checked-once-connected`) and the answer, so a check that outlasts it ends the attempt with nothing sent. The record of the attempt is `events/record-error-timeout`.

**Tests:** `compliance/webhook-attempts.test.ts › ends an attempt the receiver has not answered 10 seconds after it started, and takes one answered within it`, `compliance/webhook-lookup-slots.test.ts › ends an attempt as not answered in time when the check of its key outlasts the 10 second bound, sends nothing, and delivers when the same wait is short`.

### `events/retry-server-error`

When a receiver answers an attempt before the last of its cycle with a `5xx` status, the server MUST leave the delivery `pending` and attempt it again with the same `delivery_id` and `event_id`.

**Tests:** `compliance/webhook-delivery.test.ts › leaves a delivery pending after a 500 and retries it with the same ids`, `› clears the error a failed attempt recorded when a later attempt succeeds`.

### `events/retry-timeout-or-rate-limit`

When a receiver answers an attempt before the last of its cycle with `408` or `429`, the server MUST leave the delivery `pending` and attempt it again.

**Tests:** `compliance/webhook-delivery.test.ts › retries a 408 and a 429, and gives up at once on any other 4xx answer`.

### `events/client-error-gives-up`

When a receiver answers a delivery with a `4xx` status other than `408` and `429`, the server MUST give up at once and record the delivery `failed` at that attempt.

**Tests:** `compliance/webhook-delivery.test.ts › retries a 408 and a 429, and gives up at once on any other 4xx answer`.

### `events/retry-redirect`

When a receiver answers a delivery with a `3xx` status, the server MUST give up at once and record the delivery `failed` with the redirect's status and the `error` `The receiver answered with a redirect, which is not followed.`

**Tests:** `compliance/webhook-delivery.test.ts › gives up on a redirect without following it`.

### `events/redirect-not-followed`

When a receiver answers a delivery with a `3xx` status, the server MUST NOT send the delivery to the address the redirect names.

**Tests:** `compliance/webhook-delivery.test.ts › gives up on a redirect without following it`.

### `events/retry-after-floor`

When a receiver answers a retried attempt with a valid `Retry-After` of at most five minutes, the server MUST wait at least that long before the next attempt.

**Tests:** `compliance/webhook-delivery.test.ts › waits for the Retry-After a receiver names, and never less than the ordinary wait`.

### `events/retry-after-no-shorter`

When a receiver's `Retry-After` is shorter than the ordinary wait for the attempt, the server MUST wait the ordinary wait.

**Tests:** `compliance/webhook-delivery.test.ts › waits for the Retry-After a receiver names, and never less than the ordinary wait`.

### `events/retry-after-cap`

When a receiver's `Retry-After` is longer than five minutes, the server MUST wait the longer of five minutes and the ordinary wait.

**Tests:** `compliance/webhook-retries.test.ts › waits five minutes for a longer Retry-After in seconds, and the ordinary wait where that is longer`, `› reads a Retry-After given as a date against the server's clock, and caps it`.

### `events/retry-schedule`

When a receiver answers every attempt with a retryable failure, the server MUST make eight attempts, with seven waits of 1, 5, 25, 125, 625, 3125 and 15625 seconds between them, and then record the delivery `failed`.

**Tests:** `compliance/webhook-retries.test.ts › makes eight attempts with the seven waits of the schedule, then records failed`.

### `events/retry-when-due`

When a pending delivery's wait ends, the server MUST attempt it without a request or a job run.

**Reason:** a receiver that comes back is sent what it missed at the time the schedule names, not at the next run of a job.

**Tests:** `compliance/webhook-delivery.test.ts › leaves a delivery pending after a 500 and retries it with the same ids`, `› waits for the Retry-After a receiver names, and never less than the ordinary wait`, `compliance/webhook-retries.test.ts › makes eight attempts with the seven waits of the schedule, then records failed`.

### `events/retry-restart-once`

When the server stops while it schedules deliveries and starts again, the server MUST queue exactly one delivery for each event and each subscription entitled to it.

**Tests:** `compliance/webhook-retries.test.ts › queues each event once for each subscription entitled to it when the server stops while it schedules`.

## Settling a delivery unsent

### `events/cancel-edited`

When a subscription is pointed at another URL or turned off, the server MUST settle its pending deliveries unsent, so that none goes to the old address.

**Tests:** `compliance/webhook-delivery.test.ts › settles a pending delivery unsent when its subscription is repointed, turned off or deleted, and keeps its last answer`.

### `events/cancel-unselected`

When `PATCH /webhooks/{id}` sets `events` or `type_filter` so that they no longer select the event of one of the subscription's pending deliveries, the server MUST settle that delivery unsent, with the `error` `The subscription's events or type filter no longer select this event.`, before it answers.

**Reason:** `events/delivery-unmatched` and `events/webhook-filter-matches` hold for a delivery that waits for a retry, so the delivery log shows it `canceled` at once and a receiver is not sent an event the owner has since excluded. A delivery being sent when the change commits ends `canceled` too. A change that still selects the event, or touches neither field, settles nothing, and widening a field again revives nothing already settled. A server also checks the filters it holds at each attempt, so no route to a change leaves a delivery to be sent.

**Tests:** `compliance/webhook-delivery.test.ts › settles a pending delivery unsent when its events or type_filter no longer select it, and sends one they select at the attempt`.

### `events/cancel-deleted`

When a subscription is deleted, the server MUST send none of its pending deliveries.

**Tests:** `compliance/webhook-delivery.test.ts › settles a pending delivery unsent when its subscription is repointed, turned off or deleted, and keeps its last answer`.

### `events/cancel-record`

When the server settles a delivery unsent, the server MUST record it `canceled` with `succeeded` false, the reason in `error`, and the `status_code` and `attempt` it had.

**Tests:** `compliance/webhook-delivery.test.ts › settles a pending delivery unsent when its subscription is repointed, turned off or deleted, and keeps its last answer`, `› settles a pending delivery unsent when the credential is narrowed away from its type`, `› settles a pending delivery unsent when its key no longer holds webhooks.manage`, `compliance/webhook-backlog.test.ts › records a delivery past a subscription's pending limit as canceled, with the reason`.

## What a subscription holds pending

### `events/backlog-deliveries`

If a delivery would take the `pending` deliveries of its subscription past `webhook_backlog_deliveries`, 10000 unless named, then the server MUST record that delivery `canceled`, unsent, with the `error` `Adding this delivery would exceed the subscription's pending delivery or payload byte limit.`

**Reason:** a receiver that never answers would otherwise hold a copy of every event's payload for its subscription without end. The delivery is still recorded, so the delivery log shows what the receiver missed and why.

**Tests:** `compliance/webhook-backlog.test.ts › records a delivery past a subscription's pending limit as canceled, with the reason`, `› keeps the pending deliveries a lowered limit leaves over it, across a restart`.

### `events/backlog-bytes`

If a delivery would take the bytes of its subscription's `pending` payloads past `webhook_backlog_bytes`, 67108864 unless named, then the server MUST record that delivery `canceled`, unsent, with the `error` `Adding this delivery would exceed the subscription's pending delivery or payload byte limit.`

**Reason:** a few large payloads can use the byte allowance before the subscription reaches its delivery count limit.

**Tests:** `compliance/webhook-backlog.test.ts › records a delivery past a subscription's pending bytes as canceled, with the reason`.

### `events/backlog-keeps-pending`

When `webhook_backlog_deliveries` or `webhook_backlog_bytes` is set below what a subscription holds pending, the server MUST keep each of its `pending` deliveries `pending`.

**Reason:** a limit bounds what is added. Settling older deliveries to make room would lose events the receiver was already owed.

**Tests:** `compliance/webhook-backlog.test.ts › keeps the pending deliveries a lowered limit leaves over it, across a restart`.

### `events/backlog-attempts-pending`

While `webhook_backlog_deliveries` or `webhook_backlog_bytes` is below what a subscription holds pending, the server MUST go on attempting each of its `pending` deliveries on the retry schedule (`events/retry-schedule`).

**Tests:** `compliance/webhook-backlog.test.ts › goes on attempting the pending deliveries a lowered limit leaves over it`.

### `events/backlog-drains`

When a subscription's `pending` deliveries have fallen so far that adding a new delivery leaves their number within `webhook_backlog_deliveries` and the bytes of their payloads within `webhook_backlog_bytes`, the server MUST queue that delivery `pending`.

**Tests:** `compliance/webhook-backlog.test.ts › drains the backlog once the receiver answers, clears the webhook from attention and queues the next delivery`.

## Redelivery

### `events/redeliver-accepted`

When the credential that owns a subscription sends `POST /webhooks/{id}/deliveries/{delivery_id}/redeliver` for a `failed` delivery whose redelivery would take the subscription past neither `webhook_backlog_deliveries` nor `webhook_backlog_bytes` (`events/redeliver-backlog`), the server MUST answer `202` with that delivery as `pending`, keeping its `id`, `status_code` and `attempt`.

**Tests:** `compliance/webhooks.test.ts › redelivers a retained failed delivery to the current address with stable identity`.

### `events/redeliver-current`

When the server redelivers a delivery, the server MUST send it to the subscription's current `url`, signed under its current secret, with the same `event_id` and `delivery_id` and a new `delivered_at`.

**Tests:** `compliance/webhooks.test.ts › redelivers a retained failed delivery to the current address with stable identity`.

### `events/redeliver-not-failed`

If a redelivery names a delivery that is `pending`, `succeeded` or `canceled`, then the server MUST answer `409 conflict`.

**Reason:** a delivered or canceled delivery keeps no frame to send again.

**Tests:** `compliance/webhook-delivery.test.ts › refuses to redeliver a delivery that is pending, delivered or canceled with 409 conflict, where a failed one is accepted`.

### `events/redeliver-refused-keeps`

If the server refuses a redelivery, then the server MUST leave the delivery's `status` and `attempt` as they were.

**Tests:** `compliance/webhook-delivery.test.ts › refuses to redeliver a delivery that is pending, delivered or canceled with 409 conflict, where a failed one is accepted`, `compliance/webhooks.test.ts › redelivers a retained failed delivery to the current address with stable identity`, `compliance/webhook-backlog.test.ts › refuses a redelivery past a subscription's pending limit with 409 backlog_full, keeping the delivery failed`.

### `events/redeliver-inactive`

If a redelivery names a delivery of a subscription that is not active, then the server MUST answer `409 conflict`.

**Tests:** `compliance/webhooks.test.ts › redelivers a retained failed delivery to the current address with stable identity`.

### `events/redeliver-conflict-reason`

When the server answers a redelivery `409 conflict`, the server MUST carry in `details.reason` the first of these that holds: `webhook_inactive` if the subscription is not active, `credential_unavailable` if the credential that registered the subscription no longer holds `webhooks.manage` or is no longer live, `delivery_not_failed` if the delivery is not `failed`, `delivery_expired` if the delivery is older than the instance's audit retention, or `backlog_full` if the redelivery would take the subscription past a backlog limit (`events/redeliver-backlog`).

**Reason:** callers need to distinguish conditions they can change, such as a full backlog, from a delivery that has expired.

**Tests:** `compliance/webhooks.test.ts › redelivers a retained failed delivery to the current address with stable identity`, `compliance/webhook-delivery.test.ts › refuses to redeliver a delivery that is pending, delivered or canceled with 409 conflict, where a failed one is accepted`, `compliance/webhook-history.test.ts › refuses to redeliver a failed delivery older than the audit retention`, `compliance/webhooks-owner.test.ts › names a maker that no longer holds webhooks.manage as the reason a local redelivery is refused`, `compliance/webhook-backlog.test.ts › refuses a redelivery past a subscription's pending limit with 409 backlog_full, keeping the delivery failed`.

### `events/redeliver-backlog`

If a redelivery would take the `pending` deliveries of its subscription past `webhook_backlog_deliveries`, or the bytes of their payloads past `webhook_backlog_bytes`, then the server MUST answer `409 conflict`.

**Reason:** a redelivered delivery is pending again and counts toward the same limits as a new one.

**Tests:** `compliance/webhook-backlog.test.ts › refuses a redelivery past a subscription's pending limit with 409 backlog_full, keeping the delivery failed`.

### `events/redeliver-missing`

If a redelivery names a delivery the subscription does not hold, then the server MUST answer `404 webhook_not_found`.

**Tests:** `compliance/webhooks.test.ts › redelivers a retained failed delivery to the current address with stable identity`.

### `events/redeliver-once`

When two redeliveries of one delivery arrive together and redelivering it would take the subscription past neither `webhook_backlog_deliveries` nor `webhook_backlog_bytes` (`events/redeliver-backlog`), the server MUST accept one with `202` and answer the other `409 conflict`.

**Tests:** `compliance/webhook-delivery.test.ts › queues one transition when a redelivery is requested twice at once, and records one audit entry`.

### `events/redeliver-fresh-cycle`

When a receiver answers every attempt of a redelivered delivery with a retryable failure, the server MUST make eight attempts after the redelivery before it records the delivery `failed` again.

**Tests:** `compliance/webhook-history.test.ts › starts a fresh cycle of attempts on redelivery`.

### `events/redeliver-audit`

When the server accepts a redelivery, the server MUST record a `webhook.delivery.redeliver` entry with `resource_type` `webhook_delivery`, the delivery's id as `resource_id` and the subscription's id as `details.webhook_id`.

**Tests:** `compliance/webhooks.test.ts › redelivers a retained failed delivery to the current address with stable identity`.

### `events/redeliver-refused-no-audit`

If the server refuses or duplicates a redelivery, then the server MUST NOT record a `webhook.delivery.redeliver` entry for it.

**Tests:** `compliance/webhooks.test.ts › redelivers a retained failed delivery to the current address with stable identity`, `compliance/webhook-delivery.test.ts › refuses to redeliver a delivery that is pending, delivered or canceled with 409 conflict, where a failed one is accepted`, `› queues one transition when a redelivery is requested twice at once, and records one audit entry`.

### `events/redeliver-audit-fails`

If the server cannot record a redelivery's audit entry, then the server MUST leave the failed delivery unchanged.

**Tests:** `compliance/write-faults.test.ts › leaves the failed delivery unchanged, queues nothing and records nothing, and a retry is accepted`.

### `events/history-failed-kept`

While a `failed` delivery is within the effective audit retention, measured from its original `created_at`, the server MUST keep the frame and address it needs to be redelivered.

**Reason:** the effective retention is the `audit_retention_days` setting in `/config` where it is set, and a delivery's history follows it.

**Tests:** `compliance/webhook-history.test.ts › keeps a failed delivery within the audit retention redeliverable`.

### `events/history-pending-kept`

While a delivery is `pending`, the server MUST keep its frame and address whatever its age.

**Tests:** `compliance/webhook-history.test.ts › keeps a pending delivery whatever its age`.

### `events/history-clock-kept`

When a delivery is redelivered, the server MUST keep measuring its retention from its original `created_at`.

**Tests:** `compliance/webhook-history.test.ts › measures a redelivered delivery's retention from its original created_at`.

### `events/history-deleted`

When the `audit-cleanup` job runs, the server MUST remove from `GET /webhooks/{id}/deliveries` each delivery that is not `pending` and is older than the effective audit retention, measured from its original `created_at`.

**Tests:** `compliance/webhook-history.test.ts › deletes a delivery's history past the audit retention`.

### `events/redeliver-expired`

If a redelivery names a `failed` delivery older than the effective audit retention, then the server MUST answer `409 conflict`.

**Tests:** `compliance/webhook-history.test.ts › refuses to redeliver a failed delivery older than the audit retention`.

## Where a webhook may send

These rules hold where the instance does not allow private addresses, which is the default. An operator whose receivers run on a private network allows them by setting `allow_private_addresses` to `true` through `/config`, which asks for a recent sign-in (`instance/private-addresses-allowed`, `keys-and-oauth/step-up-recent`), and the run's own server sets it because every other fixture's receiver is on loopback. The address fixtures boot a server of their own that does not.

Wherever the contract calls an address not public, it means one that `events/address-private`, `events/address-ipv6-global`, `events/address-mapped` or `events/address-own-network` counts as not public.

### `events/address-private`

Where the instance does not allow private addresses, if `POST /webhooks` names a `url` whose host is an address that is not public, including loopback, private, link-local, unique-local, carrier-grade NAT, unspecified, multicast, documentation, benchmarking, discard-only, dummy, segment-routing, local-use translation, 6to4 or Teredo addresses, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhook-addresses.test.ts › refuses a subscription naming a loopback, private or link-local address`, `› refuses a subscription naming a unique-local, carrier-grade NAT, unspecified or multicast address`.

### `events/address-name-refused`

Where the instance does not allow private addresses, if `POST /webhooks` names a `url` whose host is a name, and the server's lookup of the name finishes and finds any address that is not public, then the server MUST answer `400 validation_error`.

**Reason:** a subscription the server would refuse to deliver to at every attempt is better refused when it is registered than found later in the delivery log. Any address, not every address, because a delivery to a name with one public and one private address is refused as well. A receiver reached by a name on a Tailscale or home network resolves to a carrier-grade NAT or private address, so this is the refusal such a person meets first. A lookup that does not finish is `events/address-name-unresolved`, and the check at each attempt (`events/address-name-unsent`) still has the final say.

**Tests:** `compliance/webhook-addresses.test.ts › refuses a subscription whose host name resolves to an address that is not public, naming the setting`.

### `events/address-refusal-setting`

Where the instance does not allow private addresses, if the server answers `400 validation_error` to a `url` for an address that is not public, then the server MUST name `allow_private_addresses` in the error's `message`.

**Reason:** the caller reading the refusal is often the person who runs the instance, and the setting is the one thing that changes the answer.

**Tests:** `compliance/webhook-addresses.test.ts › refuses a subscription naming a loopback, private or link-local address`, `› refuses a subscription whose host name resolves to an address that is not public, naming the setting`.

### `events/address-name-unresolved`

Where the instance does not allow private addresses, if `POST /webhooks` names a `url` whose host is a name that does not resolve, or whose lookup, from the wait for a free lookup to its answer, takes longer than the registration limit of 3 seconds in total, then the server MUST answer `201`.

**Reason:** the receiver may not exist yet, and a lookup that fails or stalls at registration says nothing about the one that delivery makes. The check at each attempt (`events/address-name-unsent`) still has the final say, and the attempt records `The receiver could not be reached.` if it still fails.

**Tests:** `compliance/webhook-addresses.test.ts › accepts a name that does not resolve, which delivery looks up again`, `compliance/webhook-lookup-slots.test.ts › accepts a registration within its limit when it waits for a slot and then looks up`.

### `events/address-ipv6-global`

Where the instance does not allow private addresses, the server MUST treat a native IPv6 address as public only if it lies in `2000::/3` and its most specific entry in the IANA IPv6 Special-Purpose Address Registry, if any, marks it globally reachable.

**Reason:** the global unicast allocation contains special-purpose ranges, including both documentation blocks (`2001:db8::/32` and `3fff::/20`) and benchmarking (`2001:2::/48`). The `2001::/23` protocol allocation has globally reachable exceptions. 6to4 (`2002::/16`) and Teredo (`2001::/32`) are refused outright because an embedded IPv4 check alone does not establish the tunnel's route. The local-use NAT64 allocation (`64:ff9b:1::/48`) is not globally reachable regardless of its embedded address.

**Tests:** `compliance/webhook-addresses.test.ts › refuses non-global IPv6 and accepts global addresses and public IPv4 translations`, `› refuses special-purpose IPv6 %s at registration`, `› refuses special-purpose IPv6 at every delivery`.

### `events/address-mapped`

Where the instance does not allow private addresses, the server MUST judge an IPv4 address written in IPv4-compatible, IPv4-mapped or well-known NAT64 (`64:ff9b::/96`) form as the IPv4 address it carries.

**Tests:** `compliance/webhook-addresses.test.ts › refuses a subscription naming a loopback, private or link-local address`.

### `events/address-own-network`

Where the instance does not allow private addresses, the server MUST treat as not public every IPv6 address inside the prefix of an IPv6 address that it reads an active network interface of its machine as holding at the time the address is judged, counting a prefix shorter than 48 bits as 48 bits and one longer than 56 bits as 56 bits.

**Reason:** the devices on an IPv6 network usually have addresses in a public range, so only the prefix tells the server's own network from the rest of the internet. The 48 bits keep a tunnel with a short prefix from covering much of the internet, and the 56 bits cover the other networks behind a router whose provider gave it a prefix of that length. An IPv4 address is judged by its range alone, the machine's own included. In a container, the machine is the container.

**Tests:** `compliance/webhook-addresses.test.ts › refuses a subscription naming an address in the machine's own IPv6 network, and takes an IPv4 address the machine holds`, `compliance/destination-addresses.test.ts › refuses a destination written as an address in the machine's own IPv6 network while the switch is off`.

### `events/address-own-left-out`

Where the instance does not allow private addresses, if a name resolves to addresses that `events/address-own-network` counts as not public and to others, then the server MUST treat the name, wherever a rule speaks of what it resolves to or what a lookup of it finds, as though it led to the others alone.

**Reason:** a site on the server's own machine or network often has an IPv4 address and an IPv6 address under one name, and the IPv4 address still reaches it. An address among the others that is not public refuses the name as it refuses any name.

**Tests:** `compliance/webhook-addresses.test.ts › delivers to a name only at its addresses outside the machine's own IPv6 network, and sends nothing where none is left`.

### `events/address-own-only`

Where the instance does not allow private addresses, if every address a name resolves to is one that `events/address-own-network` counts as not public, then the server MUST treat the name as resolving to an address that is not public.

**Tests:** `compliance/webhook-addresses.test.ts › delivers to a name only at its addresses outside the machine's own IPv6 network, and sends nothing where none is left`, `compliance/blob-fetch.test.ts › fetches from a name, and follows a redirect to one, only at an address outside the machine's own IPv6 network`.

### `events/address-always-judged`

When the server fetches a file from an address that a caller names or a redirect leads to, or a client ID metadata document, the server MUST judge the address as it does where the instance does not allow private addresses, whatever `allow_private_addresses` says.

**Reason:** the setting lets an owner have the server send to receivers on their own network, and gives no reason to fetch what a caller or a page names from there.

**Tests:** `compliance/blob-fetch.test.ts › fetches from a name, and follows a redirect to one, only at an address outside the machine's own IPv6 network`, `compliance/client-document-limits.test.ts › is refused with 400 invalid_client while allow_private_addresses is true, and accepted while no interface is in that prefix`.

### `events/address-update`

Where the instance does not allow private addresses, if `PATCH /webhooks/{id}` names a `url` whose host is an address that is not public, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhook-addresses.test.ts › refuses to point a subscription at an address that is not public, leaving the stored url`.

### `events/address-name-update`

Where the instance does not allow private addresses, if `PATCH /webhooks/{id}` names a `url` whose host is a name, and the server's lookup of the name finishes and finds any address that is not public, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/webhook-addresses.test.ts › refuses to point a subscription at an address that is not public, leaving the stored url`.

### `events/address-name-unsent`

Where the instance does not allow private addresses, if a subscription's `url` names a host that resolves, at the attempt, to any address that is not public, then the server MUST NOT contact it.

**Reason:** a name that resolved to a public address at registration can resolve to a private one later.

**Tests:** `compliance/webhook-addresses.test.ts › sends nothing to a name that resolves to loopback, records why, and gives up at once`.

### `events/address-name-recorded`

Where the instance does not allow private addresses, if a subscription's `url` names a host that resolves to any address that is not public, then the server MUST record `The receiver's address is not public.` as the delivery's `error`.

**Tests:** `compliance/webhook-addresses.test.ts › sends nothing to a name that resolves to loopback, records why, and gives up at once`.

### `events/address-name-failed`

Where the instance does not allow private addresses, if a subscription's `url` names a host that resolves, at the attempt, to any address that is not public, then the server MUST record the delivery `failed` at that attempt.

**Reason:** the refusal is the instance's own rule, not the receiver's answer, so a later attempt would meet it again and the delivery would show `pending` for hours while it did. A redelivery sends it again once the name or the setting has changed.

**Tests:** `compliance/webhook-addresses.test.ts › sends nothing to a name that resolves to loopback, records why, and gives up at once`.

### `events/address-resolved-once`

Where the instance does not allow private addresses, the server MUST connect to the address it checked and not resolve the name again.

**Reason:** a second resolution could move the connection to an address that is not public.

**Tests:** `compliance/webhook-resolution.test.ts › connects to the address it checked and does not resolve the name again`.

## When delivery starts

### `events/webhook-position-created`

When the server creates its database, the server MUST establish the webhook scheduling position at zero before any event can commit.

**Tests:** `compliance/webhook-schedule-gap.test.ts › starts scheduling after a fresh control-only instance writes its first event`.

### `events/webhook-starts-after-creation`

When a subscription is registered, the server MUST NOT deliver an event written before it.

**Reason:** a subscription receives no earlier events merely because scheduling lagged.

**Tests:** `compliance/webhook-delivery.test.ts › sends a subscription no event written before it was registered`.

### `events/schedule-fails-visibly`

If the server cannot account for which events it has already queued webhook deliveries for, because that point is ahead of the event log, missing, behind the oldest event the log retains, or crosses an event the log lacks, then the server MUST report an unhandled fault and queue no delivery for any event written after that point.

**Reason:** a gap the server cannot account for would otherwise skip events that fan out without saying so. A report of an unhandled fault is its log line `Unhandled error`, its entry in what needs the owner's attention (`instance/attention-fault`) and its exception in error tracking, as `errors/client-closed-request` describes for a request. Once the position can be accounted for, the server queues what lies past it.

**Tests:** `compliance/webhook-schedule-gap.test.ts › reports a place the log cannot account for as an unhandled fault, and queues nothing past it`.

### `events/webhook-bulk-backlog`

When an ordinary write follows a bulk write of 50,000 items with fan-out disabled on an otherwise idle server using the default housekeeping cadence, with one eligible webhook subscription, no other pending fan-out work and a promptly responsive receiver, the server MUST deliver that ordinary write's event to that receiver within five seconds.

**Reason:** events that do not fan out must not consume successive scheduling runs before an event that does fan out can be reached; their payloads are not inspected by webhook scheduling because they cannot create deliveries.

**Tests:** `compliance/webhook-bulk-backlog.test.ts › delivers the next fan-out within ordinary latency after 50,000 bulk items`.

## Real conditions

### `events/receiver-isolation`

While other subscriptions have receivers that do not answer, the server MUST start a healthy subscription's due delivery without waiting for those attempts to finish whenever the limits of `events/delivery-maker-share`, `events/delivery-maker-free`, `events/delivery-maker-headroom` and `events/delivery-maker-isolation` permit its attempt to start.

**Reason:** a subscription has one attempt in flight (`events/attempt-one-in-flight`), so a slow receiver holds only its own subscription's turn. Those limits hold a delivery back only for its maker's share of the 64 attempts the server runs at once and for that total, so a healthy subscription whose maker is within its share waits only while 64 attempts are in flight.

**Tests:** `compliance/webhook-delivery.test.ts › delivers promptly while eight other subscriptions never answer`.

### `events/delivery-maker-share`

While a subscription of another maker has a delivery due, the server MUST NOT start a delivery attempt for a maker that already has 8 or more attempts in flight.

**Reason:** a maker's receivers that answer slowly or never would otherwise take every slot the server has for attempts and delay every other maker's deliveries by the time an attempt takes to end. Attempts already in flight finish; the rule limits only what starts.

**Tests:** `compliance/webhook-delivery.test.ts › starts no ninth attempt of one maker while another maker's delivery is due`.

### `events/delivery-maker-free`

While no subscription of another maker has a delivery due, the server MUST start a due delivery of a maker that already has 8 or more attempts in flight whenever fewer than 56 attempts are in flight.

**Reason:** the share of `events/delivery-maker-share` protects a maker from the others and does not hold a maker back when no other maker waits.

**Tests:** `compliance/webhook-delivery.test.ts › lets a maker no other maker waits behind hold more than eight attempts in flight`.

### `events/delivery-maker-headroom`

While a maker has 8 or more delivery attempts in flight, the server MUST NOT start a further attempt for that maker whenever 56 or more attempts are in flight.

**Reason:** a maker alone holds at most 56 of the 64 attempts. The 8 attempts left over serve the first 8 attempts of the makers whose deliveries fall due later, in total and not for each maker. Attempts already in flight finish.

**Tests:** `compliance/webhook-delivery.test.ts › starts a later maker's delivery at once while one maker holds every attempt it may`.

### `events/delivery-maker-isolation`

While the subscriptions of one maker have receivers that do not answer, the server MUST start a due delivery of another maker's subscription without waiting for those attempts to finish whenever that other maker has fewer than 8 attempts in flight and fewer than 64 attempts are in flight.

**Reason:** the 8 attempts that the one maker leaves free are shared by every later maker. Once they are in flight, a delivery of a further maker starts when an attempt ends.

**Tests:** `compliance/webhook-delivery.test.ts › delivers promptly to a second maker while one maker's subscriptions never answer`, `compliance/webhook-delivery.test.ts › starts a later maker's delivery at once while one maker holds every attempt it may`, `compliance/webhook-delivery.test.ts › starts a third maker's delivery only when an attempt ends once two makers hold every attempt`.

### `events/lookup-maker-isolation`

While the subscriptions of one maker name hosts whose lookups do not finish, the server MUST look up the host name of a due delivery of another maker's subscription, and start that delivery, without waiting for those lookups to end.

**Reason:** a lookup that has not finished keeps its thread until the system resolver returns, after the server has stopped waiting for it, so a bound on lookups is needed. Giving each maker, and each kind of caller, its own share of lookups means one maker's name server that never answers uses only that maker's share. A maker's lookups cannot fill the pool that every maker's deliveries share, because a maker holds at most its own share, and `events/lookup-pool-uncharged` covers the pool being full of other makers' lookups.

**Tests:** `compliance/webhook-lookup-slots.test.ts › delivers to a maker whose host name resolves while another maker's lookups do not finish`.

### `events/lookup-limit-starts-at-slot`

When a delivery's lookup is given a slot, the server MUST allow that lookup 3 seconds from the moment of the slot, however long the delivery waited for the slot.

**Reason:** the time a delivery waited for a slot is not time its receiver's name took. A lookup that finishes within 3 seconds of getting a slot must not be recorded as `The receiver could not be reached.` because other makers' lookups came free in the meantime and woke the delivery early.

**Tests:** `compliance/webhook-lookup-slots.test.ts › delivers to a healthy maker without a failed attempt while another maker's lookups end and free their slots`.

### `events/lookup-share-defers`

If a due delivery has waited 3 seconds for a lookup slot and lookups under way for its maker then hold all 4 slots of that maker's share, then the server MUST leave the delivery due with its count of attempts unchanged.

**Reason:** a maker's share counts its lookups under way, never its deliveries waiting for a slot. The delivery was not tried, so recording the receiver as unreachable would spend one of the eight attempts of a healthy receiver and, after about 5.4 hours, end the delivery as `failed`. The server offers the delivery a lookup again when one of that maker's lookups ends, and `events/lookup-share-ends` ends the wait if none does.

**Tests:** `compliance/webhook-lookup-slots.test.ts › leaves a delivery due, with no attempt spent, when its maker has no lookup slot free`.

### `events/lookup-share-ends`

If a due delivery has been left due under `events/lookup-share-defers` for 10 seconds, and its next attempt has waited 3 seconds for a lookup slot while lookups under way for its maker hold all 4 slots of that maker's share, then the server MUST count that attempt as one that could not reach the receiver, and record `The receiver could not be reached.`

**Reason:** a lookup that never returns would otherwise leave the delivery due for ever, with no attempt spent and no end at `failed`. Four lookups under way for one maker are that maker's own doing, so counting the attempt puts the delivery on its retry schedule, which ends it. Until then the server does not offer the delivery a lookup again unless one of that maker's lookups ends.

**Tests:** `compliance/webhook-lookup-slots.test.ts › counts an attempt for a delivery that has had no lookup slot for 10 seconds, and offers it none meanwhile`.

### `events/lookup-pool-uncharged`

While a due delivery waits for a lookup slot and lookups under way for its maker hold fewer than 4 slots, the server MUST keep the delivery waiting, with its count of attempts unchanged and with no limit on the wait.

**Reason:** the delivery then waits only for the pool that deliveries share, which other makers' lookups fill, however many of its maker's deliveries wait with it. The maker did nothing to cause the wait, so recording the receiver as unreachable would spend an attempt of a healthy receiver for what other makers did. The server stops waiting for a lookup 3 seconds after it gets a slot, and the slot comes back when the system resolver returns, so the pool moves and the wait ends.

**Tests:** `compliance/webhook-lookup-slots.test.ts › leaves every delivery of a healthy maker uncharged while other makers hold every slot of the shared pool, more of them than its share`.

### `events/lookup-pool-fair`

When a slot of the pool that deliveries share comes free and the deliveries of more than one maker wait for it, the server MUST give the slot to the delivery of the next maker in turn whose lookups under way hold fewer than 4 slots, and within a maker to its oldest waiting delivery.

**Reason:** a maker with many deliveries waiting must not keep another maker's one delivery behind all of them. Taking makers in turn bounds how long any maker waits by the number of makers waiting, not by how many deliveries any of them has.

**Tests:** `compliance/webhook-lookup-slots.test.ts › serves the makers waiting for the shared pool in turn, oldest first within each maker`.

## The audit log

`GET /audit` lists what the server recorded about the writes the events above announce, and about the exports it accepts.

Each entry names what it records in `action`. The first table gives the `action` of each write the audit log records for items, edges, views, folders, types, sources, keys, settings, webhooks, connectors, exports and tables, and of each job the server runs on itself. The second table gives the `action` of a sign-in, of an OAuth client, grant or token, and of the owner's setup code and password change. Each row gives the `kind` that `events/audit-kind` sorts the action under. The server records further entries, among them those for the owner's profile, passkeys and password recovery, a setup ticket, a revoked token, a replayed code and any other change to a client or grant; their actions are not part of the contract, and `events/audit-kind` sorts them by the part before their first period.

| Action                       | Written when                                                                    | Kind           |
| ---------------------------- | ------------------------------------------------------------------------------- | -------------- |
| `item.create`                | A write creates an item.                                                        | `data`         |
| `item.update`                | A write changes an item.                                                        | `data`         |
| `item.tag`                   | A tag operation adds tags to an item.                                           | `data`         |
| `item.untag`                 | A tag operation removes a tag from an item.                                     | `data`         |
| `item.tags.replace`          | A tag operation replaces the tags of an item.                                   | `data`         |
| `extension.set`              | A write sets an extension namespace of an item.                                 | `data`         |
| `extension.delete`           | A write deletes an extension namespace of an item.                              | `data`         |
| `item.transition`            | A transition moves an item to another state.                                    | `data`         |
| `item.delete`                | A delete moves an item to the bin.                                              | `data`         |
| `items.trash`                | A request moves items to the bin by their IDs.                                  | `data`         |
| `items.trash_named`          | A request moves only the items it names to the bin.                             | `data`         |
| `item.restore`               | A restore takes an item out of the bin.                                         | `data`         |
| `item.purge`                 | A purge destroys an item.                                                       | `data`         |
| `items.bulk`                 | A write of `POST /items/bulk` commits an entry or an atomic page.               | `data`         |
| `items.tombstones`           | A request settles the tombstones of a source's items.                           | `data`         |
| `view.create`                | A write creates a view.                                                         | `data`         |
| `view.update`                | A write changes a view.                                                         | `data`         |
| `view.delete`                | A write deletes a view.                                                         | `data`         |
| `folder.create`              | A write creates a folder.                                                       | `access`       |
| `folder.update`              | A write changes a folder.                                                       | `access`       |
| `folder.revoke`              | A write revokes a folder.                                                       | `access`       |
| `edge.create`                | A write creates an edge.                                                        | `data`         |
| `edge.update`                | A write changes an edge.                                                        | `data`         |
| `edge.delete`                | A write deletes an edge.                                                        | `data`         |
| `edges.bulk`                 | A write of `POST /edges/bulk` commits an entry or an atomic page.               | `data`         |
| `rows.write`                 | A batch changes the rows of a table.                                            | `data`         |
| `rows.undo`                  | An undo puts back the rows a batch changed.                                     | `data`         |
| `type.register`              | A write registers a type.                                                       | `data`         |
| `type.replace`               | A write replaces a type.                                                        | `data`         |
| `type.delete`                | A write deletes a type.                                                         | `data`         |
| `type.icon.set`              | The owner sets the icon of a type.                                              | `data`         |
| `type.icon.clear`            | The owner clears the icon of a type.                                            | `data`         |
| `edge_type.register`         | A write registers an edge type.                                                 | `data`         |
| `edge_type.update`           | A write changes an edge type.                                                   | `data`         |
| `edge_type.delete`           | A write deletes an edge type.                                                   | `data`         |
| `source.update`              | A write changes a source.                                                       | `data`         |
| `export.run`                 | The server accepts an export.                                                   | `data`         |
| `restore_archive`            | The owner restores an archive.                                                  | `data`         |
| `blob.upload`                | A caller uploads a blob.                                                        | `data`         |
| `blob.fetch`                 | A caller, or an MCP tool, asks for a file from a web address, fetched or not.   | `data`         |
| `items.bulk_action`          | A bulk action is queued.                                                        | `data`         |
| `items.bulk_action.chunk`    | A bulk action commits a chunk.                                                  | `data`         |
| `items.bulk_action.cancel`   | A queued bulk action is cancelled.                                              | `data`         |
| `key.create`                 | A key is created.                                                               | `access`       |
| `key.update`                 | A key is changed.                                                               | `access`       |
| `key.revoke`                 | A key is revoked.                                                               | `access`       |
| `owner.claimed`              | The owner claims the instance.                                                  | `access`       |
| `instance.update.started`    | An update of the server starts.                                                 | `access`       |
| `instance.clock.confirmed`   | The server's clock is confirmed as the trusted time.                            | `access`       |
| `config.update`              | A write changes the instance's configuration.                                   | `settings`     |
| `webhook.create`             | A webhook is created.                                                           | `settings`     |
| `webhook.update`             | A webhook is changed.                                                           | `settings`     |
| `webhook.delete`             | A webhook is deleted.                                                           | `settings`     |
| `webhook.secret.replace`     | A webhook's signing secret is replaced.                                         | `settings`     |
| `webhook.delivery.redeliver` | A failed delivery is queued again.                                              | `settings`     |
| `connector.register`         | A connector is registered.                                                      | `settings`     |
| `connector.delete`           | A connector is deleted.                                                         | `settings`     |
| `connector.mapping_change`   | A plugin connector's mapping is saved.                                          | `settings`     |
| `connector.rewrite_request`  | A rewrite of a plugin connector's items is asked for.                           | `settings`     |
| `connector.rewrite_done`     | A plugin's connector clears the rewrite it carried out.                         | `settings`     |
| `connector_state.delete`     | A connector's state is deleted.                                                 | `settings`     |
| `inbound_endpoint.create`    | An inbound endpoint is created.                                                 | `settings`     |
| `inbound_endpoint.retire`    | An inbound endpoint is retired.                                                 | `settings`     |
| `backup_folder.adopt`        | A caller with `backups.manage` adopts the backup folder.                        | `settings`     |
| `cloud.link_start`           | A link to Marfa Cloud starts.                                                   | `settings`     |
| `cloud.linked`               | Marfa Cloud approves a link.                                                    | `settings`     |
| `cloud.link_failed`          | A link to Marfa Cloud is denied, expires or is refused.                         | `settings`     |
| `cloud.sign_in_address_move` | The server moves the sign-in address to or back from the Cloud address.         | `settings`     |
| `cloud.unlink`               | A link to Marfa Cloud ends, is cancelled or is ended on Marfa Cloud.            | `settings`     |
| `items.trash_purged`         | The trash retention job purges items that stayed in the bin past the retention. | `housekeeping` |
| `items.feed_expired`         | The feed expiry job moves expired feed items to the bin.                        | `housekeeping` |
| `item.versions_thinned`      | The version thinning job removes versions of an item.                           | `housekeeping` |
| `item.enrich`                | The enrichment sweep writes what it read from a file to an item.                | `housekeeping` |
| `keys.purged`                | The credential clean-up removes keys revoked long ago.                          | `housekeeping` |
| `blob.purge`                 | The blob orphan sweep purges a blob no item holds.                              | `housekeeping` |
| `blob.copy_struck`           | The server strikes a copy of a blob that a store lost or damaged.               | `housekeeping` |
| `blob.copy_found`            | The server finds a blob's last copy whole in its store, and records it again.   | `housekeeping` |
| `blob.copy_dropped`          | A caller with `blobs.manage` drops a blob's copy from a store.                  | `housekeeping` |
| `blob.copy_replicated`       | The server places a copy of a blob in another store.                            | `housekeeping` |
| `auth.grants.purged`         | The credential clean-up removes grants withdrawn long ago.                      | `housekeeping` |
| `auth.grant.retired`         | The credential clean-up retires a grant left idle.                              | `housekeeping` |
| `auth.clients.purged`        | The credential clean-up removes idle OAuth clients that registered themselves.  | `housekeeping` |

The actions of a sign-in, an OAuth client, a grant, a token and the owner's account:

| Action                          | Written when                                                    | Kind     |
| ------------------------------- | --------------------------------------------------------------- | -------- |
| `auth.sign_in.success`          | A sign-in succeeds.                                             | `access` |
| `auth.sign_in.failed`           | A sign-in is refused.                                           | `access` |
| `auth.sign_in.ended`            | A sign-in ends.                                                 | `access` |
| `auth.client.created`           | An OAuth client registers.                                      | `access` |
| `auth.device_code.issued`       | A device code is issued.                                        | `access` |
| `auth.code.issued`              | An authorization answers with a code.                           | `access` |
| `auth.scopes.narrowed`          | An authorization is narrowed to the scopes that can be granted. | `access` |
| `auth.grant.created`            | An approval makes a grant.                                      | `access` |
| `auth.grant.reused`             | A standing consent covers an authorization.                     | `access` |
| `auth.grant.revoked`            | A grant is revoked.                                             | `access` |
| `auth.token.issued`             | A token is issued.                                              | `access` |
| `auth.refresh.replayed`         | A refresh token that was used is presented again.               | `access` |
| `owner.password.changed`        | The owner changes the password.                                 | `access` |
| `instance.setup_code.issued`    | A setup code is issued.                                         | `access` |
| `instance.setup_code.exchanged` | A setup code is exchanged for a setup session.                  | `access` |

### `events/audit-action-names`

When the server records an audit entry for a write or a job in the first table, the server MUST give the entry the `action` the table names for it.

**Reason:** a client filters `GET /audit` by `action` (`events/audit-filter`), and a second server that names an action otherwise answers a different log.

**Tests:** `compliance/audit.test.ts › records a write with the acting key, the resource and the action`, `› filters by action and resource type with an excluded control`, `› records export.run before the export's stream begins, and none for an export it refuses`, `compliance/audit-actions.test.ts › names each write of an item with the action the table gives it`, `› names a transition and a bulk write with the action the table gives it`, `› names each write of an edge and of an edge type with the action the table gives it`, `› names each write of a type with the action the table gives it`, `› names the writes of a key and of a webhook with the action the table gives it`, `› names the writes of a connector and of an upload with the action the table gives it`, `› names a batch of rows and its undo with the action the table gives it`, `› names an export with the action the table gives it`, `compliance/audit-housekeeping-actions.test.ts › names the enrichment sweep's write of a file item item.enrich, as housekeeping`, `› names the thinning job's removal of versions item.versions_thinned, as housekeeping`, `compliance/type-icons.test.ts › records the owner's icon change in the audit log`, `compliance/audit-jobs.test.ts › records the enqueue and each committed chunk of a job, and nothing for a dry run`, `› records the cancellation of a queued job, and none for a cancel that changes nothing`, `compliance/credential-audit.test.ts › is in the audit log when the inactivity retirement retires a grant`, `› is in the audit log as keys.purged when the clean-up removes a key revoked long ago`, `› is in the audit log as auth.clients.purged when the clean-up removes a client that holds no grant`, `› is in the audit log as auth.grants.purged when the clean-up removes a grant revoked long ago`, `compliance/mcp-instance.test.ts › records instance.clock.confirmed for a confirmation through the tool and through POST /clock/confirm, with the key that confirmed it`, `compliance/mcp-file-acts.test.ts › records an adopt from the API and from the tool as backup_folder.adopt, of kind settings`.

### `events/audit-account-action-names`

When the server records an audit entry for a sign-in, an OAuth client, grant or token, or the owner's setup code or password change, the server MUST give the entry the `action` the second table names for it.

**Reason:** a client filters `GET /audit` by `action` (`events/audit-filter`) to find a sign-in or a grant, and the credential chapters cite these names.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when a consent, a token and a grant's revocation answer`, `› is in the audit log when a client's registration answers`, `› is in the audit log when an authorization answers with a code`, `› is in the audit log when a password sign-in answers`, `› names the owner as the resource of a sign-in and its refusal, and the sign-in as the resource of its end`, `› is in the audit log when a request a standing consent covers answers with a code`, `› is in the audit log when the refusal of a replayed refresh token answers`, `› is in the audit log when an authorization narrowed to what can be granted answers`, `compliance/sign-in-door-limits.test.ts › issues every device code from every address, records ten in fifteen minutes, and counts the rest on the newest record`, `compliance/owner.test.ts › replaces unclaimed setup proof on restart`, `compliance/owner-pages.test.ts › records a change in the audit log`.

### `events/audit-records-write`

When a credential's write commits, other than a connector's heartbeat, run report, hold, hold release, state write or agreement write, a folder-copy status report (`PUT /folders/{id}/status`), or an inbound delivery's receipt or handled mark, the server MUST record an entry at `GET /audit` naming the credential as `key_id` (the sign-in ID `GET /grants` lists for an app, `owner:<session ID>` for an owner browser session, `local:process` for the private local process), the `action`, the `resource_type`, the `resource_id` and the `details`.

**Tests:** `compliance/audit.test.ts › records a write with the acting key, the resource and the action`, `compliance/edge-events.test.ts › audit log records edge mutations with edge_id in resource_id`, `compliance/audit-app-id.test.ts › records an app's writes under its sign-in ID across a refresh`.

### `events/audit-server-writes`

When the server records an audit entry for a write of its own, with no credential behind it, the server MUST give the entry `key_id` `null`.

**Tests:** `compliance/audit-server-writes.test.ts › records the server's own writes with no key`.

### `events/audit-readable`

When the server answers a write with success, the server MUST already list the write's entry at `GET /audit`.

**Tests:** `compliance/audit.test.ts › records a write with the acting key, the resource and the action`, `› exposes each committed best-effort entry immediately with one operation context`.

### `events/audit-insert-fails`

If the server cannot record a write's audit entry, then the server MUST roll the write and its events back.

**Reason:** a change nobody can account for is worse than a refused one.

**Tests:** `compliance/write-faults.test.ts › is rolled back with its events, answers 500, and leaves the write after it to land`, `compliance/write-faults.test.ts › rolls back an entry of a page under atomic: false and reports it errored, while the entries around it land`.

### `events/audit-no-secrets`

The server MUST NOT put a credential value, a password, a verification identifier, an authorization code, a private signing key or a session cookie value in an audit entry's `details`.

**Tests:** `compliance/audit.test.ts › keeps every credential value out of the entries a key's and a webhook's writes leave`.

### `events/audit-atomic-page`

When an atomic bulk page commits, the server MUST record one `items.bulk` entry for the page rather than one for each of its entries.

**Tests:** `compliance/audit.test.ts › records one summary entry for an atomic bulk page, and none for a page that rolled back`.

### `events/audit-atomic-counts`

When the server records an atomic bulk page, the server MUST give the entry's `details` the page's `total`, `created`, `updated`, `skipped` and `errored` counts.

**Tests:** `compliance/audit.test.ts › records one summary entry for an atomic bulk page, and none for a page that rolled back`.

### `events/audit-atomic-rolled-back`

If an atomic bulk page rolls back, then the server MUST NOT record an entry for it.

**Tests:** `compliance/audit.test.ts › records one summary entry for an atomic bulk page, and none for a page that rolled back`.

### `events/audit-best-effort-entry`

When a best-effort bulk page commits an entry, the server MUST record an entry whose `details` carry the `operation_id` all the page's entries share and the entry's `index` in the request.

**Tests:** `compliance/audit.test.ts › exposes each committed best-effort entry immediately with one operation context`, `› records no entry for a best-effort entry that was skipped or refused`.

### `events/audit-best-effort-none`

When a best-effort bulk entry is skipped or refused, the server MUST NOT record an entry for it.

**Tests:** `compliance/audit.test.ts › records no entry for a best-effort entry that was skipped or refused`, `› exposes each committed best-effort entry immediately with one operation context`.

### `events/audit-best-effort-kept`

When a later entry of a best-effort page is refused, the server MUST keep the audit entries of the earlier entries it wrote.

**Tests:** `compliance/audit.test.ts › exposes each committed best-effort entry immediately with one operation context`.

### `events/audit-job-enqueue`

When a bulk action is queued, the server MUST record an `items.bulk_action` entry with `details` naming the `sub_action`, the `matched` count and the `job_id`.

**Tests:** `compliance/audit-jobs.test.ts › records the enqueue and each committed chunk of a job, and nothing for a dry run`.

### `events/audit-job-dry-run`

When a bulk action runs with `dry_run`, the server MUST NOT record an entry for it.

**Tests:** `compliance/audit-jobs.test.ts › records the enqueue and each committed chunk of a job, and nothing for a dry run`.

### `events/audit-job-chunk`

When a bulk-action job commits a chunk of items, the server MUST record an `items.bulk_action.chunk` entry for it, whose chunks together walk the matched items from the first to the last once.

**Tests:** `compliance/audit-jobs.test.ts › records the enqueue and each committed chunk of a job, and nothing for a dry run`.

### `events/audit-job-cancel`

When a cancel of a queued bulk-action job changes its status, the server MUST record an `items.bulk_action.cancel` entry for it.

**Tests:** `compliance/audit-jobs.test.ts › records the cancellation of a queued job, and none for a cancel that changes nothing`.

### `events/audit-job-cancel-noop`

When a cancellation of a bulk-action job changes nothing, the server MUST NOT record an entry for it.

**Tests:** `compliance/audit-jobs.test.ts › records the cancellation of a queued job, and none for a cancel that changes nothing`.

### `events/audit-housekeeping-run`

When a caller authorized by `instance.maintain` or local authority runs a housekeeping job with `POST /housekeeping/{name}/run`, the server MUST NOT record an audit entry for the request.

**Tests:** `compliance/audit-jobs.test.ts › is not written to by POST /housekeeping/{name}/run, which runs a job the manager named`.

### `events/audit-export`

When the server accepts an export, the server MUST record an `export.run` entry with `resource_type` `export` and `details.format` before it begins the response's stream.

**Reason:** an export is a bulk extraction of the instance, so the record exists whether or not the stream that follows completes.

**Tests:** `compliance/audit.test.ts › records export.run before the export's stream begins, and none for an export it refuses`.

### `events/audit-export-refused`

If the server refuses an export, then the server MUST NOT record an `export.run` entry for it.

**Reason:** the entry represents an extraction attempt that was accepted.

**Tests:** `compliance/audit.test.ts › records export.run before the export's stream begins, and none for an export it refuses`.

### `events/audit-export-contention`

If the server cannot record an export's `export.run` entry because the write lock is held, then the server MUST answer `503 write_contention` before it begins the stream.

**Tests:** `compliance/write-contention.test.ts › refuses an export with 503 before its stream starts, and records nothing of it`.

### `events/audit-sign-in-owner`

When the server records a password sign-in or the refusal of one, the server MUST name `resource_type` `owner`.

**Tests:** `compliance/credential-audit.test.ts › names the owner as the resource of a sign-in and its refusal, and the sign-in as the resource of its end`.

### `events/audit-sign-in-ended`

When the server records the end of a browser session, the server MUST name `resource_type` `sign_in`.

**Tests:** `compliance/credential-audit.test.ts › names the owner as the resource of a sign-in and its refusal, and the sign-in as the resource of its end`.

### `events/audit-filter`

The server MUST filter `GET /audit` by `action`, `resource_type` and `resource_id`.

**Tests:** `compliance/audit.test.ts › filters by action and resource type with an excluded control`, `› records a write with the acting key, the resource and the action`.

### `events/audit-kind`

The server MUST filter `GET /audit` by `kind`, which sorts every entry into one of `access`, `data`, `settings` or `housekeeping` from its `action`, as the two tables of audit actions give, and by the part of the `action` before its first period for an action the tables do not list: `access` for `auth`, `owner`, `key`, `keys`, `instance`, `profile` and `folder`, `settings` for `config`, `cloud`, `webhook`, `connector`, `connector_state`, `inbound_endpoint` and `backup_folder`, and `data` for the rest, so that each entry is of exactly one kind.

**Reason:** `kind` lets a reader ask for one area of activity at a time. `access` holds sign-ins, accounts, keys, folders and the owner's profile; `settings` holds configuration, the link to Marfa Cloud, webhooks, connectors and the backup folder; `housekeeping` holds what Marfa does on its own; `data` holds the rest.

**Tests:** `compliance/audit.test.ts › sorts entries by kind, each into exactly one`.

### `events/audit-kind-invalid`

If `kind` is not one of `access`, `data`, `settings` or `housekeeping`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/audit.test.ts › refuses a kind it does not sort by`.

### `events/audit-search`

The server MUST filter `GET /audit` by `q` to the entries that hold every word of `q`, in any order and ignoring ASCII case, in their action, resource type, resource ID, key ID, client address or details.

**Tests:** `compliance/audit.test.ts › searches by every word, ignoring case and order`.

### `events/audit-bounds`

The server MUST bound `GET /audit` by `created_after` and `created_before`, both exclusive of an entry's own instant.

**Tests:** `compliance/audit.test.ts › bounds by created_after and created_before, both exclusive`.

### `events/audit-bound-precision`

The server MUST read a bound written at any precision as the instant it names.

**Tests:** `compliance/audit.test.ts › reads a bound at any precision, and refuses one that is not an instant`.

### `events/audit-bound-invalid`

If `created_after` or `created_before` is not an instant, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/audit.test.ts › reads a bound at any precision, and refuses one that is not an instant`.

### `events/audit-paged`

When `limit` cuts the audit listing short, the server MUST answer a `next_cursor` that, followed, reaches every entry once.

**Tests:** `compliance/audit.test.ts › paginates with a cursor and delivers every entry once`.

### `events/audit-limit-default`

When `GET /audit` names no `limit`, the server MUST answer the page that a `limit` of 50 answers.

**Tests:** `compliance/page-limits.test.ts › $door answers its default page where it names no limit`.

### `events/audit-limit-bounds`

If `GET /audit` names a `limit` that is not a whole number of 1 to 200, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`, `› $door takes its largest page and refuses a limit past it or a fraction`.

### `events/audit-newest-first`

The server MUST list audit entries newest first.

**Tests:** `compliance/audit.test.ts › lists newest first`.

### `events/audit-needs-read`

If a credential without `audit.read` sends `GET /audit`, then the server MUST answer `403 forbidden`, before it checks the query.

**Tests:** `compliance/audit.test.ts › refuses a key without audit.read`, `› lists newest first`.

### `events/audit-undeclared-key`

If `GET /audit` names a query key the operation does not declare, then the server MUST answer `400 validation_error` with the key in `details.unknown_parameters`.

**Reason:** an undeclared bound answered with the whole trail would read exactly like a time range that matched every entry.

**Tests:** `compliance/audit.test.ts › refuses an undeclared bound rather than answering the whole trail`.

### `events/audit-unauthenticated`

If `GET /audit` carries no credential, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/audit.test.ts › refuses a request with no credential`.

### `events/audit-actor-snapshot`

When the server records an action by an authenticated sign-in, the server MUST retain the canonical sign-in ID, kind and readable name as the entry's `actor`, independently of later sign-in renaming or removal.

**Tests:** `compliance/audit.test.ts › records a write with the acting key, the resource and the action`.

### `events/audit-server-actor`

When the server records work performed without a request, the server MUST record the actor as `{ "kind": "server", "id": "server", "name": "Marfa" }`.

**Tests:** `compliance/audit-server-writes.test.ts › records the server's own writes with no key`.

### `events/audit-unknown-actor`

When a request has no authenticated sign-in, the server MUST record its actor as `null` rather than attribute it to a sign-in or to server-initiated work.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when the refusal of a failed sign-in answers`.
