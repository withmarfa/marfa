# Versions

An item carries a `version` that starts at 1 and moves with each write to its fields. The server keeps a snapshot of the item as it stood at each version it left, so that a write based on an earlier version is merged over what arrived since, or refused with a `409`.

## The version of an item

### `versions/update-step`

When `PATCH /items/{id}` names the version the item holds and carries `properties`, `tier`, `occurred_at`, `source_id` or a move to another type that changes the item, the server MUST answer `200` with the item at the next version.

**Tests:** `correctness/item-versioning.test.ts › version increments on update`, `› moves an item's tier on an update`, `› moves the version on an update of occurred_at, source_id or a type`.

### `versions/metadata-keeps-version`

When `POST /items/{id}/tags`, `PUT /items/{id}/tags` or `PUT /items/{id}/extensions/{namespace}` writes an item, the server MUST NOT move its `version` or write a snapshot.

**Reason:** tags, metadata and extensions are not the item's content, so a writer of content is not told its base moved when they change.

**Tests:** `compliance/version-order.test.ts › leaves the item at its version and its history empty after a tag write, a tag replacement and an extension write`.

### `versions/refused-keeps-history`

If the server refuses `PATCH /items/{id}`, then the server MUST NOT write a snapshot.

**Tests:** `compliance/version-order.test.ts › leaves it after an update refused invalid_properties at the item's version, and writes a snapshot for the same update once valid`, `› leaves it after a stale update refused version_conflict, and writes a snapshot for a stale update that merges`.

### `versions/create-first-version`

When `POST /items` or an entry of `POST /items/bulk` creates an item, the server MUST give it `version` 1.

**Tests:** `compliance/version-order.test.ts › creates each item at version 1`.

### `versions/create-no-conflict`

If `POST /items` names `conflict`, then the server MUST answer `400 validation_error` naming it in `details.unknown_parameters`.

**Reason:** a create has no base to collide with, so it offers no resolution.

**Tests:** `compliance/version-order.test.ts › refuses conflict=auto on POST /items as an undeclared parameter and writes nothing`.

### `versions/update-unchanged`

When `PATCH /items/{id}` carries `properties`, `tier`, `occurred_at`, `source_id`, `edges`, `read_only_reason` or `retype: true` with the item's own type, and the item as the write would store it, with its edges, is the item as it stands, no source allow-list refuses the write (`items/source-allow-list-patch`) and no edge set named under `read_edges` refuses it (`edges/inline-read-stale`), the server MUST answer `200` with the item at the version it holds and `acknowledged: true`.

**Reason:** a write that changes nothing gives the item nothing a later writer could be stale against, so a repeated or retried save does not move its version.

**Tests:** `correctness/item-versioning.test.ts › answers an update whose properties are empty or equal to the item's as unchanged at the version held, and writes no version`, `› answers an update that carries only edges the item holds, or only the item's own type, as unchanged at the version held`, `compliance/connector-read-only.test.ts › advances the version on a change to the mark alone and leaves the fingerprint and last_activity_at as they were`.

### `versions/unchanged-stores-nothing`

When the server answers a write to an item with `acknowledged: true` because the write would leave the item as it stands, the server MUST leave the item's `version`, `updated_at` and history of snapshots as they were.

**Tests:** `correctness/item-versioning.test.ts › answers an update whose properties are empty or equal to the item's as unchanged at the version held, and writes no version`, `› answers an upsert of a natural key whose item would not change as unchanged at the version held, and writes no version`.

### `versions/unchanged-silent`

When the server answers a write to an item with `acknowledged: true` because the write would leave the item as it stands, the server MUST NOT announce an event for it.

**Reason:** a client that took in the item already holds what the event would carry, and a webhook receiver is not woken for nothing.

**Tests:** `sync/acknowledged.test.ts › answers an update, an upsert and a bulk entry that change nothing without announcing an event, and announces the same writes once they change something`.

### `versions/unchanged-upsert`

When `POST /items`, without `mode: create_only`, names a natural key that resolves an item, the item as the write would store it is the item as it stands, and no source allow-list (`types/source-allowlist`) refuses the item's source, the server MUST answer `200` with the item at the version it holds and `acknowledged: true`.

**Tests:** `correctness/item-versioning.test.ts › answers an upsert of a natural key whose item would not change as unchanged at the version held, and writes no version`.

### `versions/unchanged-as-stored`

When the server decides whether a write to an item leaves it as it stands, the server MUST compare the item as the write would store it, after defaults and normalization, with the item as it stands, and not the body the write was sent with.

**Reason:** two bodies that name one stored item are one write.

**Tests:** `correctness/item-versioning.test.ts › judges an update unchanged on the item it would store, not on the body it was sent`, `compliance/bulk.test.ts › reports an upsert entry whose item would not change skipped as unchanged, and counts and writes only the entries that change`.

### `versions/unchanged-after-version`

If `PATCH /items/{id}` names a version other than the item's and either names `version_match: exact` or carries a value that differs from that version's and equals the item's own, then the server MUST answer `409 version_conflict`, whether or not the item would change.

**Reason:** the version a writer names is asked before the write is judged against the item, so a stale writer is told it is stale.

**Tests:** `correctness/item-versioning.test.ts › asks an update's version before it finds the update unchanged`.

### `versions/unchanged-edges-applied`

When `PATCH /items/{id}` names `edges` that the item does not hold and the write would otherwise leave the item as it stands, the server MUST write those edges, leave the item's `version` as it was and answer without `acknowledged`.

**Reason:** the write changed the edges, which an item's version does not count (`versions/update-edges-only`).

**Tests:** `correctness/item-versioning.test.ts › applies the edges an update names that the item does not hold, and leaves an update whose edges it holds unchanged`.

### `versions/update-edges-only`

When `PATCH /items/{id}` names the version the item holds and carries only `edges`, the server MUST NOT advance the item's version.

**Reason:** an edge is not one of the item's own fields, and a version counts writes to those.

**Tests:** `correctness/item-versioning.test.ts › leaves the version, the item and the history where they were on an update that carries only edges or names the item's own type`.

### `versions/update-version-missing`

If `PATCH /items/{id}` names no `version`, then the server MUST answer `400 missing_required_field`.

**Reason:** an update that names no version cannot be told from a blind overwrite of whatever arrived since, which `PATCH /items/{id}` does not offer.

**Tests:** `correctness/item-versioning.test.ts › an update naming no version is refused`.

### `versions/update-version-invalid`

If `PATCH /items/{id}` names a `version` that is not a whole number of at least 0, then the server MUST answer `400 validation_error`.

**Tests:** `correctness/item-versioning.test.ts › refuses an update that names nothing to change, and one naming a version that is not a whole number of at least 0`.

### `versions/update-nothing`

If `PATCH /items/{id}` names none of `properties`, a non-empty `clear_properties`, a non-empty `edges`, `tier`, `occurred_at`, `source_id`, `read_only_reason` or `retype: true`, then the server MUST answer `400 validation_error`.

**Reason:** an empty `properties` is a write and an empty `edges` or `clear_properties` is not, so a body that names only a version and an empty list asks for nothing.

**Tests:** `correctness/item-versioning.test.ts › refuses an update that names nothing to change, and one naming a version that is not a whole number of at least 0`, `correctness/clear-properties.test.ts › refuses an empty clear_properties alone as a write of nothing`.

### `versions/update-race`

When two `PATCH /items/{id}` writes that name one version, name no `conflict=auto` and carry a change to the same property arrive together, the server MUST write one and answer the other `409 version_conflict`.

**Reason:** each write is judged against the item as it stands when it lands (`items/write-race`).

**Tests:** `correctness/item-versioning.test.ts › answers two updates naming one version with one 200 and one 409`.

### `versions/update-order`

When `PATCH /items/{id}` meets more than one of the answers this chapter gives it, the server MUST give the first in this order: a `conflict` other than `auto`; a missing `version`, or one that is not a whole number of at least 0; a body member the operation does not declare; a malformed id; an update naming nothing to change; `read_edges` that is malformed (`edges/inline-read-malformed`), or names an edge type that `edges` does not replace (`edges/inline-read-unreplaced`); an `occurred_at` that is not a time; an id no item holds, in the bin or of a type the credential may not read; no write on the item's type; a `type` other than the item's; a move to a type nothing registered; an item of a type nothing registered; an inline edge of an edge type nothing registered, a self-loop, `properties` the edge type refuses, a to item no item holds, in the bin or that the key may not read, or an endpoint type the edge type refuses; a failed exact version precondition; an edge set named under `read_edges` that is not the item's (`edges/inline-read-stale`); a `version` other than the item's where nothing writes the item; a `version` no snapshot the credential may read covers; a collision without `conflict=auto`; properties the merged result lacks; an inline edge that duplicates one the item holds, breaks a cardinality or closes a cycle.

**Reason:** the answers about the item itself, such as `404 item_not_found` and `409 type_mismatch`, come after the check for nothing to change and before the version is looked at. What an edge's own definition decides is asked before the version, and what depends on the edges the item holds after the merge, as `edges/inline-order` says.

**Tests:** `sync/conflict.test.ts › writes no copy where the resolution is refused after it, and writes it where the same write is not`, `compliance/version-order.test.ts › asks for the version before an undeclared body key`, `› asks for the version before the id`, `› asks for the version before whether the update names anything to change`, `› asks whether the id is well formed before whether the update names anything to change`, `› asks whether the update names anything to change before it looks the item up`, `› asks whether read_edges is well formed and names only an edge type the update replaces before whether occurred_at is a time`, `› asks whether the update names anything to change before whether read_edges names an edge type it replaces`, `› asks whether occurred_at is a time before it looks the item up`, `› asks whether the update names anything to change before the version`, `› looks the item up before it asks the version`, `› asks whether the key may write the item's type before it asks the version`, `› asks whether the type named is the item's before it asks the version`, `› asks whether a type to move to is registered before it asks the version`, `› asks whether a snapshot exists before it looks for a collision`, `› asks whether a snapshot exists before it judges the properties`, `› asks for a collision before it judges the properties, without conflict=auto`, `compliance/version-order.test.ts › asks whether conflict is a mode before it asks for the version`, `› answers unknown_type for an item whose type a forced delete removed before it asks the version, stale or current`, `› answers a snapshot the key may not read as ancestor_unavailable before it looks for a collision`, `compliance/edge-check-order.test.ts › answers a self-loop in an item write that names a stale version as a self-loop, and one that names no stale version the same`, `› answers a missing to item of an edge type with a required property as invalid properties in an item write that names a stale version`, `› answers an endpoint type the edge type refuses in an item write that names a stale version, and a duplicate or cycle only after the version`, `compliance/edge-inline-read.test.ts › answers a self-loop before a stale edge set named as read`, `› answers a stale edge set named as read before a cardinality the write breaks`, `› answers a stale edge set named as read before a collision, and under conflict=auto`.

## Snapshots and the history

### `versions/snapshot-written`

When the server advances an item's version, the server MUST record the item as it stood at the version it left as a snapshot under that version.

**Reason:** a merge needs the item as the writer read it, which the current item no longer holds.

**Tests:** `correctness/item-versioning.test.ts › updating an item creates a version snapshot`, `› multiple updates create multiple versions`, `› merges a stale write that collides on nothing, writes a snapshot of the item it merged over, and leaves the history as it was on one that collides`, `sync/conflict.test.ts › records the item the resolution moved on from, and gives the copy a history of its own`, `sync/idempotency.test.ts › a create naming a stale version on an existing item merges where nothing collides`.

### `versions/snapshot-fields`

When a credential sends `GET /items/{id}/versions`, the server MUST name in each snapshot the `type`, `tier`, `occurred_at` and `source_id` the item held at that version.

**Tests:** `correctness/item-versioning.test.ts › records the tier, own time, natural key and type the item had at each version`, `compliance/version-reach.test.ts › names the type each snapshot was written under`.

### `versions/history-list`

When a credential sends `GET /items/{id}/versions` for an item it may read, the server MUST answer `200` with a page in which each snapshot in `data` carries its `id`, the item's `id` as `item_id`, `version`, `properties`, `type`, `tier`, `occurred_at`, `source_id`, `writer` and `created_at`.

**Tests:** `correctness/item-versioning.test.ts › updating an item creates a version snapshot`, `› versions have correct item_id reference`, `› records the tier, own time, natural key and type the item had at each version`.

### `versions/history-ascending`

When a credential sends `GET /items/{id}/versions`, the server MUST list the snapshots oldest first.

**Tests:** `correctness/item-versioning.test.ts › multiple updates create multiple versions`, `compliance/version-reach.test.ts › pages the history and fills a page past what the key may not read`.

### `versions/history-empty`

When a credential sends `GET /items/{id}/versions` for an item the server never advanced past version 1, the server MUST answer an empty `data`.

**Tests:** `correctness/item-versioning.test.ts › version history for item with no updates is empty`.

### `versions/history-missing`

If `GET /items/{id}/versions` names an id no item holds, an item in the bin or an item of a type the credential may not read, then the server MUST answer `404 item_not_found`.

**Reason:** the type is judged as it stands now, so a credential that read the snapshots of an item before it moved to a type the credential cannot read is refused after the move.

**Tests:** `correctness/item-versioning.test.ts › answers 404 for an unknown item's history and 400 for a malformed id`, `compliance/declared-refusals.test.ts › is refused on every metadata, tag and version door by what it holds on the type, and on an inline edge it does not hold`, `compliance/unreadable-items.test.ts › $name`, `compliance/version-reach.test.ts › answers 404 for the history of an item in the bin, and the history again once it is restored`, `› answers 404 for the history of an item of a type the key may not read`, `› answers 404 item_not_found for an item moved into a type the key cannot read, though it read the snapshots before`.

### `versions/history-restored`

When a credential sends `GET /items/{id}/versions` for an item that was in the bin and has been restored, the server MUST answer its whole history.

**Reason:** a move to the bin and back writes no version (`versions/state-keeps-history`).

**Tests:** `compliance/version-reach.test.ts › answers 404 for the history of an item in the bin, and the history again once it is restored`.

### `versions/history-invalid-id`

If `GET /items/{id}/versions` names an id that is not a lowercase UUIDv7, then the server MUST answer `400 invalid_id`.

**Tests:** `correctness/item-versioning.test.ts › answers 404 for an unknown item's history and 400 for a malformed id`.

### `versions/history-no-type`

If a credential whose type map reaches no type sends `GET /items/{id}/versions`, then the server MUST answer `403 type_not_permitted`, whatever id it names.

**Reason:** an answer that depended on the id would say whether an item exists to a credential that may read nothing.

**Tests:** `compliance/version-reach.test.ts › answers 403 type_not_permitted to a key whose type map reaches no type, before it looks the item up`, `compliance/declared-refusals.test.ts › is refused on every metadata, tag and version door by what it holds on the type, and on an inline edge it does not hold`.

### `versions/history-refusal-order`

When `GET /items/{id}/versions` meets more than one of the answers this chapter gives it, the server MUST give the first in this order: a credential whose type map reaches no type; a parameter the operation does not declare or a `limit` outside 1 to 200; a malformed id; an id no item holds, in the bin or of a type the credential may not read; a malformed `cursor`.

**Tests:** `compliance/version-reach.test.ts › answers 403 type_not_permitted to a key whose type map reaches no type, before it looks the item up`, `› refuses a parameter it does not declare 400 validation_error, and names it`, `› refuses a cursor that is malformed or that another listing issued, and takes one the door issued for another item`, `compliance/version-order.test.ts › asks whether the key reaches any type before it names an undeclared parameter`, `› asks whether limit is valid before whether the id is well formed`, `› asks whether the id is well formed before it looks the item up`.

### `versions/history-limit`

When `GET /items/{id}/versions` names a `limit` of 1 to 200, the server MUST answer a page of at most that many snapshots.

**Tests:** `compliance/version-reach.test.ts › holds a page to 1 to 200 snapshots and fills it to 50 where it names no limit`.

### `versions/history-default-limit`

When `GET /items/{id}/versions` names no `limit`, the server MUST answer a page of at most 50 snapshots.

**Tests:** `compliance/version-reach.test.ts › holds a page to 1 to 200 snapshots and fills it to 50 where it names no limit`.

### `versions/history-limit-refused`

If `GET /items/{id}/versions` names a `limit` that is not a whole number of 1 to 200, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/version-reach.test.ts › holds a page to 1 to 200 snapshots and fills it to 50 where it names no limit`, `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`, `› $door takes its largest page and refuses a limit past it or a fraction`.

### `versions/history-continues`

When `GET /items/{id}/versions` has snapshots beyond the page it answers, the server MUST carry a `next_cursor` that, sent as `cursor`, continues with the snapshot after the page's last.

**Tests:** `compliance/version-reach.test.ts › pages the history and fills a page past what the key may not read`, `› holds a page to 1 to 200 snapshots and fills it to 50 where it names no limit`.

### `versions/history-last-page`

When a page of `GET /items/{id}/versions` holds the last snapshot the credential may read, the server MUST answer `next_cursor` `null`.

**Tests:** `compliance/version-reach.test.ts › pages the history and fills a page past what the key may not read`, `› holds a page to 1 to 200 snapshots and fills it to 50 where it names no limit`, `compliance/version-order.test.ts › answers next_cursor null when the snapshots fill the page exactly, and a cursor one snapshot short`, `› answers next_cursor null when the page fills with the readable snapshots and only ones the key may not read follow`.

### `versions/history-cursor-refused`

If `GET /items/{id}/versions` names a `cursor` that is malformed or that another listing issued, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/version-reach.test.ts › refuses a cursor that is malformed or that another listing issued, and takes one the door issued for another item`.

### `versions/include-first-page`

When a credential sends `GET /items/{id}` with `include=versions`, the server MUST carry in `versions` the page of snapshots that `GET /items/{id}/versions` answers for a `limit` of 50.

**Tests:** `compliance/version-reach.test.ts › carries the first 50 snapshots on the item read and lets the listing continue from its next_cursor`, `compliance/envelope.test.ts › carries an item's hydrated history as a page`.

### `versions/include-continues`

When a credential sends the `next_cursor` of the `versions` that `GET /items/{id}` carried to `GET /items/{id}/versions` as `cursor`, the server MUST continue with the snapshot after the last one the read carried.

**Tests:** `compliance/version-reach.test.ts › carries the first 50 snapshots on the item read and lets the listing continue from its next_cursor`.

## What a key may read of a history

### `versions/reach-left-out`

When a credential sends `GET /items/{id}/versions` for an item it may read, the server MUST leave out each snapshot of a type the credential may not read, and answer the rest.

**Reason:** a snapshot holds the properties of the type the item had then, which the credential may not read. A credential that may read the item is not refused for it.

**Tests:** `compliance/version-reach.test.ts › leaves out of the history the snapshots of a type the key may not read`.

### `versions/reach-include`

When a credential sends `GET /items/{id}` with `include=versions`, the server MUST leave out of `versions` each snapshot of a type the credential may not read.

**Tests:** `compliance/version-reach.test.ts › leaves them out of the history the item read carries`.

### `versions/reach-page-filled`

When snapshots are left out of a page of `GET /items/{id}/versions`, the server MUST fill the page with the snapshots after them, up to the `limit` or to where `search-and-filters/page-ends-by-size` ends it.

**Tests:** `compliance/version-reach.test.ts › pages the history and fills a page past what the key may not read`.

## The fingerprint of a version

A fingerprint is a SHA-256 digest of a canonical encoding of what a version counts. The encoding is of the value the server stores in each field, so the key order, whitespace and number spellings a value was sent or archived in do not change it, while a value the server stores as something other than what it was sent has the fingerprint of what it stores. The same encoding gives the fingerprint of an edge (`edges/fingerprint-fields`) and of a row (`tables/row-fingerprint-values`). A fingerprint discloses all the content it is a digest of, because short or guessable content can be found from it, so the server answers it only to a credential that may read all of that content.

### `versions/fingerprint-item`

When the server answers an item's `version` in an answer other than one `versions/fingerprint-summary` names, the server MUST carry beside it a `fingerprint` member holding the item's fingerprint, or `null` where `versions/fingerprint-disclosure` or `versions/fingerprint-unfilled-null` withholds it.

**Reason:** a reader that holds a version and its fingerprint can tell the state it read from another state under the same number, which a server restored to an earlier point gives. This covers a read, a listing, the answer to a write, a bulk entry's result, a live or replayed event, a hydration, a line of an NDJSON export, the `current` and `ancestor` of a `409`, and a replayed answer (`versions/fingerprint-replay`). An NDJSON export is a read, since no restore takes it, while an archive carries none (`archive/archive-no-fingerprint`). The member is there whether or not it holds a value, so a reader tells a withheld fingerprint from an answer that never carries one.

**Tests:** `compliance/version-fingerprints.test.ts › answers an item's fingerprint, the digest of its type, tier, occurred_at, source_id and properties, on its create, read, listing and hydration`, `› replays a create under its Idempotency-Key with the fingerprint the first answer carried, after the item has moved on`, `› carries the fingerprint on an item, an edge and a rows event, and null for a row the stream's key may not read whole`, `› carries the fingerprint on each item line and each edge line of an NDJSON export`, `compliance/trash-preview.test.ts › names the item and everything a cascade would take with it, leaves first, and the trash then takes exactly that`, `compliance/mcp-purge.test.ts › purges the named items, everything their walk takes and what they hold with the confirmation the preview gave`.

### `versions/fingerprint-disclosure`

The server MUST NOT answer the fingerprint of a version of an item, an edge or a row to a credential unless that credential may read, at that version, every field the fingerprint is a digest of, whatever projection, event filter or answer shape the request asks for.

**Reason:** a fingerprint discloses the content it is a digest of. The server judges this on the version's whole content before it applies a projection, the filter of an event stream or the shape of an answer, so a read that asks for fewer fields, an event, a batch result and a `409` carry a fingerprint only where the credential may read every field it covers, and a read that asks for fewer fields carries one where the credential may read them all.

**Tests:** `compliance/version-fingerprints.test.ts › answers no fingerprint of a snapshot whose type the key may not read, in any answer`, `› answers a null fingerprint for a row holding a value the key may not read, whatever columns it names, in a read, a page and a batch`, `› carries the fingerprint on an item, an edge and a rows event, and null for a row the stream's key may not read whole`.

### `versions/fingerprint-summary`

The server MUST NOT carry a `fingerprint` member in an answer of `GET /items/summaries`, in an answer of an owner trash operation, or in the `current` of a `409` either of them gives.

**Reason:** these answers name an item without its content by design (`search-and-filters/owner-summaries-projection`, `items/owner-trash-content-boundary`), and a fingerprint would disclose it whatever the credential may read. They are named by the answer, not by the fields it happens to hold, so every implementation gives one shape.

**Tests:** `compliance/item-summaries.test.ts › carries no fingerprint on a summary of an item a key is answered one for`, `compliance/owner-trash.test.ts › carries no fingerprint in an answer to an owner trash action, the current summary of a stale version included`.

### `versions/fingerprint-fields`

The server MUST answer as an item's `fingerprint` the fingerprint of the `type`, `tier`, `occurred_at`, `source_id` and `properties` it stores at the version answered beside it, and of nothing else.

**Reason:** these are the content fields whose change moves the version (`versions/update-step`). Tags, extensions, the state, edges, `updated_at` and the writer move no version (`versions/metadata-keeps-version`, `versions/state-keeps-version`), and `read_only_reason` moves the version but is not content (`items/read-only-reason-version`, `items/read-only-reason-fingerprint`), so they leave the fingerprint as it is. Whatever path makes a version, a create, an update, a merge, a resolution, a conflicted copy, a move to another type, a job or a restore, the fingerprint is that of what it stored.

**Tests:** `compliance/version-fingerprints.test.ts › answers an item's fingerprint, the digest of its type, tier, occurred_at, source_id and properties, on its create, read, listing and hydration`, `› keeps an item's fingerprint when only its tags or its state change, and moves it with a property`, `› tells a property holding null from an absent one, and not keys sent in another order or a time sent with an offset`.

### `versions/fingerprint-snapshot`

When the server answers a snapshot, the server MUST carry as its `fingerprint` the fingerprint of the `type`, `tier`, `occurred_at`, `source_id` and `properties` the snapshot records.

**Tests:** `compliance/version-fingerprints.test.ts › gives version 3 of an item written A, then B, then A again the fingerprint of version 1, and each snapshot the fingerprint its version had`.

### `versions/fingerprint-same-version`

The server MUST answer one `fingerprint` for a version of an item, as the item while it holds that version and as the snapshot once it has left it.

**Reason:** the item at a version and the snapshot of that version are one state, so a writer's base is found in the history by the number and the fingerprint it holds.

**Tests:** `compliance/version-fingerprints.test.ts › gives version 3 of an item written A, then B, then A again the fingerprint of version 1, and each snapshot the fingerprint its version had`.

### `versions/fingerprint-form`

The server MUST answer a `fingerprint` as the scheme number `1`, a colon, and the 64 lowercase hexadecimal digits of the SHA-256 digest of the bytes `versions/fingerprint-bytes` gives.

**Reason:** the scheme number tells a later encoding from this one. A fingerprint is compared whole, so no reader decodes it.

**Tests:** `compliance/version-fingerprints.test.ts › answers an item's fingerprint, the digest of its type, tier, occurred_at, source_id and properties, on its create, read, listing and hydration`.

## How a fingerprint is encoded

Scheme 1 encodes each value as one ASCII tag byte, then, for a value that has one, its length or count, then its body:

| Value   | Bytes                                                                                                                                                                    |
| ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `null`  | `n`                                                                                                                                                                      |
| `true`  | `t`                                                                                                                                                                      |
| `false` | `f`                                                                                                                                                                      |
| number  | `d`, the length of the number's text in bytes, then the text in ASCII                                                                                                    |
| string  | `s`, the length of the string's UTF-8 encoding in bytes, then that encoding                                                                                              |
| array   | `a`, the number of elements, then the encoding of each element in the array's order                                                                                      |
| object  | `o`, the number of members, then, for each member in ascending order of its key's UTF-8 bytes, the encoding of the key as a string followed by the encoding of its value |

Each letter is the one ASCII byte it names, and each length and count is an unsigned 64-bit big-endian integer.

### `versions/fingerprint-bytes`

The server MUST compute a fingerprint over the encoding of the kind, the string `item`, `edge` or `row`, followed by the encoding of the version's content, encoding each value as the table this section opens with gives.

**Reason:** each value carries its kind and its length, so no two values share an encoding and no field runs into the next. Two implementations, the server's and any that checks it, hash the same bytes only if the bytes are stated.

**Tests:** `compliance/version-fingerprints-restore.test.ts › gives each restored item and an edge between restored items the fingerprint of the contract's table`, `compliance/version-fingerprints.test.ts › answers an item's fingerprint, the digest of its type, tier, occurred_at, source_id and properties, on its create, read, listing and hydration`.

### `versions/fingerprint-content`

When the server computes an item's fingerprint, the server MUST encode the item's content as an object of exactly the members `type`, `tier`, `occurred_at`, `source_id` and `properties`, each `null` where the item holds no value.

**Reason:** the five fields are encoded whether or not they hold a value, so an item with no `source_id` differs from none in its other fields. Inside `properties`, a member that holds `null` is encoded and an absent one is not, so `{"due":null}` and `{}` have different fingerprints by design: the server holds a `null` on a property its type does not declare as the value it is (`items/create-null-optional`), and a reader tells the two apart.

**Tests:** `compliance/version-fingerprints.test.ts › tells a property holding null from an absent one, and not keys sent in another order or a time sent with an offset`.

### `versions/fingerprint-stored`

When the server computes a fingerprint, the server MUST compute it from the value it stores in each field, and not from the bytes the value was sent, stored or archived in.

**Reason:** a request body, the database and an archive line can spell one stored value in different ways: another key order, other whitespace, or `1`, `1.0`, `1e0` and `10E-1` for one number. A token the server parses into another value, such as an integer past 2^53 written with a fraction, which it stores as the nearest double, has the fingerprint of the double it stores.

**Tests:** `compliance/version-fingerprints-restore.test.ts › gives a restored copy the source's fingerprints whatever order and spelling the lines use, never one a line names, and another for content the copy stores otherwise`, `compliance/version-fingerprints.test.ts › tells a property holding null from an absent one, and not keys sent in another order or a time sent with an offset`.

### `versions/fingerprint-number`

When the server encodes a number for a fingerprint, the server MUST encode as its text the exact decimal digits of a whole number it stores as an integer, and the text `items/property-number-kept` gives of a number it stores as a double.

**Reason:** the server answers a stored double in the shortest digits that read back as it, so `1e21` encodes as `1e+21` and `-0` as `0`. A restore can store a whole number past 2^53 as an integer, which a write never does (`items/property-number-exact`), and two such numbers that one double rounds to are different values to every reader.

**Tests:** `compliance/version-fingerprints-restore.test.ts › gives each restored item and an edge between restored items the fingerprint of the contract's table`, `› gives a restored copy the source's fingerprints whatever order and spelling the lines use, never one a line names, and another for content the copy stores otherwise`.

### `versions/fingerprint-strings`

When the server encodes a string for a fingerprint, the server MUST NOT normalize its Unicode code points.

**Reason:** two strings that look alike but differ in code points are different values to a search, a file and a comparison.

**Tests:** `compliance/version-fingerprints-restore.test.ts › gives each restored item and an edge between restored items the fingerprint of the contract's table`.

### `versions/fingerprint-occurred-at`

When the server encodes an item's `occurred_at` for a fingerprint, the server MUST encode it as the string `items/occurred-at-utc` gives of the time it stores.

**Reason:** a time written with an offset and the same time a restore rewrote to UTC (`archive/restore-dates-utc`) name one instant.

**Tests:** `compliance/version-fingerprints.test.ts › tells a property holding null from an absent one, and not keys sent in another order or a time sent with an offset`.

## Where a fingerprint is kept and answered

### `versions/fingerprint-reach`

When the server leaves a snapshot out of an answer to a credential under `versions/reach-left-out` or `versions/reach-include`, the server MUST NOT answer that snapshot's fingerprint to that credential in any answer.

**Reason:** a fingerprint is derived from the snapshot's properties, which the credential may not read, so it falls under the same reach as the properties (`versions/fingerprint-disclosure`). No `409` carries it either, since a snapshot the credential may not read is never answered as `ancestor` (`versions/ancestor-unreadable`).

**Tests:** `compliance/version-fingerprints.test.ts › answers no fingerprint of a snapshot whose type the key may not read, in any answer`.

### `versions/fingerprint-upgrade`

When the server opens a data directory whose items, snapshots, edges or rows hold no fingerprint, the server MUST give each the fingerprint of what it holds, in pages that let other requests through.

**Reason:** a reader tells one state from another under the same number by the fingerprint, so no version the server holds stays without one after an upgrade, and a data directory of any size opens and answers at once rather than after a pass over every version. A kept answer and a kept event are records of what was sent, so they keep what they carried (`versions/fingerprint-replay`, `versions/fingerprint-event-kept`).

**Tests:** `compliance/upgrade-fingerprint-fill.test.ts › answers requests while it fills, answers null for a version not yet filled, resumes after a restart, and fills as a second server on a copy fills`.

### `versions/fingerprint-committed`

When the server writes a version of an item, an edge or a row, the server MUST store that version's fingerprint in the same step, before it records the answer or the event that names the version.

**Reason:** only a version from before the upgrade waits for `versions/fingerprint-upgrade`. A version written after it never answers `null` for want of a fill, so a kept answer and a kept event carry its fingerprint (`versions/fingerprint-replay`, `versions/fingerprint-event-kept`). This holds on every path that stores a version: a create, an update, a merge, a conflicted copy, an enrichment, a move to another type, a restore, an edge write, a batch of rows and an undo.

**Tests:** `compliance/version-fingerprints.test.ts › carries the fingerprint on an item, an edge and a rows event, and null for a row the stream's key may not read whole`, `› replays a create under its Idempotency-Key with the fingerprint the first answer carried, after the item has moved on`, `› replays a row batch under its Idempotency-Key with the fingerprints the first answer carried`.

### `versions/fingerprint-unfilled-null`

While the server holds no fingerprint yet for a version of an item, an edge or a row that `versions/fingerprint-upgrade` has not reached, the server MUST answer that version's fingerprint as `null`.

**Reason:** a reader that holds no fingerprint for a version compares it by number and time.

**Tests:** `compliance/upgrade-fingerprint-fill.test.ts › answers requests while it fills, answers null for a version not yet filled, resumes after a restart, and fills as a second server on a copy fills`.

### `versions/fingerprint-unfilled`

If a write names a `fingerprint` beside a version the server holds no fingerprint for yet, then the server MUST judge the write as one that names a fingerprint other than the one the server holds for that version.

**Reason:** nothing yet shows what the version held, so the base the write names is unproven until the upgrade fills it, and the server merges nothing against it and lays nothing on it (`versions/base-fingerprint-unproven`, `versions/exact-fingerprint`).

**Tests:** `compliance/fingerprint-unfilled.test.ts › judges a write naming a fingerprint for a version not yet filled as one naming another, binds a preview's digest and each confirmation to the fingerprint its content gives, and judges the same write as one naming that version once filled`.

### `versions/fingerprint-unfilled-unequal`

The server MUST NOT judge two versions to hold the same content because both answer a `null` fingerprint.

**Reason:** `null` says the server holds no fingerprint for the version yet, not what the version holds, so two versions under one number that the upgrade has not reached can hold different content.

**Tests:** `compliance/fingerprint-unfilled.test.ts › judges a write naming a fingerprint for a version not yet filled as one naming another, binds a preview's digest and each confirmation to the fingerprint its content gives, and judges the same write as one naming that version once filled`.

### `versions/fingerprint-unfilled-compared`

When `POST /items/trash-preview`, `marfa_delete` or `marfa_purge` counts a version the server holds no fingerprint for yet, the server MUST compute that version's fingerprint from what it holds before it answers a `digest` or a `confirm` token.

**Reason:** the digest and the token bind the fingerprint of each version they count (`items/trash-digest-fingerprint`, `mcp/delete-plan-fingerprint`, `mcp/purge-changed-fingerprint`). One bound to `null` would accept any content under the number, which is what a confirmation guards against.

**Tests:** `compliance/fingerprint-unfilled.test.ts › judges a write naming a fingerprint for a version not yet filled as one naming another, binds a preview's digest and each confirmation to the fingerprint its content gives, and judges the same write as one naming that version once filled`.

### `versions/fingerprint-replay`

When the server replays a kept answer under the same `Idempotency-Key`, the server MUST carry each fingerprint the first answer carried that `versions/fingerprint-disclosure` lets it answer to the credential that repeats the request, and no other.

**Reason:** a replayed answer is evidence of the write the first request made, so it names the version and fingerprint that write made, even once that version's snapshot is thinned or the item has moved on, and the fingerprint is authorized afresh as the rest of the answer is (`items/replay-reauthorized`). An answer kept from before the server kept fingerprints carries none. The answer grants no access: the credential may read the version or it gets no fingerprint.

**Tests:** `compliance/version-fingerprints.test.ts › replays a create under its Idempotency-Key with the fingerprint the first answer carried, after the item has moved on`, `› replays a row batch under its Idempotency-Key with the fingerprints the first answer carried`, `› replays a row batch with a null fingerprint for each row the key may no longer read whole, and the rest as first answered`.

### `versions/fingerprint-event-kept`

When the server sends a kept event again, on a stream that resumes from an earlier position, the server MUST carry the fingerprint the event carried when the server first sent it, where `versions/fingerprint-disclosure` lets it answer that fingerprint to the stream's credential.

**Reason:** an event says what a write made, so it keeps its fingerprint after the snapshot of that version is thinned. An event kept from before the server kept fingerprints carries `null`.

**Tests:** `compliance/version-fingerprints.test.ts › carries on a resumed stream the fingerprint each kept event carried when it was first sent, after the item has moved on`.

## Fingerprints to check an encoding against

The item contents differ from the first row only where a row says. Each content is written as JSON, and a number in it is the value the server stores, so `9007199254740993` is an integer a restore kept and `1e+21` a double.

| Kind   | Content                                                                                                                                     | Fingerprint                                                          |
| ------ | ------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| `item` | `{"type":"core.note","tier":"library","occurred_at":"2026-01-02T03:04:05.006Z","source_id":null,"properties":{"title":"Hello","body":""}}`  | `1:58cb06534ed2f0fee3f796191606d9513db90c27024542e775cd19a94d5d5124` |
| `item` | The same, with the members of `properties` in the order `body`, `title`                                                                     | `1:58cb06534ed2f0fee3f796191606d9513db90c27024542e775cd19a94d5d5124` |
| `item` | The same, with `"due":null` added to `properties`                                                                                           | `1:899aa9be176f1efb6f499a0bb4bb65e66caaec24efcbbc8b28ca70cb0ece1057` |
| `item` | The same, with `properties` of `{"count":1}`                                                                                                | `1:57a159015f6593250733c867fd042b0c3dc8d3cec26a94041556e7c116e2b94c` |
| `item` | The same, with `properties` of `{"count":9007199254740993}`, stored as an integer                                                           | `1:42b002934b6df48b5467ce4fd44b5aae168411fb64a088f1af6b1e68f1319eef` |
| `item` | The same, with `properties` of `{"count":9007199254740992}`                                                                                 | `1:800c9283617289d29b8d4ba31f5302203333e32fa768e461de4564e7823a3e16` |
| `item` | The same, with `"source_id":"ext-1"` and `properties` of `{"title":"Café","tags":["b","a"]}`, the `é` as U+00E9                             | `1:ae6e6597c3f540c3777634176bd1a6f2accd2cd3e87897d90afd33dfc35e38f5` |
| `item` | The same, the `é` as U+0065 followed by U+0301                                                                                              | `1:f745c958d90ff16f427c0b92036af999503ae03ba2943df8987a1fae64465d0d` |
| `edge` | `{"edge_type":"parent-of","from_id":"0190a5b0-0000-7000-8000-000000000001","to_id":"0190a5b0-0000-7000-8000-000000000002","properties":{}}` | `1:b0fb33a9b05c20b738473318f5ea20040feef5a4dfcbcb36f20f96786d0d97a9` |
| `row`  | `{"name":"Ada","score":1e+21,"ok":true}`                                                                                                    | `1:576129bc5d8db19c1c3ab8a712e5588b056930f485324f05ca1093aabff9ed42` |
| `item` | The first row, with `properties` of `{"count":-42,"ratio":-0.5}`, `-42` stored as an integer and `-0.5` as a double                         | `1:f97c12834d7345020a72f1b6b0e4a218469e91d86c91f83bc579a0383b24e128` |
| `item` | The first row, with `properties` of `{"meta":{"list":[[1,"x"],{"k":null}],"flag":false}}`                                                   | `1:7e6b13e996bf57d05568d56de097c3912025f1408d4f85da1b8cb14a4496a731` |
| `item` | The first row, with `properties` of `{"list":[],"map":{},"text":""}`                                                                        | `1:58d5aa769baf7bb09cbca2eedc2a5301c87931586933bf1a583ac9fa1a8796dd` |
| `item` | The first row, with `properties` of `{"title":"😀 note"}`, the `😀` as U+1F600, four bytes in UTF-8                                         | `1:488753d6dd3d955224f29c15076c0c48fb8e0d1aefb47d5b00b9df4da8699044` |

### `versions/fingerprint-vectors`

When the server computes the fingerprint of a content the table this section opens with names, the server MUST give the fingerprint the table gives for it.

**Reason:** the table fixes scheme 1, so the server and any implementation that checks it agree byte for byte. A content in it need not be one any type would take.

**Tests:** `compliance/version-fingerprints-restore.test.ts › gives each restored item and an edge between restored items the fingerprint of the contract's table`, `compliance/version-fingerprints.test.ts › answers a row's fingerprint, the digest of every value it holds, on a batch, a read and a page, whatever columns a read names`.

## A write that names a fingerprint

A write names its base, the version it was made from, and may name beside it the fingerprint it holds for that version. Each operation that takes an item's version, or an edge's or a row's, as a precondition takes a fingerprint in the same place and checks it in the same step:

- `fingerprint` beside `version` in the body of `PATCH /items/{id}`, `POST /items`, an entry of `POST /items/bulk`, an entry of `POST /items/trash-named`, `PATCH /folders/{id}`, `PATCH /views/{id}`, `PATCH /edges/{id}` and an entry of `POST /edges/bulk`, and in a `put`, `patch` or `delete` of a table batch (`tables/rows-write-version`, `tables/rows-delete-fingerprint`).
- `fingerprint` beside the `version` query parameter of `POST /items/{id}/transition`, `DELETE /items/{id}`, `POST /items/{id}/restore`, `POST /items/{id}/purge`, `POST /items/{id}/tags`, `DELETE /items/{id}/tags/{tag}` and `DELETE /edges/{id}`.
- `from_fingerprint` beside `from_version` on `POST /edges` and `DELETE /edges/{id}`.
- `fingerprint` beside the `version` of an edge named under `read_edges` (`edges/inline-read-fingerprint`).

The `digest` of `POST /items/trash-preview` and the `confirm` tokens of `marfa_delete` and `marfa_purge` bind the fingerprint of each version they count (`items/trash-digest-fingerprint`, `mcp/delete-plan-fingerprint`, `mcp/purge-changed-fingerprint`). Each operation keeps its own authorization and the shape of its refusal. A base whose version the server holds with another fingerprint, now or in the history, or that the server holds no snapshot of, is unproven, and the server merges nothing against it. A write that names no fingerprint is judged on its version alone, so the private local command, whose summaries carry no fingerprint, keeps working.

### `versions/base-fingerprint-form`

If a write names a `fingerprint` or a `from_fingerprint` that is not in the form `versions/fingerprint-form` gives, a scheme other than `1` included, then the server MUST answer `400 validation_error` naming it, or refuse a bulk entry `validation_error`.

**Tests:** `compliance/version-fingerprint-writes.test.ts › refuses a fingerprint that is not scheme 1's form, or named without a version where the version is optional, with 400 validation_error naming it, and writes nothing`, `compliance/edge-fingerprint-writes.test.ts › asks an edge write's fingerprint form where it asks its version's, and its match where it asks whether that version is stale`, `compliance/table-rows-write-version.test.ts › refuses a fingerprint named alone, beside version 0 or out of its form, naming operations.N.fingerprint`.

### `versions/base-fingerprint-alone`

If a write that does not require a version names a `fingerprint` without a `version` or beside `version: 0`, or a `from_fingerprint` without a `from_version`, then the server MUST answer `400 validation_error` naming it, or refuse a bulk entry `validation_error`.

**Reason:** a fingerprint is the content of the version a write names, and it names nothing on its own or beside version 0, which names no version a row holds. A write that requires a version and names none is answered as that operation answers a missing version (`versions/update-version-missing`).

**Tests:** `compliance/version-fingerprint-writes.test.ts › refuses a fingerprint that is not scheme 1's form, or named without a version where the version is optional, with 400 validation_error naming it, and writes nothing`, `compliance/edge-fingerprint-writes.test.ts › answers an edge create and delete naming the from item's version with another from_fingerprint version_conflict, and changes no edge`, `› refuses a bulk upsert entry naming an edge's version with another fingerprint version_conflict, and writes the entry naming its own`, `compliance/table-rows-write-version.test.ts › refuses a fingerprint named alone, beside version 0 or out of its form, naming operations.N.fingerprint`.

### `versions/base-fingerprint-absent`

When a write names a `version` and no `fingerprint`, the server MUST judge it on the version alone, as the rest of this chapter states.

**Reason:** a client that keeps no fingerprint, such as a script, keeps working, judged by number with what that misses after a restore.

**Tests:** `compliance/version-fingerprint-writes.test.ts › judges a write naming its version and no fingerprint on the version alone, and one naming the version's own fingerprint as that version alone`.

### `versions/base-fingerprint-match`

When a write names a `version` and the `fingerprint` the server holds for that version, the server MUST judge it as a write that names that version alone.

**Tests:** `compliance/version-fingerprint-writes.test.ts › judges a write naming its version and no fingerprint on the version alone, and one naming the version's own fingerprint as that version alone`.

### `versions/base-fingerprint-current-first`

When a write names `version_match: exact`, carries nothing to merge, or is a change of state, a delete, a restore, a purge, a tag write, an entry of `POST /items/trash-named` or an edge write, the server MUST judge its `version` and `fingerprint` against the item or edge as it stands, before and without looking up a snapshot.

**Reason:** such a write is based on the state the writer inspected and merges nothing, so a version it names that the item no longer holds answers `version_conflict` (`versions/exact-match`, `versions/stale-bare`) whether its snapshot was thinned, is unreadable or never existed. Only a write that would merge looks up a snapshot, and only it is answered `ancestor_unavailable`.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers an exact write and a bare write naming the current version with another fingerprint version_conflict carrying current, before any merge`, `› answers a merging write naming a thinned version ancestor_unavailable with or without a fingerprint, and an exact one naming it version_conflict`, `› answers a change of state, a delete, a restore, a purge and a tag write naming the current version with another fingerprint as each answers a stale version, and moves nothing`.

### `versions/base-fingerprint-unproven`

If `PATCH /items/{id}` carries `properties`, `clear_properties`, `tier`, `occurred_at`, `source_id` or a move to another type, names no `version_match: exact`, and names a `version` with a `fingerprint` other than the one the server holds for that version, the item's current version included, then the server MUST answer `409 ancestor_unavailable`.

**Reason:** after a restore a version can hold other content than the writer read under its number. The server holds nothing of what the writer's base was, so no merge can be proved, and a write on the current version would overwrite content the writer never saw. The writer compares content itself.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a merging update naming another fingerprint ancestor_unavailable, at the current version or an earlier one, and merges or resolves nothing whatever conflict asks`.

### `versions/base-fingerprint-folder-view`

If `PATCH /folders/{id}` or `PATCH /views/{id}` names a `version` with a `fingerprint` other than the one the server holds for that version, the item's current version included, then the server MUST answer `409 ancestor_unavailable`.

**Reason:** a folder and a view are items whose update is merged as `PATCH /items/{id}` merges one, against the snapshot of the version named.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a folder and a view update naming another fingerprint ancestor_unavailable, and writes one naming its own`.

### `versions/base-fingerprint-never-merged`

When a write names a `version` with a `fingerprint` other than the one the server holds for that version, the server MUST NOT merge or resolve the write, whatever `conflict` it names.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a merging update naming another fingerprint ancestor_unavailable, at the current version or an earlier one, and merges or resolves nothing whatever conflict asks`.

### `versions/base-fingerprint-create`

If `POST /items` names a natural key that a live item holds, a `version`, and a `fingerprint` other than the one the server holds for that version, then the server MUST answer `409 ancestor_unavailable`.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a conditional create and a bulk upsert naming another fingerprint ancestor_unavailable, whether the bulk entry finds its item by natural key or by id`.

### `versions/base-fingerprint-bulk`

If an entry of `POST /items/bulk` under `mode: upsert` resolves a live item, by its natural key or by its `id`, and names a `version` and a `fingerprint` other than the one the server holds for that version, then the server MUST refuse the entry `ancestor_unavailable`.

**Reason:** a bulk entry whose natural key resolves no item but whose `id` a live item holds updates that item, as one found by its natural key is updated, so the fingerprint guards both. `POST /items` updates only an item its natural key finds (`versions/base-fingerprint-create`).

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a conditional create and a bulk upsert naming another fingerprint ancestor_unavailable, whether the bulk entry finds its item by natural key or by id`.

### `versions/base-fingerprint-bare`

If `PATCH /items/{id}` carries only `edges`, or only `retype: true` with the item's own type, and names the item's current `version` with a `fingerprint` other than the item's, then the server MUST answer `409 version_conflict` with the envelope `versions/stale-bare-envelope` states.

**Reason:** the write carries no field to merge, so the server looks up no snapshot, as `versions/stale-bare` says of a version the item no longer holds.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers an exact write and a bare write naming the current version with another fingerprint version_conflict carrying current, before any merge`.

### `versions/base-fingerprint-unreadable`

If a write that would merge against the snapshot of the version it names, as `versions/ancestor-unreadable`, `versions/ancestor-unreadable-create` and `versions/ancestor-unreadable-bulk` give, names a `fingerprint` with a `version` whose snapshot is of a type the credential may not read, then the server MUST answer `409 ancestor_unavailable`, or refuse a bulk entry `ancestor_unavailable`, whether or not the fingerprint is that snapshot's.

**Reason:** an answer that turned on the fingerprint would tell the credential whether its guess at a snapshot it may not read was right (`versions/fingerprint-reach`). A write `versions/base-fingerprint-current-first` names looks up no snapshot, so this rule does not reach it.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a merging write naming a snapshot the key may not read ancestor_unavailable whether or not its fingerprint is the snapshot's`.

### `versions/base-fingerprint-order`

When a write that names a `fingerprint` meets more than one of the answers this chapter gives it, the server MUST ask whether the fingerprint is in its form where it asks whether the `version` is a whole number, and whether it is the server's for the version named where it asks whether that version is the one the item holds in a write `versions/base-fingerprint-current-first` names, and where it asks for a version no snapshot the credential may read covers in a write that would merge.

**Reason:** the fingerprint is part of the base the version names, so it is asked in the place `versions/update-order` and `versions/create-order` give the version, and neither order changes.

**Tests:** `compliance/version-fingerprint-writes.test.ts › asks a fingerprint's form where it asks the version's, and its match where it asks for the snapshot, after the type and before a collision`.

### `versions/exact-fingerprint`

If `PATCH /items/{id}` names `version_match: exact`, the item's current `version` and a `fingerprint` other than the item's, then the server MUST answer `409 version_conflict` with the envelope `versions/exact-envelope` states, before attempting a merge, including under `conflict=auto`.

**Reason:** an exact write is based on content the writer inspected (`versions/exact-match`), and the same number holding other content after a restore is not that content.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers an exact write and a bare write naming the current version with another fingerprint version_conflict carrying current, before any merge`.

### `versions/lifecycle-fingerprint`

If `POST /items/{id}/transition`, `DELETE /items/{id}`, `POST /items/{id}/restore` or `POST /items/{id}/purge` names the item's current `version` and a `fingerprint` query parameter other than the item's, then the server MUST answer as that operation answers a `version` the item no longer holds, before moving the item or anything its move would take with it.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a change of state, a delete, a restore, a purge and a tag write naming the current version with another fingerprint as each answers a stale version, and moves nothing`, `compliance/fingerprint-unfilled.test.ts › judges a write naming a fingerprint for a version not yet filled as one naming another, binds a preview's digest and each confirmation to the fingerprint its content gives, and judges the same write as one naming that version once filled`.

### `versions/tags-fingerprint`

If `POST /items/{id}/tags` or `DELETE /items/{id}/tags/{tag}` names the item's current `version` and a `fingerprint` query parameter other than the item's, then the server MUST answer `409 version_conflict`, as `items/tags-version-stale` answers a stale version, and change no tag.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a change of state, a delete, a restore, a purge and a tag write naming the current version with another fingerprint as each answers a stale version, and moves nothing`.

### `versions/trash-named-fingerprint`

If an entry of `POST /items/trash-named` names its item's current `version` and a `fingerprint` other than the item's, then the server MUST answer `409 version_conflict`, as `items/trash-named-version` answers a stale version.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a trash-named entry naming its item's version with another fingerprint version_conflict, and bins none of the named items`.

### `versions/edge-from-fingerprint`

If `POST /edges` or `DELETE /edges/{id}` names the from item's current version as `from_version` and a `from_fingerprint` query parameter other than the from item's, then the server MUST answer `409 version_conflict`, with the envelope `versions/from-exact-envelope` states, before changing an edge.

**Tests:** `compliance/edge-fingerprint-writes.test.ts › answers an edge create and delete naming the from item's version with another from_fingerprint version_conflict, and changes no edge`.

## Who wrote a version

A version's writer is the sign-in whose request wrote it: the owner's browser session, an app, a key or the private local command. The server takes it from the request's credential when it writes the version and keeps it with the version.

### `versions/writer-recorded`

When a request other than `POST /restore` writes a version of an item, the server MUST record as that version's writer the sign-in that sent the request: the owner's browser session, an app, a key or the private local command.

**Reason:** the credential is the one thing about a request that its sender cannot choose, so a person reading the history can trust where each change came from.

**Tests:** `compliance/version-writers.test.ts › names the key that wrote each version by its id and label`, `› names the app that wrote a version by the id and name the sign-in listing gives it`, `› names the owner's browser and the local command that changed an app's record`, `› names the sign-in whose write lost as the writer of the copy that keeps it`.

### `versions/writer-field`

When a credential sends `GET /items/{id}/versions`, or `GET /items/{id}` with `include=versions`, the server MUST carry in each snapshot a `writer` holding the `kind`, `id` and `name` of the sign-in that wrote that version, or `null` when no sign-in wrote it.

**Reason:** a credential that may read a snapshot reads its writer too, under the same reach (`versions/reach-left-out`), so it learns the id and name of other sign-ins of the owner, such as another app's name or a key's label. That is the point of the history; no token, `User-Agent` or address is stored with a writer.

**Tests:** `compliance/version-writers.test.ts › names the key that wrote each version by its id and label`, `› names no writer for a version the enrichment sweep wrote`.

### `versions/writer-kind`

The server MUST give a writer the `kind` `browser` for the owner's browser session, `app` for an app, `key` for a key and `local` for the private local command.

**Tests:** `compliance/version-writers.test.ts › names the key that wrote each version by its id and label`, `› names the app that wrote a version by the id and name the sign-in listing gives it`, `› names the owner's browser and the local command that changed an app's record`.

### `versions/writer-id`

The server MUST give a browser, a key or an app that wrote a version the `id` that `GET /owner/sign-ins` lists it under, and the private local command the `id` `local`.

**Reason:** a reader can tell which listed sign-in wrote a version, and end it by that id.

**Tests:** `compliance/version-writers.test.ts › names the app that wrote a version by the id and name the sign-in listing gives it`, `› names the owner's browser and the local command that changed an app's record`.

### `versions/writer-name`

When the server records a version's writer, the server MUST give it the `name` that `GET /owner/sign-ins` gives that sign-in at that moment, and `Local command` for the private local command.

**Tests:** `compliance/version-writers.test.ts › names the key that wrote each version by its id and label`, `› names the app that wrote a version by the id and name the sign-in listing gives it`, `› names the owner's browser and the local command that changed an app's record`.

### `versions/writer-name-bounds`

The server MUST hold a writer's `name` to at most 200 characters, none of them a control character or a bidirectional formatting character.

**Reason:** a browser's `User-Agent`, an app's registered name and a key's label are text a client chose, which the listing replaces where it is unprintable or too long (`keys-and-oauth/sign-ins-unprintable-name`).

**Tests:** `compliance/version-writers.test.ts › names a key or an app whose chosen name is unprintable or too long as the listing does`.

### `versions/writer-kept`

When the sign-in that wrote a version has ended, whether a key revoked, an app ended or a browser session ended, the server MUST still name it in that version's `writer` with the `id` and `name` it had when it wrote.

**Reason:** ending a sign-in stops what it can do next and changes nothing it did, and its name is kept with the version rather than looked up.

**Tests:** `compliance/version-writers.test.ts › still names each writer once the key is revoked, the app ended and the browser session ended`.

### `versions/writer-not-settable`

If the body of a write to an item names a `writer`, then the server MUST NOT record that `writer` as the writer of any version.

**Reason:** `POST /items` and `PATCH /items/{id}` refuse a body key they do not declare (`items/create-undeclared-key`, `items/update-undeclared-key`), so no body reaches the writer.

**Tests:** `compliance/version-writers.test.ts › takes the writer from the credential, and refuses one a create or an update names`.

### `versions/writer-sender`

When a working copy sends a write it queued earlier, the server MUST record as the writer the sign-in that sends it.

**Reason:** the server knows only the credential of the request it answers, not who made the edit offline or which sign-in the device held when it was made.

**Tests:** `compliance/version-writers.test.ts › names the sign-in that sends a queued write, not the one that read the version it is based on`.

### `versions/writer-none`

When the server writes a version that no request asked for, such as an enrichment, the server MUST record `null` as the writer.

**Tests:** `compliance/version-writers.test.ts › names no writer for a version the enrichment sweep wrote`.

### `versions/writer-archive`

When `GET /export?format=archive` carries an item, the server MUST carry the `writer` of each snapshot and, as the line's `writer`, the writer of the version the line carries the item at, however the item is written to while the archive is read.

**Tests:** `compliance/version-writers-archive.test.ts › carries each writer through an archive, the current version's too, and keeps them on restore`.

### `versions/writer-current`

When a credential sends `GET /items/{id}` with `include=writer` for an item it may read, the server MUST carry in `item` a `writer` holding the `kind`, `id` and `name` of the sign-in that wrote the item's current version, or `null` when no sign-in wrote it.

**Reason:** the history holds only the versions an item has left, so it never names who wrote the current one, and a client that shows who last changed an item needs it.

**Tests:** `compliance/version-writers.test.ts › answers the key that wrote the current version, from version 1 on, on both doors`, `› answers the app, the owner's browser and the local command that wrote an app's record`, `› answers null for a current version the enrichment sweep wrote`, `› answers the sign-in whose write merged, and the one whose write lost as the copy's writer`.

### `versions/writer-current-bulk`

When a key sends `POST /items/bulk-get` with `writer` in `include`, the server MUST carry in each item of `data` a `writer` holding the `kind`, `id` and `name` of the sign-in that wrote that item's current version, or `null` when no sign-in wrote it.

**Tests:** `compliance/version-writers.test.ts › answers the key that wrote the current version, from version 1 on, on both doors`, `› answers the app, the owner's browser and the local command that wrote an app's record`, `› answers null for a current version the enrichment sweep wrote`.

### `versions/writer-current-opt-in`

When `GET /items/{id}` or `POST /items/bulk-get` does not name `writer` in `include`, the server MUST NOT carry a `writer` in the item.

**Reason:** a writer's name shows the owner's other sign-ins to every credential that may read it (`versions/writer-field`), so an ordinary read of an item does not widen who sees them.

**Tests:** `compliance/version-writers.test.ts › leaves the writer off an item read that does not name it, and off every other member`.

### `versions/writer-current-kept`

When the sign-in that wrote an item's current version has ended, the server MUST still name it as that version's writer with the `id` and `name` it had when it wrote.

**Tests:** `compliance/version-writers.test.ts › answers the writer a revoked key had, with the name it had when it wrote`.

### `versions/writer-current-state`

When `GET /items/{id}` with `include=writer` reads an item in the state `archived`, or in the bin with a `state` that names `trashed`, the server MUST answer as `writer` the value the item's current version held before the move, `null` included.

**Reason:** a move between states writes no version (`versions/state-keeps-history`).

**Tests:** `compliance/version-writers.test.ts › answers the current writer of an archived item, and of one in the bin where the read names the state`.

### `versions/writer-current-reach`

If a credential may not read the type of an item, then the server MUST NOT name the writer of the item's current version to it on `GET /items/{id}` or `POST /items/bulk-get`.

**Reason:** a credential reads the writer of a version under the reach that decides whether it reads that version (`versions/reach-left-out`), and an item whose type it may not read is answered as one that does not exist (`items/get-missing`, `items/bulk-get-omits`).

**Tests:** `compliance/version-writers.test.ts › gives a key that may not read the item's type no writer, and no refusal other than the item's`.

### `versions/writer-restore`

When `POST /restore` writes an archived item, the server MUST keep as writers the ones the archive names for each snapshot and for the current version, and `null` where it names none.

**Reason:** a restore puts back a history that others wrote, so the sign-in that restores it wrote none of it. Only a person restores, from an app they signed in to within fifteen minutes or with the local command (`keys-and-oauth/step-up-key-refused`), and the server checks an archived writer's form, not that the sign-in it names wrote the version.

**Tests:** `compliance/version-writers-archive.test.ts › carries each writer through an archive, the current version's too, and keeps them on restore`, `› restores an archive that names no writer with none`, `› answers a restored item's current writer as the archive named it, and none where it names none`.

### `versions/writer-restore-invalid`

If an archive names a writer that is neither `null` nor an object holding a `kind` of `browser`, `app`, `key` or `local`, an `id` of 1 to 200 characters, none of them a control character or a bidirectional formatting character, and a `name` of at least one character that `versions/writer-name-bounds` admits with no space at either end, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/version-writers-archive.test.ts › refuses an archive that names a malformed writer`.

## An exact version precondition

### `versions/exact-match`

When `PATCH /items/{id}` names `version_match: exact` and a `version` other than the item's current version, the server MUST answer `409 version_conflict` before attempting a merge, including under `conflict=auto`.

**Reason:** an app can base a write on fields it inspected without writing those fields itself, such as an ownership marker. Merging disjoint changes would invalidate that decision.

**Tests:** `compliance/version-exact.test.ts › refuses stale exact writes without changing the item or history`, `correctness/clear-properties.test.ts › refuses a stale clear under version_match exact`.

### `versions/exact-envelope`

When `PATCH /items/{id}` refuses an exact version precondition, the server MUST carry `current`, with the item's `id`, `version`, `properties`, `type`, `tier`, `occurred_at` and `source_id`, and none of `ancestor`, `conflicting_fields`, `merge_policy` or `requested_version`.

**Tests:** `compliance/version-exact.test.ts › refuses stale exact writes without changing the item or history`.

### `versions/exact-current`

When an otherwise valid `PATCH /items/{id}` names `version_match: exact` and the item's current `version`, the server MUST apply the write.

**Tests:** `compliance/version-exact.test.ts › accepts the current exact version and merges disjoint changes when exact is absent`.

### `versions/exact-atomic`

When two otherwise valid `PATCH /items/{id}` writes name `version_match: exact` and the same current `version` and each changes the item, the server MUST accept one and refuse the other `409 version_conflict`.

**Tests:** `compliance/version-exact.test.ts › admits only one concurrent exact write to different fields`.

## Exact preconditions for lifecycle and edge writes

### `versions/transition-exact`

When `POST /items/{id}/transition` names a `version` query parameter other than the item's current version, the server MUST answer `409 version_conflict` before moving the item or anything its lifecycle move would take with it.

**Reason:** a lifecycle decision can depend on the properties the caller read; the optional precondition is checked in the same transaction as the move.

**Tests:** `compliance/version-exact.test.ts › conditions lifecycle and edge writes on the from item's version without replacing other edges`.

### `versions/edge-from-exact`

When `POST /edges` or `DELETE /edges/{id}` names a `from_version` query parameter other than the from item's current version, the server MUST answer `409 version_conflict` before changing an edge.

**Reason:** apps can own some items and observe others under the same type; replacing a whole edge set to check item ownership would risk unrelated edges.

**Tests:** `compliance/version-exact.test.ts › conditions lifecycle and edge writes on the from item's version without replacing other edges`.

### `versions/from-exact-envelope`

When a lifecycle write refuses its `version` precondition, or an edge write its `from_version` precondition, the server MUST carry the item whose version was checked in the `current`-only envelope of `versions/exact-envelope`.

**Tests:** `compliance/version-exact.test.ts › conditions lifecycle and edge writes on the from item's version without replacing other edges`.

### `versions/from-exact-current`

When an otherwise valid lifecycle write names the current item version in its `version` query parameter, or an otherwise valid edge write in its `from_version` query parameter, the server MUST apply that individual write.

**Tests:** `compliance/version-exact.test.ts › conditions lifecycle and edge writes on the from item's version without replacing other edges`.

## A stale write that collides

The stale merge and collision rules below apply when `version_match` is absent. An exact precondition does not need an ancestor snapshot and cannot select a conflict resolution strategy instead of satisfying the precondition.

A write is stale when it names a version the item no longer holds.

### `versions/stale-collision`

If `PATCH /items/{id}` names a version the item no longer holds, whose snapshot the credential may read, the write carries a change to a field that has changed since, and the request names no `conflict=auto`, then the server MUST answer `409 version_conflict`.

**Tests:** `correctness/item-versioning.test.ts › a stale write answers version_conflict with a three-way envelope`, `compliance/error-codes.test.ts › rejects a stale write whose base version is retained`, `correctness/merge-policy.test.ts › keep-both and LWW arrive in one 409, and the resolution reads back`, `sync/conflict.test.ts › keeps both copies in one write where the type says to`.

### `versions/stale-collision-clear`

If a stale `PATCH /items/{id}` that names no `conflict=auto` names in `clear_properties` a property another writer changed since the version it names, then the server MUST answer `409 version_conflict` naming that property in `conflicting_fields`.

**Reason:** a removal is a change to the property as much as a new value is, so it collides with a change made since rather than removing a value the writer never saw.

**Tests:** `correctness/clear-properties.test.ts › refuses clearing a property another writer changed since, and clears nothing`.

### `versions/stale-envelope`

When `PATCH /items/{id}` answers `409 version_conflict` for a collision, the server MUST carry `current` and `ancestor`, each the item as it stood, with its `id`, `version`, `properties`, `type`, `tier`, `occurred_at` and `source_id`.

**Reason:** `current` is the item now and `ancestor` is the item at the version the writer named, so that the writer can merge the two itself.

**Tests:** `correctness/item-versioning.test.ts › a stale write answers version_conflict with a three-way envelope`, `› refuses a stale write that collides on tier, occurred_at or source_id`, `› names the type each side of a conflict held`, `device/fidelity.test.ts › matches the version_conflict envelope, field for field`.

### `versions/stale-ancestor-version`

When `PATCH /items/{id}` answers `409 version_conflict` for a collision, the server MUST give `ancestor` the `version` the write named.

**Tests:** `correctness/item-versioning.test.ts › a stale write answers version_conflict with a three-way envelope`, `compliance/error-codes.test.ts › rejects a stale write whose base version is retained`.

### `versions/stale-fields`

When `PATCH /items/{id}` answers `409 version_conflict` for a collision, the server MUST list each colliding field in `conflicting_fields`, in ascending order.

**Tests:** `correctness/merge-policy.test.ts › keep-both and LWW arrive in one 409, and the resolution reads back`, `› keep-both for body, last-writer-wins for url and title`, `› status (most-conflicted task field) takes the latter writer; body keeps both`, `correctness/item-versioning.test.ts › names an item field beside a property in conflicting_fields in ascending order, and not a field the stale write does not carry`.

### `versions/stale-merge-policy`

When `PATCH /items/{id}` answers `409 version_conflict` for a collision, the server MUST carry in `merge_policy` the policy of the item's current type that `types/merge-policy` states.

**Tests:** `correctness/item-versioning.test.ts › a stale write answers version_conflict with a three-way envelope`, `compliance/error-codes.test.ts › rejects a stale write whose base version is retained`, `correctness/merge-policy.test.ts › keep-both and LWW arrive in one 409, and the resolution reads back`.

### `versions/stale-code-header`

When `PATCH /items/{id}` answers `409` `version_conflict` or `ancestor_unavailable`, or `PATCH /edges/{id}` answers `409` `version_conflict`, the server MUST carry the code in the `X-Error-Code` header.

**Tests:** `correctness/item-versioning.test.ts › stamps the error code on the X-Error-Code header of a 409`, `compliance/edge-refusals.test.ts › answers a stale edge update with the edge as it stands and none of ancestor, conflicting_fields or merge_policy`.

### `versions/collision-item-field`

If a stale `PATCH /items/{id}` that names no `conflict=auto` carries a `tier`, `occurred_at` or `source_id` other than the one the item held at the version it names, and another writer changed that field since, then the server MUST answer `409 version_conflict` naming that field in `conflicting_fields`, beside any property that collides.

**Tests:** `correctness/item-versioning.test.ts › refuses a stale write that collides on tier, occurred_at or source_id`, `› names an item field beside a property in conflicting_fields in ascending order, and not a field the stale write does not carry`.

### `versions/collision-type`

If a stale `PATCH /items/{id}` moves the item to a type other than the one it holds and another writer moved it since the version the write names, then the server MUST answer `409 version_conflict` naming `type` in `conflicting_fields`, whatever else the write carries.

**Reason:** landing the move would undo a move the writer never saw. A stale write that does not move the item collides with nothing on `type`.

**Tests:** `correctness/item-versioning.test.ts › refuses a stale move onto an item another writer moved since, naming type`, `› names the type each side of a conflict held`.

### `versions/collision-omitted`

When a stale write does not carry a `tier`, `occurred_at` or `source_id`, or under `properties_mode: merge` a property, that another writer changed since the version it names, the server MUST NOT name that field in `conflicting_fields`.

**Tests:** `correctness/item-versioning.test.ts › names an item field beside a property in conflicting_fields in ascending order, and not a field the stale write does not carry`, `correctness/merge-policy.test.ts › non-conflicting writes from two clients both apply (different fields)`.

### `versions/collision-echo`

When a stale write carries a property, `tier`, `occurred_at` or `source_id` equal to the one the item held at the version it names, the server MUST NOT count it as a change that collides.

**Reason:** an echo is the value the writer read, not a change the writer made.

**Tests:** `correctness/item-versioning.test.ts › moves the type on a stale write as on a current one`, `sync/conflict.test.ts › resolves a colliding item field to the later writer, and leaves an echoed one alone`.

### `versions/collision-echo-kept`

When a stale write carries a property, `tier`, `occurred_at` or `source_id` equal to the one the item held at the version it names, the server MUST leave the current item's value where the other writer put it.

**Tests:** `correctness/item-versioning.test.ts › moves the type on a stale write as on a current one`, `sync/conflict.test.ts › resolves a colliding item field to the later writer, and leaves an echoed one alone`.

### `versions/collision-clear-both`

When a stale write under `properties_mode: replace` clears a property that another writer also cleared since the version it names, the server MUST NOT count it as a collision.

**Tests:** `correctness/item-versioning.test.ts › takes a clear both writers made as an echo`.

### `versions/collision-same-value`

If a stale `PATCH /items/{id}` that names no `conflict=auto` sets a property or the `tier` to the value another writer set it to since the version it names, then the server MUST answer `409 version_conflict` naming that field.

**Reason:** the two writers each changed the field, so the server cannot tell that they agree.

**Tests:** `correctness/item-versioning.test.ts › refuses a stale write that sets a property to the value another writer set since`, `› refuses a stale write that collides on tier, occurred_at or source_id`.

### `versions/collision-replace-clear`

If a stale `PATCH /items/{id}` that names no `conflict=auto`, under `properties_mode: replace`, leaves out a property that the item held at the version it names and that another writer has since set to a different value, then the server MUST answer `409 version_conflict` naming that property.

**Tests:** `correctness/item-versioning.test.ts › refuses a stale replace that leaves out a field the other writer changed since`.

### `versions/collision-prototype-key`

When a stale write carries or clears a property of any name, the server MUST judge it by what the item holds, as it judges any other property.

**Tests:** `correctness/item-versioning.test.ts › clears a field named like a prototype member as any other`.

## A stale write that merges

### `versions/merge-stale`

When `PATCH /items/{id}` names a version the item no longer holds, whose snapshot the credential may read, and the write carries no change to a field that has changed since and none that `versions/left-text-collides` or `versions/left-text-type-gone` counts as a collision, the server MUST apply the write's changes over the current item where the result meets its type and takes no link another item holds.

**Tests:** `correctness/merge-policy.test.ts › non-conflicting writes from two clients both apply (different fields)`, `correctness/item-versioning.test.ts › merges a stale write on an item field nobody else changed`, `› merges a stale write that collides on nothing, writes a snapshot of the item it merged over, and leaves the history as it was on one that collides`.

### `versions/merge-item-fields`

When a stale `PATCH /items/{id}` carries a `tier`, `occurred_at` or `source_id` that nobody else changed since the version it names, the server MUST apply it over the current item.

**Tests:** `correctness/item-versioning.test.ts › merges a stale write on an item field nobody else changed`, `› merges a stale write on occurred_at or source_id that nobody else changed`.

### `versions/merge-version`

When the server applies a stale write over the current item, by a merge or by a resolution under `conflict=auto`, the server MUST write the item at the version after the one it held when the write landed.

**Reason:** a merged write is told from a clean one by its version, which is more than one step past the version the writer named.

**Tests:** `correctness/item-versioning.test.ts › merges a stale write that collides on nothing, writes a snapshot of the item it merged over, and leaves the history as it was on one that collides`, `› clears a field a stale replace leaves out, where nobody changed it since`, `sync/conflict.test.ts › resolves a property both writers set to one value as a collision`.

### `versions/merge-replace-clear`

When a stale `PATCH /items/{id}` under `properties_mode: replace` leaves out a property that nobody changed since the version it names and that `versions/left-text-clear` does not count as a change, the server MUST clear that property.

**Reason:** under `replace` the body is the whole of the writer's properties, so a property the writer read and left out is one the writer cleared.

**Tests:** `correctness/item-versioning.test.ts › clears a field a stale replace leaves out, where nobody changed it since`.

### `versions/merge-replace-keeps-added`

When a stale `PATCH /items/{id}` under `properties_mode: replace` leaves out a property that another writer added since the version it names, the server MUST keep that property on the item.

**Reason:** the writer never read the property, so leaving it out clears nothing. A type that came to require it is still met.

**Tests:** `correctness/item-versioning.test.ts › judges a stale write by its merged result, not by the body laid over the current item`.

### `versions/merge-clear`

When a stale `PATCH /items/{id}` names in `clear_properties` a property that nobody changed since the version it names and that `versions/left-text-clear` does not count as a change, the server MUST remove that property.

**Tests:** `correctness/clear-properties.test.ts › clears a property nobody changed since, keeping what others wrote`, `device/clear-properties-live.test.ts › lands a queued clear over another writer's change to a different property`.

### `versions/merge-clear-unread`

When a stale `PATCH /items/{id}` names in `clear_properties` a property the item did not hold at the version it names, the server MUST keep that property on the item as it stands.

**Reason:** the writer never read the property, so it cannot have meant to remove a value another writer added since.

**Tests:** `correctness/clear-properties.test.ts › leaves a property the version it names never held`.

### `versions/merge-retype`

When a stale `PATCH /items/{id}` names `retype: true` and another type and collides on nothing, the server MUST move the item to that type, with or without `properties`, where the result meets that type and takes no link another item holds.

**Tests:** `correctness/item-versioning.test.ts › moves the type on a stale write as on a current one`, `› moves the type with retype alone at a stale version`.

### `versions/merge-short`

If the properties a stale `PATCH /items/{id}` that carries `properties` or a move would merge lack a field required by the item's type, or by the type the write moves it to, then the server MUST answer `400 invalid_properties` naming the field.

**Reason:** the merged result is what the type judges, and the body alone is not.

**Tests:** `correctness/item-versioning.test.ts › refuses a stale move whose merged properties fall short of the type entered`, `› names the field a merged result lacks when a stale write leaves the item short of its type`.

### `versions/merge-type-lax`

When a stale `PATCH /items/{id}` carries only `tier`, `occurred_at` or `source_id`, the server MUST merge it without holding the item to the required fields of its type.

**Reason:** a type may gain a required field while items that lack it stand, and a write that touches no property does not bring them to it.

**Tests:** `correctness/item-versioning.test.ts › holds a stale write to the type only where it carries properties or a move`.

## Text the item's type no longer declares

A person can edit text on one device after another device moved the item to a type that has no such field. Landed on the item, the words would sit in a property that no app shows for the type.

### `versions/left-text-collides`

If a stale `PATCH /items/{id}` that names no `conflict=auto` changes a property that the type the item had at the version the write names declares or inherits as a `string`, of any `format`, and that the item's present type neither declares nor inherits, then the server MUST answer `409 version_conflict` naming that property in `conflicting_fields`, whether or not another writer changed it since.

**Reason:** the declaration decides what is text, not the value, so a status, a date, a `url` or a list is none. The words would be stored where nobody sees them, and nothing would say so. The writer still holds them, and learns from `current.type` that the item moved.

**Tests:** `sync/late-edit-after-type-move.test.ts › is refused naming the field, whether the text was left in it or moved out of it`.

### `versions/left-text-keep-both`

When a stale `PATCH /items/{id}?conflict=auto` changes a text property as `versions/left-text-collides` describes one, the server MUST resolve that property under `keep_both_copies`, whatever the `merge_policy` of either type says.

**Reason:** the server cannot tell whether the text moved to another field, or was rewritten on the way, so laying the late text over that field could replace another person's words.

**Tests:** `sync/late-edit-after-type-move.test.ts › goes to a conflicted copy of the earlier type under conflict=auto, and leaves the item's own text`, `› keeps the text apart whatever the earlier type's policy says`, `device/late-edit-after-type-move-live.test.ts › keeps text typed on a closed note in a conflicted note that the device lists, where another device moved the note to an event`.

### `versions/left-text-copy-type`

When a stale `PATCH /items/{id}?conflict=auto` that changes a text property as `versions/left-text-collides` describes one writes a conflicted copy, the server MUST give the copy the type the item had at the version the write names.

**Reason:** a copy of the item's present type would hide the words again.

**Tests:** `sync/late-edit-after-type-move.test.ts › goes to a conflicted copy of the earlier type under conflict=auto, and leaves the item's own text`, `› is judged by the type the item holds now, after a move away and back`.

### `versions/left-text-copy-properties`

When a stale `PATCH /items/{id}?conflict=auto` that changes a text property as `versions/left-text-collides` describes one writes a conflicted copy, the server MUST give the copy the properties of the version the write names with every change of the write over them, but for a value of the `link_field` of the copy's type.

**Reason:** the copy is what the person was editing, and the present item's properties belong to another type. A copy a resolution writes holds no link (`items/link-keep-both`).

**Tests:** `sync/late-edit-after-type-move.test.ts › lands the write's other changes on the item, and gives the copy all of them`, `› is kept apart when the write replaces every property, with the clears the write makes on the copy`.

### `versions/left-text-others-land`

When a stale `PATCH /items/{id}?conflict=auto` changes a text property as `versions/left-text-collides` describes one and other fields, the server MUST settle each other field on the item as it does for a write that changes only those.

**Tests:** `sync/late-edit-after-type-move.test.ts › lands the write's other changes on the item, and gives the copy all of them`.

### `versions/left-text-no-copy`

If a stale `PATCH /items/{id}?conflict=auto` changes a text property as `versions/left-text-collides` describes one, and the server cannot write the conflicted copy, because the credential may not write the type the copy would have under the item's `source`, because that type refuses the copy's properties, or because the copy would lose a change to its link, then the server MUST answer `409 version_conflict` naming that property in `conflicting_fields`, and write nothing.

**Reason:** the edit itself is one the credential may make, so a refusal that names the copy's type would tell the client nothing it can act on. The writer keeps the words.

**Tests:** `sync/late-edit-after-type-move.test.ts › is refused under conflict=auto to a credential that may only read the earlier type`, `› is refused under conflict=auto where the earlier type refuses the copy`, `› is refused under conflict=auto where the copy would lose a change to its link`.

### `versions/left-text-type-gone`

If a stale `PATCH /items/{id}`, with or without `conflict=auto`, changes a property that the item's present type neither declares nor inherits, and the type the item had at the version the write names is no longer registered, then the server MUST answer `409 version_conflict` naming that property in `conflicting_fields`.

**Reason:** nothing says any longer which of that type's properties were text, and no copy of the type can be written.

**Tests:** `sync/late-edit-after-type-move.test.ts › is refused under conflict=auto where the earlier type is gone, for any field the item's type does not declare`.

### `versions/left-text-clear`

When a stale `PATCH /items/{id}` clears a property that the item still holds, that the type the item had at the version the write names declares or inherits as a `string` and that the item's present type neither declares nor inherits, the server MUST count the clear as a change of the property.

**Reason:** a clear is a change to the property as much as a new value is (`versions/stale-collision-clear`). The person emptied a field of the item they saw, not of the item it now is.

**Tests:** `sync/late-edit-after-type-move.test.ts › counts a clear of the text as a change of it`.

### `versions/left-text-create`

If `POST /items` names a natural key that a live item holds and a version the item no longer holds, and changes a text property as `versions/left-text-collides` describes one, then the server MUST answer `409 version_conflict` naming that property in `conflicting_fields`.

**Tests:** `sync/late-edit-after-type-move.test.ts › refuses the text from a create by natural key and from a bulk entry, and lands neither`.

### `versions/left-text-bulk`

If a `POST /items/bulk` entry under `mode: upsert` names a stale `version` and changes a text property as `versions/left-text-collides` describes one, then the server MUST refuse the entry `version_conflict`.

**Tests:** `sync/late-edit-after-type-move.test.ts › refuses the text from a create by natural key and from a bulk entry, and lands neither`.

### `versions/left-other-merges`

When a stale `PATCH /items/{id}` changes a property that the item's present type neither declares nor inherits and that nobody else changed since the version it names, and the type the item had at that version is registered and declares the property as no `string`, the server MUST apply the change over the current item.

**Tests:** `sync/late-edit-after-type-move.test.ts › lands a value that is not text, though the item's type does not declare it`.

## A version no snapshot covers

### `versions/ancestor-none`

If `PATCH /items/{id}` carries `properties`, `clear_properties`, `tier`, `occurred_at`, `source_id` or a move to another type, names no `version_match: exact`, and so would merge against the version it names, and names a version other than the one the item holds, which no snapshot covers, 0 and a version never issued included, then the server MUST answer `409 ancestor_unavailable`.

**Reason:** an exact write never merges, so a version it names that the item no longer holds answers `version_conflict` (`versions/base-fingerprint-current-first`). The two refusals lead a writer to different recoveries.

**Tests:** `correctness/item-versioning.test.ts › a version no client ever read answers ancestor_unavailable`, `compliance/error-codes.test.ts › rejects an update naming a version that never existed`, `correctness/clear-properties.test.ts › answers a clear naming a version no snapshot covers ancestor_unavailable, and clears nothing`.

### `versions/ancestor-thinned`

If `PATCH /items/{id}` carries `properties`, names no `version_match: exact`, and so would merge against the version it names, and names a version whose snapshot the version thinner removed, then the server MUST answer `409 ancestor_unavailable`.

**Tests:** `compliance/version-policy.test.ts › answers a write naming a version the thinner removed ancestor_unavailable, and never merges it, whatever conflict asks`.

### `versions/ancestor-thinned-any`

If `PATCH /items/{id}` carries `properties`, `clear_properties`, `tier`, `occurred_at`, `source_id` or a move to another type, names no `version_match: exact`, and names a version whose snapshot the version thinner removed, with or without a `fingerprint`, then the server MUST answer `409 ancestor_unavailable`.

**Reason:** thinning removes the snapshot and with it the version's use as a merge base (`housekeeping/thinning-fingerprint-gone`), so a base it names is unproven whatever fingerprint the write sends, and no cause is told apart from another. An exact write never looks up a snapshot, so it is answered `version_conflict` (`versions/base-fingerprint-current-first`).

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a merging write naming a thinned version ancestor_unavailable with or without a fingerprint, and an exact one naming it version_conflict`.

### `versions/ancestor-envelope`

When `PATCH /items/{id}` answers `409 ancestor_unavailable`, the server MUST carry `current`, with the item's `id`, and `requested_version`, and none of `ancestor`, `conflicting_fields` or `merge_policy`.

**Reason:** there is no ancestor to compare against, so offering any of the three would name a resolution that cannot be performed.

**Tests:** `correctness/item-versioning.test.ts › a version no client ever read answers ancestor_unavailable`, `compliance/error-codes.test.ts › rejects an update naming a version that never existed`, `device/fidelity.test.ts › matches the ancestor_unavailable envelope, including the ancestor it does not carry`, `compliance/version-policy.test.ts › answers a write naming a version the thinner removed ancestor_unavailable, and never merges it, whatever conflict asks`.

### `versions/ancestor-never-merged`

When `PATCH /items/{id}` names a version other than the one the item holds, which no snapshot covers, the server MUST NOT merge or resolve the write, whatever `conflict` it names.

**Tests:** `sync/conflict.test.ts › never resolves a write naming a version no snapshot covers, whatever conflict asks`, `compliance/version-policy.test.ts › answers a write naming a version the thinner removed ancestor_unavailable, and never merges it, whatever conflict asks`.

### `versions/ancestor-unreadable`

If `PATCH /items/{id}` carries `properties`, `tier`, `occurred_at`, `source_id` or a move to another type, names no `version_match: exact`, and so would merge against the version it names, and names a version whose snapshot is of a type the credential may not read, then the server MUST answer `409 ancestor_unavailable`.

**Reason:** the snapshot would be answered as `ancestor`, and it holds the properties of a type the credential may not read. The write is refused and merged nowhere.

**Tests:** `compliance/version-reach.test.ts › answers a stale update naming an unreadable snapshot ancestor_unavailable`, `› does not merge a stale update against a snapshot the key may not read`.

### `versions/ancestor-unreadable-create`

If `POST /items` names a natural key that a live item holds and a version whose snapshot is of a type the credential may not read, then the server MUST answer `409 ancestor_unavailable`.

**Tests:** `compliance/version-reach.test.ts › answers a conditional create naming an unreadable snapshot ancestor_unavailable`, `› leaves the item as it was when a conditional create names a snapshot the key may not read, and merges for one that may`.

### `versions/ancestor-unreadable-bulk`

If an entry of `POST /items/bulk` under `mode: upsert` names a version whose snapshot is of a type the credential may not read, then the server MUST refuse the entry `ancestor_unavailable`.

**Tests:** `compliance/version-reach.test.ts › answers a bulk entry naming an unreadable snapshot ancestor_unavailable`, `› rolls a bulk page back when an entry names a snapshot the key may not read, as an atomic page does, and leaves the item as it was`, `› leaves the item as it was when a non-atomic bulk entry names a snapshot the key may not read`.

## A write that carries nothing to merge

### `versions/stale-bare`

If `PATCH /items/{id}` carries only `edges`, or only `retype: true` with the item's own type, and names a version other than the one the item holds, 0 and a version ahead of the item included, then the server MUST answer `409 version_conflict`.

**Reason:** the write carries no field to compare, so the server looks up no snapshot. A write that names a field and a version no snapshot covers is answered `ancestor_unavailable` (`versions/ancestor-none`).

**Tests:** `correctness/item-versioning.test.ts › answers an update that carries only edges or names the item's own type version_conflict with no ancestor, whichever version it names`, `› answers an edges-only stale write with the envelope minus its merge half`.

### `versions/stale-bare-envelope`

When `PATCH /items/{id}` answers `409 version_conflict` to a write that carries nothing to merge, the server MUST carry `current`, with the item's `id` and the item as it stands, and none of `ancestor`, `conflicting_fields`, `merge_policy` or `requested_version`.

**Tests:** `correctness/item-versioning.test.ts › answers an edges-only stale write with the envelope minus its merge half`, `› answers an update that carries only edges or names the item's own type version_conflict with no ancestor, whichever version it names`.

## A create that names a version

`POST /items` resolves an item by its natural key or its `id` before it looks at a `version`, so `versions/create-order` says which answer a request gets.

### `versions/create-order`

When `POST /items` names a natural key or an `id` that an item holds, with a `version`, and meets more than one of the answers this chapter and `items/natural-key-id-mismatch` give it, the server MUST give the first in this order: an acknowledgment of a repeated `id` or of a natural key in the bin; a natural key that resolves an item the credential may not read; an `id` that is not the one the natural key resolves; a type other than the item's; a version no snapshot the credential may read covers; a collision.

**Reason:** a version is the precondition of a write, and a repeat that is acknowledged writes nothing, so it has no precondition to fail.

**Tests:** `sync/acknowledged.test.ts › acknowledges an item repeat whatever version it names, and writes nothing`, `› acknowledges a create naming the natural key of an item in the bin whatever version it names, and writes nothing`, `compliance/version-order.test.ts › asks whether the key may read the item its natural key resolves before whether the id is the item's`, `› asks whether the id is the one the natural key resolves before whether the type is the item's`, `› asks whether the type is the item's before it asks the version`, `› asks whether a snapshot exists before it looks for a collision`.

### `versions/create-stale-collides`

If `POST /items` names a natural key that a live item holds, a version the item no longer holds and a change to a field that has changed since, then the server MUST answer `409 version_conflict` with the `current` and `ancestor` of `versions/stale-envelope`.

**Reason:** a create that resolves a live item is an update, and a version on it is the precondition `PATCH /items/{id}` takes.

**Tests:** `sync/idempotency.test.ts › a create naming a stale version on an existing item is refused`.

### `versions/create-stale-merges`

When `POST /items` names a natural key that a live item holds and a version the item no longer holds, and the create carries no change to a field that has changed since and none that `versions/left-text-create` refuses, the server MUST apply it over the current item where the result meets its type and takes no link another item holds.

**Tests:** `sync/idempotency.test.ts › a create naming a stale version on an existing item merges where nothing collides`.

### `versions/create-ancestor-none`

If `POST /items` names a natural key that a live item holds and a version other than the one the item holds, which no snapshot covers, 0 included, then the server MUST answer `409 ancestor_unavailable`.

**Tests:** `sync/idempotency.test.ts › takes a create's version of zero as the claim that there is no item`.

### `versions/create-names-item`

When `POST /items` answers `409 version_conflict` or `409 ancestor_unavailable` for a natural key, the server MUST name the item the key resolved in `current.id`.

**Reason:** the request names a key and not an id, so the answer is the one way the writer learns which item refused it, and a device needs that to hold the item rather than a second copy of it.

**Tests:** `sync/idempotency.test.ts › a create naming a stale version on an existing item is refused`, `› takes a create's version of zero as the claim that there is no item`.

### `versions/create-claim-none`

When `POST /items` names a `version` of 0, a natural key no item holds and no `id` an item holds, the server MUST create the item at version 1.

**Reason:** the server never gives an item version 0, so 0 is the claim that the writer read no item under the key. Any other version names an item, and `items/create-version-missing` refuses a create whose item is not there.

**Tests:** `sync/idempotency.test.ts › takes a create's version of zero as the claim that there is no item`.

### `versions/create-repeat-version`

When the server acknowledges `POST /items` under `items/create-repeat`, the server MUST do so whatever `version` it names.

**Tests:** `sync/acknowledged.test.ts › acknowledges an item repeat whatever version it names, and writes nothing`.

### `versions/create-trashed-version`

When the server acknowledges `POST /items` under `items/natural-key-trashed`, the server MUST do so whatever `version` it names.

**Tests:** `sync/acknowledged.test.ts › acknowledges a create naming the natural key of an item in the bin whatever version it names, and writes nothing`.

### `versions/create-expired-version`

When `POST /items` creates an item under `items/natural-key-expired`, the server MUST do so whatever `version` it names, and create it at version 1.

**Reason:** a device whose copy has not caught up to the job still holds the item, and sends the version it holds for a create carrying a natural key. That version names the item now in the bin, which the new item is not.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › creates the item whatever version and edges the write read of the binned one`, `device/natural-key-expired-live.test.ts › lands a keyed create on a new item where the feed's expiry binned the item and the copy has not caught up, and frees the key on the binned one`.

### `versions/bulk-claim-none`

When a `POST /items/bulk` entry names a `version` of 0, a natural key no item holds and no `id` an item holds, the server MUST create the item at version 1, under `mode: upsert` and under `mode: create_only`.

**Reason:** 0 is the claim that the writer read no item, as `versions/create-claim-none` says; any other version names an item, and `items/bulk-version-missing` refuses an entry whose item is not there.

**Tests:** `sync/idempotency.test.ts › takes a bulk entry's version of zero as the claim that there is no item, in both modes`.

### `versions/bulk-ancestor-none`

If a `POST /items/bulk` entry under `mode: upsert` names a natural key that a live item holds and a version other than the one the item holds, which no snapshot covers, 0 included, then the server MUST refuse the entry `ancestor_unavailable`.

**Tests:** `sync/idempotency.test.ts › takes a bulk entry's version of zero as the claim that there is no item, in both modes`.

### `versions/bulk-merge`

When a `POST /items/bulk` entry under `mode: upsert` names a stale `version` whose snapshot the credential may read, changes no field another writer changed since and makes no change that `versions/left-text-bulk` refuses, the server MUST merge it and report it `updated`, on a page under `atomic: false`, where the result meets its type and takes no link another item holds.

**Tests:** `compliance/version-order.test.ts › merges an entry that collides on nothing, and refuses one that collides as errored with its code and message`.

### `versions/bulk-collision-error`

When the server refuses a `POST /items/bulk` entry `version_conflict` under `atomic: false`, the server MUST carry `code` and `message` alone in the entry's `error`.

**Tests:** `compliance/version-order.test.ts › merges an entry that collides on nothing, and refuses one that collides as errored with its code and message`.

### `versions/bulk-create-only-version`

When a `POST /items/bulk` entry under `mode: create_only` names a natural key that a live item holds, the server MUST report it `skipped`, whatever `version` it names.

**Tests:** `sync/idempotency.test.ts › takes a bulk entry's version of zero as the claim that there is no item, in both modes`.

## Resolving a collision

The rules below are written for `PATCH /items/{id}`, the one operation that takes a `conflict` mode.

### `versions/conflict-invalid`

If `PATCH /items/{id}` names a `conflict` other than `auto`, then the server MUST answer `400 validation_error`.

**Tests:** `sync/conflict.test.ts › refuses a conflict mode other than auto, and resolves the same write under auto`.

### `versions/auto-resolved`

When the server answers `200` to a stale `PATCH /items/{id}?conflict=auto` that collided on a property, the `tier`, `occurred_at` or `source_id`, the server MUST answer the item with the collision resolved field by field.

**Reason:** the same write without `conflict=auto` is refused `409 version_conflict` (`versions/stale-collision`).

**Tests:** `sync/conflict.test.ts › keeps both copies in one write where the type says to`, `› resolves a colliding tier or source_id to the later writer`, `› resolves a property both writers set to one value as a collision`.

### `versions/auto-last-writer`

When a colliding field resolves under `last_writer_wins`, the server MUST give the item the later writer's value.

**Tests:** `sync/conflict.test.ts › keeps both copies in one write where the type says to`, `› resolves a colliding tier or source_id to the later writer`.

### `versions/auto-keep-both`

When a colliding property resolves under `keep_both_copies`, the server MUST leave the value the item holds on the item.

**Tests:** `sync/conflict.test.ts › keeps both copies in one write where the type says to`.

### `versions/auto-item-fields`

When a colliding `tier`, `occurred_at` or `source_id` resolves under `conflict=auto`, the server MUST report `last_writer_wins` for it in `conflict_resolution.strategy`.

**Reason:** these are the item's own fields and not properties, so the type declares no strategy for one, and a copy has nothing to keep of a field it does not carry.

**Tests:** `sync/conflict.test.ts › resolves a colliding item field to the later writer, and leaves an echoed one alone`, `› resolves a colliding tier or source_id to the later writer`.

### `versions/auto-clear-last-writer`

When a stale `PATCH /items/{id}?conflict=auto` under `properties_mode: replace` clears a property that collides and resolves under `last_writer_wins`, the server MUST clear it.

**Tests:** `sync/conflict.test.ts › resolves a field a stale replace cleared by the policy: cleared under last-writer-wins, kept and left off the copy under keep-both`.

### `versions/auto-clear-keep-both`

When a stale `PATCH /items/{id}?conflict=auto` under `properties_mode: replace` clears a property that collides and resolves under `keep_both_copies`, the server MUST keep the value the item holds.

**Tests:** `sync/conflict.test.ts › resolves a field a stale replace cleared by the policy: cleared under last-writer-wins, kept and left off the copy under keep-both`.

### `versions/auto-clear-keep-both-copy`

When a stale `PATCH /items/{id}?conflict=auto` under `properties_mode: replace` clears a property that collides and resolves under `keep_both_copies`, the server MUST leave the property off the conflicted copy.

**Tests:** `sync/conflict.test.ts › resolves a field a stale replace cleared by the policy: cleared under last-writer-wins, kept and left off the copy under keep-both`.

### `versions/auto-no-collision`

When a stale `PATCH /items/{id}?conflict=auto` collides on nothing, the server MUST merge it as it does without `conflict`.

**Tests:** `sync/conflict.test.ts › applies a clear nobody collided with under conflict=auto, and resolves nothing`.

### `versions/auto-no-collision-report`

When a stale `PATCH /items/{id}?conflict=auto` collides on nothing, the server MUST NOT carry `conflict_resolution`.

**Tests:** `sync/conflict.test.ts › applies a clear nobody collided with under conflict=auto, and resolves nothing`.

### `versions/auto-report`

When a stale `PATCH /items/{id}?conflict=auto` resolves a collision, the server MUST carry `conflict_resolution` beside the item, with `fields` naming each colliding field and `strategy` naming the strategy applied to each.

**Tests:** `sync/conflict.test.ts › keeps both copies in one write where the type says to`, `› resolves a colliding tier or source_id to the later writer`, `› resolves a property both writers set to one value as a collision`, `device/fidelity.test.ts › matches a resolution that names a sibling and one that does not`.

### `versions/auto-report-copy`

When a stale `PATCH /items/{id}?conflict=auto` writes a conflicted copy, the server MUST name the copy in `conflict_resolution.conflicted_copy_id`.

**Reason:** the copy's id appears nowhere else in the answer, so a client that caused the copy has no other way to reach it.

**Tests:** `sync/conflict.test.ts › keeps both copies in one write where the type says to`, `device/fidelity.test.ts › matches a resolution that names a sibling and one that does not`.

### `versions/auto-report-no-copy`

When a stale `PATCH /items/{id}?conflict=auto` resolves a collision on no `keep_both_copies` property, the server MUST NOT carry `conflicted_copy_id`.

**Tests:** `sync/conflict.test.ts › resolves a colliding tier or source_id to the later writer`, `device/fidelity.test.ts › matches a resolution that names a sibling and one that does not`.

### `versions/auto-type-move`

If a stale `PATCH /items/{id}?conflict=auto` collides and also moves the item to another type, then the server MUST answer `409 version_conflict`.

**Reason:** the policy that applies is the type being left, and a copy the resolution wrote would belong to neither type.

**Tests:** `sync/conflict.test.ts › refuses to resolve a colliding write that also moves the type`.

### `versions/auto-type-moved`

If a stale `PATCH /items/{id}?conflict=auto` moves the item to a type other than the one it holds and another writer moved it since the version the write names, then the server MUST answer `409 version_conflict` naming `type` in `conflicting_fields`.

**Tests:** `sync/conflict.test.ts › refuses to resolve a stale move onto an item another writer moved since`.

### `versions/auto-refused-no-copy`

If a stale `PATCH /items/{id}?conflict=auto` is refused after its collision was resolved, then the server MUST write no conflicted copy.

**Reason:** a copy of a write that did not land would show the person a conflict that never took place.

**Tests:** `sync/conflict.test.ts › writes no copy where the resolution is refused after it, and writes it where the same write is not`.

### `versions/auto-race`

When two stale `PATCH /items/{id}?conflict=auto` writes that name one version, move the item to no other type and collide on a `keep_both_copies` property arrive together, and the server answers both `200`, the server MUST have written a conflicted copy for each.

**Tests:** `sync/conflict.test.ts › resolves two stale writes arriving together, each into a copy of its own`.

## A conflicted copy

A rule in this section and the next holds for every conflicted copy the server writes: under a resolution with `conflict=auto`, where a `keep_both_copies` property collides, and for a `POST /items` that names `conflicted_copy_of` (`versions/copy-asked`).

### `versions/copy-written`

When the server answers `200` to a stale `PATCH /items/{id}?conflict=auto` that collided on a `keep_both_copies` property, the server MUST have written the losing value to a new item tagged `conflicted-copy`, of the item's type or, for text that type does not declare, of the type `versions/left-text-copy-type` gives.

**Tests:** `sync/conflict.test.ts › keeps both copies in one write where the type says to`.

### `versions/copy-judged`

When the server writes a conflicted copy, the server MUST judge the copy's properties as a create of the copy's type, and store each value as that judgment answers it.

**Reason:** the copy is a new item, so a `url` is stored without the whitespace around it (`types/url-stored`) as it is on any create. A status word the stale write leaves alone is kept in the copy (`types/status-write-refused`), as an update keeps it.

**Tests:** `compliance/field-rules.test.ts › stores a url in the copy without the whitespace around it`.

### `versions/copy-refused`

If a stale `PATCH /items/{id}?conflict=auto` would write a conflicted copy of the item's type holding a value a field of that type refuses, then the server MUST answer `400 invalid_properties` and write neither the copy nor the change.

**Reason:** a value the type refuses on a create is refused in the copy as much, and the stale write's other changes do not land without the value the person meant to keep.

**Tests:** `compliance/field-rules.test.ts › refuses a copy holding a value of the wrong kind, writing neither the copy nor the change`.

### `versions/copy-no-key`

When the server writes a conflicted copy, the server MUST write it with no `source_id`.

**Reason:** a `source_id` is the original's natural key under the original's `source`, which the copy takes (`versions/copy-source`), so a copy that kept it would take the original's place for a connector that writes by it. A request for a copy names no `source_id` (`versions/copy-asked-fields`), so nothing the person wrote is lost with it. A copy a resolution writes holds no link either (`items/link-keep-both`); a copy a client asks for keeps the link it names where no other item holds it (`versions/copy-asked-link-kept`).

**Tests:** `compliance/conflicted-copy-asked.test.ts › writes a copy under the id asked, of the type and with the tier, occurred_at and properties named, under the original's source, at version 1, with no natural key, tagged and linked to its original`.

### `versions/copy-version`

When the server writes a conflicted copy, the server MUST write it at version 1, with no history.

**Tests:** `sync/conflict.test.ts › records the item the resolution moved on from, and gives the copy a history of its own`.

### `versions/copy-source`

When the server writes a conflicted copy, the server MUST write it under the original's `source`, not the writer's.

**Reason:** the copy is a copy of the item and not a record of who lost, and the write names no source of its own.

**Tests:** `sync/conflict.test.ts › writes the conflicted copy under the original's source and without its natural key`.

### `versions/copy-tags`

When the server writes a conflicted copy, the server MUST give it the original's tags beside `conflicted-copy`.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy the original's tags and every edge a second copy may hold`.

### `versions/copy-edges-own`

When the server writes a conflicted copy, the server MUST give it a copy of each outbound edge of the original whose type is written from its from end or from neither end and each inbound edge whose type is written from its to end, that no other rule of this section withholds.

**Reason:** a track names its album, so the copy takes the album's place under its parent and what the album is about, and is not made the album of the tracks. A copy with no edges and no tags sits outside every project, tag and view the original was in, which is where nobody looks for it. An edge no file writes, such as a file's place in a folder, stays with the item it leaves, so the copy has a place too.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy the original's tags and every edge a second copy may hold`, `› gives the conflicted copy only the edges the original's own file writes, none that cascade or block`.

### `versions/copy-edges-cardinality`

When the server writes a conflicted copy, the server MUST NOT give it an edge that the cardinality of its type would not let its other end hold beside the original's, such as an edge to a child of the original or a `supersedes` edge.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy the original's tags and every edge a second copy may hold`.

### `versions/copy-edges-grants`

When the server writes a conflicted copy, the server MUST NOT give it an edge the writer could not have made with `POST /edges`, which asks write on the from item's type, write on the edge type and read on the to item's type.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy no edge its writer could not have made, and none to an item in the bin`.

### `versions/copy-edges-bin`

When the server writes a conflicted copy, the server MUST NOT give it an edge whose other end is in the bin.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy no edge its writer could not have made, and none to an item in the bin`, `› gives the conflicted copy only the edges the original's own file writes, none that cascade or block`.

### `versions/copy-edges-dropped-links`

When the server writes a conflicted copy, the server MUST NOT give it a `references` edge to an item that a link or an embed in the original's body before the write, or in the body of the version the write was made against, names and that no link or embed in the copy's body names, each read as `items/conflicted-copy-link-names` and `items/conflicted-copy-embed-names` read one.

**Reason:** a device deletes the edge of a link or an embed a write takes out (`device/body-link-removed`) but takes the delete out of the queue when the write lands in a copy (`device/body-edge-followed-copy`), so the copy would keep an edge its body does not name. The server holds no mark of which `references` edge a body made, so an edge a client wrote to an item such a body names is left off too.

**Tests:** `compliance/conflicted-copy-references.test.ts › gives a conflicted copy no references edge to an item its body dropped, and keeps an edge no body names and one of another type`, `› gives a conflicted copy no references edge to an item the other writer's body linked and its own does not name`, `› gives a conflicted copy no references edge to an item the other writer's body dropped while the original still holds its edge`, `› gives a conflicted copy no references edge to a file its body no longer embeds`, `› reads a link among the items its original references before any other`.

### `versions/copy-edges-stored`

When the server writes a conflicted copy, the server MUST give it a copy of an edge of the original, among those the other rules of this section allow, whose properties break the `property_schema` its edge type declares.

**Reason:** an edge stored before its type declared the schema stands until it is written (`edges/properties-stored`), and the copy is made by the server and not by a write of the person's.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy the original's edges, including one whose properties break the property_schema its type now declares`.

### `versions/copy-edges-properties`

When the server writes a conflicted copy, the server MUST give each edge it copies the properties the original's edge holds.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy the original's edges, including one whose properties break the property_schema its type now declares`.

### `versions/copy-edges-no-cascade`

When the server writes a conflicted copy, the server MUST NOT give it an outbound edge of a type that cascades on delete.

**Reason:** discarding the copy, which is what a person does with one, would otherwise move to the bin what the original points at.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy only the edges the original's own file writes, none that cascade or block`.

### `versions/copy-edges-no-block`

When the server writes a conflicted copy, the server MUST NOT give it an edge of a type that blocks a delete.

**Reason:** discarding the copy would otherwise be refused for an edge the copy was only given.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy only the edges the original's own file writes, none that cascade or block`.

### `versions/copy-edges-announced`

When the server writes a conflicted copy, the server MUST announce `edge.created` for each edge the copy is given, the link of `versions/copy-link` among them, after the copy's `item.created` and before the original's `item.updated`.

**Reason:** a subscriber applies the copy before an edge that names it, and meets the copy and its edges before the original's update, so it never holds the original past the losing edit with nothing that leads to that edit.

**Tests:** `compliance/events-contract.test.ts › announces each edge a conflicted copy is given after the copy's create and before the original's update`, `› announces a conflicted copy's link to its original between the copy's create and the original's update`, `› announces edge.created for an edge a conflicted copy is given`, `compliance/conflicted-copy-references.test.ts › announces a conflicted copy's references after its creation and before the original's update`.

## A conflicted copy and its original

### `versions/copy-link`

When the server writes a conflicted copy, the server MUST write one `derived-from` edge from the copy to the original, with no properties and at version 1.

**Reason:** nothing else joins the two items. Without the edge an app that reads the copy later, on this device after a restart or on another, cannot show it beside its original, and an app that reads the original cannot find the copies made from it. `derived-from` is the shipped edge type for an item made from another, many to many, written at its from item.

**Tests:** `sync/conflict.test.ts › links the conflicted copy to its original with one derived-from edge, whatever edge grants the writer holds`, `› links the conflicted copy to its original for a writer holding the edge grants, and gives it the edges those grants allow`.

### `versions/copy-link-any-grants`

When the server writes a conflicted copy, the server MUST write its link to the original whatever edge grants the writer holds.

**Reason:** the link is part of the server's own resolution, as a cascade is part of a delete, and a link that came and went with the writer's grants would leave some copies unlinked for good. It discloses nothing the writer cannot read, because the answer names only the copy.

**Tests:** `sync/conflict.test.ts › links the conflicted copy to its original with one derived-from edge, whatever edge grants the writer holds`.

### `versions/copy-link-own`

When the server writes a conflicted copy, the server MUST NOT give it an outbound `derived-from` edge of the original.

**Reason:** the original keeps its own provenance, so a reader follows the copy's one `derived-from` edge to its original without telling it from the original's own.

**Tests:** `sync/conflict.test.ts › gives the conflicted copy none of the original's own derived-from edges, though its writer could have made them`.

### `versions/copy-once`

When a client repeats a write that wrote a conflicted copy under the same `Idempotency-Key`, the server MUST NOT write a second copy of the original.

**Reason:** a retry is the same edit, and a second copy would show the person a conflict they had once as two.

**Tests:** `sync/conflict.test.ts › links the conflicted copy to its original with one derived-from edge, whatever edge grants the writer holds`.

### `versions/copy-once-executed`

When the server executes again, under the same `Idempotency-Key`, a write that wrote a conflicted copy, the server MUST NOT write a second copy of the original or a second edge to it.

**Reason:** the record that answers a repeat can be gone when the repeat arrives, and the repeat is then executed rather than answered.

**Tests:** `compliance/copy-once-repeat.test.ts › is not written again, nor is a second edge to the original, when the repeat is executed because its record is gone`.

### `versions/copy-link-trash`

When the original of a conflicted copy is moved to the bin, the server MUST keep the copy's link to it.

**Reason:** a move to the bin keeps every edge of the item, so a restore brings the original back beside its copy.

**Tests:** `sync/conflict.test.ts › keeps the link while the original is in the bin, and a purge of the original takes the link and leaves the copy`, `› leaves the conflicted copy as it was when its original is purged, and when it is restored beside it`.

### `versions/copy-purge`

When the original of a conflicted copy is purged, the server MUST leave the copy as it was, its tags and its other edges included.

**Reason:** the copy holds the text the person lost, which a purge of the original does not decide about. The link goes with the original under `items/purge-edges`, and `derived-from` orphans the other end of a deleted item (`edges/orphan-shipped`).

**Tests:** `sync/conflict.test.ts › keeps the link while the original is in the bin, and a purge of the original takes the link and leaves the copy`, `› leaves the conflicted copy as it was when its original is purged, and when it is restored beside it`.

## A conflicted copy a client asks for

A client that holds content it cannot prove was based on the server's version keeps it beside the original by asking the server for a conflicted copy: `POST /items` naming `conflicted_copy_of` with the original's `id`, and an `id` of its own for the copy, so that a retry after a lost answer finds the same copy (`versions/copy-asked-repeat`). The server writes the copy, its tags, its edges and its link to the original in one step, which a client could not do with its own writes: `POST /edges` refuses an edge to an item in the bin (`edges/create-end-in-bin`), and the writer may hold no grant on `derived-from`.

### `versions/copy-asked`

When `POST /items` names `conflicted_copy_of` with the `id` of an item that the credential may read, a `type` that `versions/copy-asked-authorized` lets it write, and an `id` no item holds, the server MUST answer `201` with a conflicted copy of that item under that `id`, of the request's `type` and holding the request's `tier`, `occurred_at` and `properties`.

**Reason:** the copy is written under the original's source (`versions/copy-source`), so the credential needs read on the original and the right to write the request's type under that source (`versions/copy-asked-authorized`), and nothing more. The server judges the properties as it judges a create of that type (`versions/copy-judged`), and the copy meets its type's link and edge rules. The type may differ from the original's, because a device keeps content of the type it held, and the original may have moved to another type since; a copy refused for that alone would be refused on every release.

**Tests:** `compliance/conflicted-copy-asked.test.ts › writes a copy under the id asked, of the type and with the tier, occurred_at and properties named, under the original's source, at version 1, with no natural key, tagged and linked to its original`, `› writes a copy of another type than the original's, leaving off an edge whose type does not take the copy's type at its end`, `› replays a copy request under its Idempotency-Key with the answer it first gave`.

### `versions/copy-asked-authorized`

When `POST /items` names `conflicted_copy_of` with the `id` of an item the credential may read, the server MUST judge the credential's right to write the copy as `PATCH /items/{id}` judges the right to give an item under the original's `source` the request's `type`, the type's source allow-list under that source (`items/source-allow-list-patch`) included, whatever the original's own type and state, and answer a refusal as that write answers it.

**Reason:** the copy goes under the original's source (`versions/copy-source`), and a credential that may write the type under that source already writes under it, so the copy grants nothing the credential did not hold. A device that may edit an item another key wrote can then keep its unproven content beside that item, where judging the copy as a create naming the original's source would refuse it for a source the key does not hold and leave only a withdraw. The original's own type is not judged, because the copy leaves the original as it is. The server answers `404` for an original that is missing or that the credential may not read before it judges this (`versions/copy-asked-order`).

**Tests:** `compliance/conflicted-copy-asked.test.ts › judges the right to write the copy as giving the original the copy's type under its source: written by a key that may write the type under another source of its own, refused as that update is by a key that may not`, `compliance/conflicted-copy-asked-reach.test.ts › refuses a connector key a copy under the owner's source of a type its type map does not grant write on, whatever the mapping opens, and writes one where its type map grants it`, `› refuses a copy of a type whose source allow-list does not name the original's source 403 forbidden, as an update of the original into that type is`.

### `versions/copy-asked-connector`

If `POST /items` names `conflicted_copy_of`, the credential is a plugin's connector key, the original's `source` is not the key's own, and the key's type map does not grant write on the request's `type`, then the server MUST answer `403 type_not_permitted` as `plugins/reach-create-own-source` answers.

**Reason:** the copy goes under the original's source (`versions/copy-source`), and a connector key creates under a source other than its own only with a write its type map grants. A mapping that opens the owner's items of a type to the key for editing (`plugins/reach-owner-write`) does not let it make an item of that type under the owner's source, whatever type the original is.

**Tests:** `compliance/conflicted-copy-asked-reach.test.ts › refuses a connector key a copy under the owner's source of a type its type map does not grant write on, whatever the mapping opens, and writes one where its type map grants it`.

### `versions/copy-asked-in-bin`

When `POST /items` names `conflicted_copy_of` with the `id` of an item in the bin, the server MUST write the copy and its link to the original as it does for an item that is not in the bin.

**Reason:** the copy holds content the person would otherwise lose, and the link lets a restore of the original bring it back beside its copy (`versions/copy-link-trash`). The copy is given no other edge to an item in the bin (`versions/copy-edges-bin`).

**Tests:** `compliance/conflicted-copy-asked.test.ts › writes a copy of an original in the bin, linked to it`.

### `versions/copy-asked-order`

When `POST /items` names `conflicted_copy_of` with an `id` that no item holds, or that names an item the credential may not read, and the body is well formed, the server MUST answer `404 item_not_found` as `versions/copy-asked-missing` gives, before it judges whether the credential may write the request's `type`, whether the type is known, whether an item holds the `id` asked for the copy, or whether the request's properties meet the type.

**Reason:** any other answer would turn on the original, and so tell the credential that an item it may not read exists under that `id`. A body that is malformed (`properties` that is not an object, no `type`, an `id` that is not a well-formed id, or a field `versions/copy-asked-fields` refuses) is answered `400` first, since that answer turns on the request alone and tells the credential nothing of any item.

**Tests:** `compliance/conflicted-copy-asked.test.ts › answers item_not_found for an original that is missing or the key may not read, before it judges the type, the right to write it, the id or the properties`, `› answers a malformed body 400 before it asks for the original, whether that is missing or not`.

### `versions/copy-asked-edges-type`

When the server writes a conflicted copy of a type other than the original's, the server MUST NOT give it an edge whose type does not take the copy's type at the copy's end.

**Reason:** the copy takes the original's edges where it may hold them (`versions/copy-edges-own`), as it takes none that cardinality withholds (`versions/copy-edges-cardinality`). Leaving an edge off keeps the content the person wrote, where refusing the copy for it would leave that content blocked.

**Tests:** `compliance/conflicted-copy-asked.test.ts › writes a copy of another type than the original's, leaving off an edge whose type does not take the copy's type at its end`.

### `versions/copy-asked-fields`

If `POST /items` names `conflicted_copy_of` beside `source`, `source_id`, `version`, `mode`, `state` or `edges`, then the server MUST answer `400 validation_error` naming the first of them, and write nothing.

**Reason:** a conflicted copy takes the original's source (`versions/copy-source`), no natural key (`versions/copy-no-key`), version 1 (`versions/copy-version`), the state `active` and its edges from the original (`versions/copy-edges-own`), so a request that named any of them would ask for what it does not get.

**Tests:** `compliance/conflicted-copy-asked.test.ts › refuses a request naming what a copy takes from its original with 400 validation_error naming the first, and writes nothing`.

### `versions/copy-asked-id`

If `POST /items` names `conflicted_copy_of` and no `id`, then the server MUST answer `400 missing_required_field` naming `id`, and write nothing.

**Reason:** the copy's `id` is what lets a retry after a lost answer find the copy (`versions/copy-asked-repeat`), so a server that chose it would give a client that lost the answer no way to find the copy it made, and a second copy on every retry.

**Tests:** `compliance/conflicted-copy-asked.test.ts › refuses a request for a copy that names no id 400 missing_required_field naming id, and writes nothing`.

### `versions/copy-asked-tags`

When `POST /items` names `conflicted_copy_of` and `tags`, the server MUST give the copy the tags it names beside those `versions/copy-tags` gives it.

**Reason:** the device's own tag writes to the content it keeps belong to the copy, while the original keeps the tags it holds.

**Tests:** `compliance/conflicted-copy-asked.test.ts › gives the copy the tags it names beside the original's and conflicted-copy`.

### `versions/copy-asked-tags-held`

When `POST /items` names `conflicted_copy_of` for an original that holds 100 tags, and names no tag beyond those `versions/copy-tags` gives the copy, the server MUST answer `201` with the copy holding those tags.

**Reason:** the copy holds the tags of its original and `conflicted-copy`, so it holds one more than an original at the limit. A copy refused for that would leave the content the person wrote with nowhere to go.

**Tests:** `compliance/conflicted-copy-asked.test.ts › copies an original that holds 100 tags, and refuses only a request that adds a tag past the limit`.

### `versions/copy-asked-tags-limit`

If `POST /items` names `conflicted_copy_of` and `tags` that leave the copy more than 100 tags and more than `versions/copy-tags` gives it, then the server MUST answer `400 validation_error` naming `tags`, and write nothing.

**Reason:** a tag the request adds is judged as a plain tag add is (`items/tags-count`), on top of the tags the copy takes from its original.

**Tests:** `compliance/conflicted-copy-asked.test.ts › copies an original that holds 100 tags, and refuses only a request that adds a tag past the limit`.

### `versions/copy-asked-missing`

If `POST /items` names `conflicted_copy_of` with an `id` that no item holds, or that names an item the credential may not read, then the server MUST answer `404 item_not_found` and write nothing.

**Reason:** an answer that told the two apart would tell the credential that an item it may not read exists.

**Tests:** `compliance/conflicted-copy-asked.test.ts › answers item_not_found for an original that is missing or the key may not read, before it judges the type, the right to write it, the id or the properties`, `compliance/conflicted-copy-asked-reach.test.ts › refuses a connector key a copy under the owner's source of a type its type map does not grant write on, whatever the mapping opens, and writes one where its type map grants it`.

### `versions/copy-asked-id-taken`

If `POST /items` names `conflicted_copy_of` and an `id` that an item holds other than a copy `versions/copy-asked-recorded` records as asked for of that original that the credential may read, then the server MUST answer `409 id_reused` and write nothing.

**Reason:** a caller may name any `id`, so an item another writer placed at the `id`, or an item of the same type the caller made, would otherwise pass for the copy, and the content the device keeps would be taken as copied when it is not. A tag, a link or a `derived-from` edge does not make an item such a copy, since a writer can give one to any item. A copy the server makes under `conflict=auto` takes an `id` derived from the instance's secret for the same reason. An item of a type the credential may not read is answered as `items/create-id-unreadable` answers it, so the refusal names nothing of it.

**Tests:** `compliance/conflicted-copy-asked.test.ts › answers id_reused for an id another item holds, one tagged conflicted-copy with a derived-from edge to the original and a copy asked for of another original included, and names nothing of an item the key may not read`.

### `versions/copy-asked-id-first`

When `POST /items` names `conflicted_copy_of` with an original the credential may read and an `id` that an item holds, the server MUST answer as `versions/copy-asked-repeat` or `versions/copy-asked-id-taken` gives, before it asks whether the link the request names is free.

**Reason:** a copy that took a free link holds it afterward, so a repeat that asked the link first would find it taken by the copy itself and refuse the request that made it. Only a new copy is asked whether its link is free (`versions/copy-asked-link-kept`, `versions/copy-asked-link-taken`).

**Tests:** `compliance/conflicted-copy-asked.test.ts › answers a repeat whose link the copy took with the copy, asking the id before the link`.

### `versions/copy-asked-link-kept`

When `POST /items` names `conflicted_copy_of`, an `id` no item holds, and a non-empty value in the field its type names as `link_field` that no item of the type holds, the server MUST write the copy holding that value as its link.

**Reason:** the value is part of what the person wrote, and a copy that dropped it would lose a change the person made to the link without a word. No other item holds it, so the copy takes no item's place (`items/link-taken`).

**Tests:** `compliance/conflicted-copy-asked.test.ts › keeps a link no item holds, leaves off the link the original holds, and refuses one another item holds link_taken, writing nothing`.

### `versions/copy-asked-link-original`

When `POST /items` names `conflicted_copy_of`, an `id` no item holds, and, in the field its type names as `link_field`, the value the original holds as its link, the server MUST write the copy with no value in that field.

**Reason:** the original holds the value, so the content the copy keeps did not change it and nothing of the person's is lost by leaving it off; a copy that held it would take the original's place for a writer that finds items by link.

**Tests:** `compliance/conflicted-copy-asked.test.ts › keeps a link no item holds, leaves off the link the original holds, and refuses one another item holds link_taken, writing nothing`.

### `versions/copy-asked-link-taken`

If `POST /items` names `conflicted_copy_of`, an `id` no item holds, and, in the field its type names as `link_field`, a non-empty value that an item of the type other than the original holds, in any state, then the server MUST answer `409 link_taken` as `items/link-taken` gives, and write nothing.

**Reason:** the content changed the link to a value another item holds, so neither dropping the value nor taking it from that item keeps what the person wrote. The writer keeps the content and the person decides.

**Tests:** `compliance/conflicted-copy-asked.test.ts › keeps a link no item holds, leaves off the link the original holds, and refuses one another item holds link_taken, writing nothing`.

### `versions/copy-asked-atomic`

If any part of a write for `POST /items` naming `conflicted_copy_of` fails, then the server MUST write none of the copy, its tags, its edges and its link.

**Reason:** a copy without its link is a copy nobody finds beside its original, and a link without its copy names nothing.

**Tests:** `compliance/conflicted-copy-asked-reach.test.ts › writes none of the copy, its tags, its edges or its link when the write fails, and all of them when the same request does not`.

### `versions/copy-asked-repeat`

When `POST /items` names `conflicted_copy_of` and an `id` that a copy `versions/copy-asked-recorded` records as asked for of that original holds, and the credential may read that copy, the server MUST answer `200` with the copy as it stands and `acknowledged: true`, whatever link and properties the request names, and write no second link to the original, once `versions/copy-asked-authorized` lets the credential write the request's `type`.

**Reason:** a device that lost the answer sends the same request again under the `id` it kept, and must find the copy it made without overwriting an edit made to it since, even once the copy holds the link the request names. `items/create-repeat` covers a create that names no `conflicted_copy_of`. A repeat is answered only to a credential that could make the copy now, so one that has lost the right to write the type is refused as `versions/copy-asked-authorized` gives, and is not handed the copy.

**Tests:** `compliance/conflicted-copy-asked.test.ts › answers a repeat at the copy's id with the copy as it stands and acknowledged, whatever it names, after the copy was edited and lost its tag and link, and writes no second link`, `› answers a repeat whose link the copy took with the copy, asking the id before the link`, `› refuses a repeat from a key that has lost the right to write the type, as the first request would be`.

### `versions/copy-asked-recorded`

When the server writes a conflicted copy that `POST /items` asks for, the server MUST record with the copy the `id` of the original that `conflicted_copy_of` named, apart from the copy's tags, edges and properties, and keep that record whatever is later written to the copy.

**Reason:** `versions/copy-asked-repeat` and `versions/copy-asked-id-taken` judge an item at the asked `id` by this record, so a writer that tags an item `conflicted-copy`, gives it a link or an edge to the original, or removes the copy's tag or edge, neither makes an item pass for the copy nor makes the copy fail as one.

**Tests:** `compliance/conflicted-copy-asked.test.ts › answers a repeat at the copy's id with the copy as it stands and acknowledged, whatever it names, after the copy was edited and lost its tag and link, and writes no second link`, `› answers id_reused for an id another item holds, one tagged conflicted-copy with a derived-from edge to the original and a copy asked for of another original included, and names nothing of an item the key may not read`.

## A change of state

### `versions/state-keeps-version`

When `POST /items/{id}/transition`, `DELETE /items/{id}`, `POST /items/{id}/restore` or a `transition` run by `POST /items/bulk-actions` moves an item, the server MUST leave the item at the version it held.

**Reason:** the version counts writes to the item's own fields and `state` is not one. A version that moved on a state change would make an edit queued against the content it read stale for no change to that content.

**Tests:** `correctness/item-versioning.test.ts › moves neither the version nor its history on a transition, a delete or a restore`.

### `versions/state-keeps-history`

When `POST /items/{id}/transition`, `DELETE /items/{id}`, `POST /items/{id}/restore` or a `transition` run by `POST /items/bulk-actions` moves an item, the server MUST NOT add a snapshot to its history.

**Reason:** a snapshot recorded at a version that does not move would be a second snapshot under a number the next update records again.

**Tests:** `correctness/item-versioning.test.ts › moves neither the version nor its history on a transition, a delete or a restore`.

### `versions/state-moves-updated-at`

When `POST /items/{id}/transition`, `DELETE /items/{id}`, `POST /items/{id}/restore` or a `transition` run by `POST /items/bulk-actions` moves an item, the server MUST move the item's `updated_at`.

**Reason:** a client that watches for change watches `updated_at` and `state` beside the version.

**Tests:** `correctness/item-versioning.test.ts › moves updated_at on a transition, a delete and a restore, where it leaves the version`.

### `versions/cascade-keeps-version`

When a cascade moves an item to the bin or a restore brings it back, the server MUST leave the item's version and history as they were.

**Tests:** `correctness/item-versioning.test.ts › leaves the version and the history of an item a cascade trashed and restored as they were`.

### `versions/folder-revoke-version`

When `POST /folders/{id}/revoke` revokes an active folder, the server MUST advance the folder's version by one.

**Reason:** the revoke writes `revoked_at` as a property beside the state, and a write to a property is a write to the item's fields.

**Tests:** `compliance/folders.test.ts › moves the folder's version by one on a revoke, which writes revoked_at beside the state`.

## Edges

### `versions/edge-create-version`

When `POST /edges/bulk`, an `edges` list on `POST /items`, on `PATCH /items/{id}` or on a `POST /items/bulk` entry creates an edge, the server MUST give it version 1.

**Reason:** `edges/create-version` states the same for `POST /edges`.

**Tests:** `correctness/edges/edges-crud.test.ts › creates an edge at version 1 through a bulk page, an inline edge list and a folder`.

### `versions/edge-version-first`

If `PATCH /edges/{id}` names no `version`, then the server MUST answer `400 missing_required_field` with `details.field` `version`, before it looks for the edge.

**Reason:** a request that names no version is refused whether or not an edge holds the id, so the answer says nothing about the edge.

**Tests:** `compliance/edge-refusals.test.ts › names version in details.field where an update names none, and asks for it before it looks for the edge`.

### `versions/edge-stale-bare`

When `PATCH /edges/{id}` answers `409 version_conflict`, the server MUST carry `current`, holding the edge as it stands, and none of `ancestor`, `conflicting_fields` or `merge_policy`.

**Reason:** an edge has no history of snapshots to compare against, so offering any of the three would name a resolution that cannot be performed.

**Tests:** `compliance/edge-refusals.test.ts › answers a stale edge update with the edge as it stands and none of ancestor, conflicting_fields or merge_policy`.

### `versions/edge-update-race`

When two `PATCH /edges/{id}` writes that name one version arrive together, the server MUST write one and answer the other `409 version_conflict` with the edge as the first left it.

**Tests:** `compliance/edge-races.test.ts › lands one of two updates naming the same version`.
