# Items

An item is a typed record: an `id`, a `type`, `properties` the type validates, a `source` and `source_id`, a lifecycle `state`, a `tier`, an `occurred_at` and a `version`. Its tags and extensions live in its `metadata`.

## Every read

### `items/read-authorized-state`

When the server returns item data or related metadata, extensions, edges, history or occurrences, the server MUST authorize that data against the same item and relationship state from which it returns the data.

**Reason:** a retype between authorization and hydration must not disclose data added while the item is unreadable to the caller.

**Tests:** `compliance/item-read-boundary.test.ts › keeps item and metadata reads in the state that authorized them during a retype`, `› authorizes hydrated occurrences after a concurrent retype`, `› authorizes occurrence parent relationships with their source state`, `› keeps extensions, history, lookup and edge hydration in the authorized state`.

## Item link

An answered item carries two addresses. `web_url` shares the item. `app_url` opens it in an app on the same device.

### `items/item-web-url`

When the server answers an item, the server MUST include `web_url` as the origin of the sign-in address in force, then `/i/`, then the item's id.

**Tests:** `compliance/item-links.test.ts › answers web_url from the sign-in address, including localhost, a port and an IDN host`.

### `items/item-app-url`

When the server answers an item, the server MUST include `app_url` as `marfa://`, then the instance's id, a slash and the item's id.

**Tests:** `compliance/item-links.test.ts › answers app_url from the instance id`.

### `items/item-web-url-follows-address`

When the sign-in address changes, the server MUST answer an item's `web_url` on the next read from the sign-in address then in force.

**Tests:** `compliance/item-links.test.ts › answers the new web_url on the next read after the sign-in address moves`, `› answers every item in a list from the sign-in address of that read, and the next list from the address after it moves`.

### `items/item-web-url-trashed`

When the server answers a trashed item, the server MUST include `web_url` and `app_url`.

**Tests:** `compliance/item-links.test.ts › answers web_url and app_url on a trashed item`.

### `items/item-web-url-frame`

When the server sends an event frame that carries an item, the server MUST include `web_url` and `app_url` on that item.

**Tests:** `compliance/item-links.test.ts › answers web_url and app_url on an event frame`.

## Read only

A connector declares the types whose items it holds read only in its registration's `read_only_types` (`connectors/read-only-types-stored`). A key that holds an item's source can also mark that one item read only, with a reason a person can read, in the item's `read_only_reason`.

### `items/read-only-answered`

When the server answers an item, in a response, in an event frame or in an outbound webhook delivery, the server MUST include `read_only` as a boolean.

**Tests:** `compliance/connector-read-only.test.ts › reads an item read only while its connector declares the type, and editable once the declaration is gone`.

### `items/read-only-true`

While at least one connector registration whose key is neither revoked nor expired has an item's `source` as its key's own source or claims it, and every such registration lists the item's type in `read_only_types` and has a key that may write that type, the server MUST answer the item's `read_only` as `true`.

**Reason:** a connector that holds a type read only puts back an edit made in Marfa on its next run, so a client can show the item as locked.

**Tests:** `compliance/connector-read-only.test.ts › reads an item read only while its connector declares the type, and editable once the declaration is gone`, `› keeps an item editable while another connector that claims its source does not declare its type`.

### `items/read-only-reason-true`

While an item holds a `read_only_reason` and at least one connector registration whose key is neither revoked nor expired has the item's `source` as its key's own source or claims it and has a key that may write the item's type, the server MUST answer the item's `read_only` as `true`.

**Reason:** a service can refuse a change to one item, such as an event the owner may only view in a shared calendar, and the connector puts back an edit made in Marfa on its next run.

**Tests:** `compliance/connector-read-only.test.ts › marks one item read only with a reason under the key that holds its source, and clears it with null`, `› reads a marked item read only only while a registration that holds its source may write its type`.

### `items/read-only-false`

While an item holds no `read_only_reason`, and either no connector registration whose key is neither revoked nor expired has the item's `source` as its key's own source or claims it, or one such registration leaves the item's type out of `read_only_types`, the server MUST answer the item's `read_only` as `false`.

**Reason:** a client never locks an item a connector still accepts edits to.

**Tests:** `compliance/connector-read-only.test.ts › reads an item read only while its connector declares the type, and editable once the declaration is gone`, `› keeps an item editable while another connector that claims its source does not declare its type`.

### `items/read-only-key-gone`

While a connector registration's key is revoked or expired, the server MUST answer `read_only` on every item as if that registration did not exist.

**Reason:** a connector whose key no longer works cannot run, so it cannot put an edit back.

**Tests:** `compliance/connector-read-only.test.ts › reads an item editable once the key of the connector that held it is revoked`, `› reads an item editable once the key of the connector that held it expires`.

### `items/read-only-key-may-write`

While an item holds no `read_only_reason`, and a connector registration whose key is neither revoked nor expired has the item's `source` as its key's own source or claims it and has a key that may not write the item's type, the server MUST answer the item's `read_only` as `false`.

**Reason:** a connector whose key may not write a type cannot put an edit back to it.

**Tests:** `compliance/connector-read-only.test.ts › reads an item editable once the key of the connector that held it may no longer write its type`.

### `items/read-only-no-writer`

While no connector registration whose key is neither revoked nor expired has an item's `source` as its key's own source or claims it and has a key that may write the item's type, the server MUST answer the item's `read_only` as `false`, whatever `read_only_reason` the item holds.

**Reason:** a connector that is gone, or whose key may not write the type, cannot put an edit back, so a mark it left behind locks nothing.

**Tests:** `compliance/connector-read-only.test.ts › reads a marked item read only only while a registration that holds its source may write its type`.

### `items/read-only-mapped`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` is an item's type and the item's `source` is the key's own, the server MUST count that key as one that may write the item's type when it decides the item's `read_only`.

**Reason:** the connector writes its own items of a mapped type (`plugins/reach-target-own-source`), so one it declares read only puts back an edit made in Marfa as it does for its own types.

**Tests:** `compliance/connector-reach.test.ts › reads the connector's item of a mapped type read only while it declares the type, and editable once the kind is off`.

### `items/read-only-current`

When a connector registration, its key or the mapping of the plugin whose connector key it is changes, the server MUST answer `read_only` on every later read, every event frame sent after it and every outbound webhook delivery attempted after it as the registrations and keys then stand.

**Tests:** `compliance/connector-read-only.test.ts › reads an item read only while its connector declares the type, and editable once the declaration is gone`, `› reads an item editable once the key of the connector that held it is revoked`, `› reads an item editable once the key of the connector that held it may no longer write its type`, `compliance/connector-successor.test.ts › reads items read only by the types the next key declares, and by none the ended key did`.

### `items/read-only-replay`

When the server replays a kept answer that holds an item, the server MUST answer the item's `read_only` from the `read_only_reason` the kept answer holds and the connector registrations and their keys as they stand at the replay.

**Reason:** the reason is part of what the write stored, but the registrations are not, so a kept `read_only` would be stale once a registration changed.

**Tests:** `compliance/connector-read-only.test.ts › answers read_only on a replayed write as registrations stand at the replay`, `› answers a replayed write with the reason it stored and read_only as registrations stand at the replay`.

### `items/read-only-writable`

When a write names an item whose `read_only` is `true`, the server MUST NOT refuse it for that reason.

**Reason:** the connector that holds an item writes it under its own key, and it puts back an edit made in Marfa on its next run.

**Tests:** `compliance/connector-read-only.test.ts › reads an item read only while its connector declares the type, and editable once the declaration is gone`, `› marks one item read only with a reason under the key that holds its source, and clears it with null`.

### `items/read-only-reason-answered`

When the server answers an item, in a response, in an event frame or in an outbound webhook delivery, the server MUST include `read_only_reason` as the text the item holds, or `null` when it holds none.

**Reason:** a client shows a person why the item cannot be changed, beside `read_only`.

**Tests:** `compliance/connector-read-only.test.ts › marks one item read only with a reason under the key that holds its source, and clears it with null`, `› answers read_only_reason in an event frame and an outbound webhook delivery`.

### `items/read-only-reason-set`

When `POST /items`, `PATCH /items/{id}` or a `POST /items/bulk` entry names `read_only_reason` as text, the server MUST store that text as the item's `read_only_reason`.

**Tests:** `compliance/connector-read-only.test.ts › marks one item read only with a reason under the key that holds its source, and clears it with null`, `› sets and refuses read_only_reason in a POST /items/bulk entry as in a single write`.

### `items/read-only-reason-cleared`

When a write to an item names `read_only_reason` as `null`, the server MUST store the item with no `read_only_reason`.

**Tests:** `compliance/connector-read-only.test.ts › marks one item read only with a reason under the key that holds its source, and clears it with null`.

### `items/read-only-reason-kept`

When a write to an item leaves out `read_only_reason`, the server MUST keep the `read_only_reason` the item holds.

**Reason:** a person's edit, or another app's, leaves the connector's mark as the connector set it.

**Tests:** `compliance/connector-read-only.test.ts › keeps the mark through a write that leaves it out, and a move to the bin and back`.

### `items/read-only-reason-holder`

If a write names `read_only_reason`, `null` included, under a credential that holds the item's `source` neither as its own nor as one its key claims, then the server MUST refuse that write with the code `forbidden` and `details.source` naming the item's source, and write nothing.

**Reason:** the mark says what the service that the connector syncs allows, so only the key that holds the item's source may set or clear it.

**Tests:** `compliance/connector-read-only.test.ts › refuses read_only_reason from a key that does not hold the item's source, and changes nothing`, `› sets and refuses read_only_reason in a POST /items/bulk entry as in a single write`.

### `items/read-only-reason-invalid`

If a write names `read_only_reason` as anything other than `null` or text of 1 to 500 characters that is not only white space, then the server MUST answer `400 validation_error` with `details.field` naming `read_only_reason`, and write nothing.

**Tests:** `compliance/connector-read-only.test.ts › refuses a read_only_reason that is empty, only spaces, longer than 500 characters or not text`.

### `items/read-only-reason-version`

When a write changes only an item's `read_only_reason`, the server MUST write the item at its next `version`.

**Reason:** a device learns a mark from the item's next version.

**Tests:** `compliance/connector-read-only.test.ts › advances the version on a change to the mark alone and leaves the fingerprint and last_activity_at as they were`.

### `items/read-only-reason-fingerprint`

When a write changes only an item's `read_only_reason`, the server MUST leave the item's `fingerprint` as it was.

**Reason:** the mark is not content, so the fingerprint of the item's content stays the same (`versions/fingerprint-fields`).

**Tests:** `compliance/connector-read-only.test.ts › advances the version on a change to the mark alone and leaves the fingerprint and last_activity_at as they were`.

### `items/read-only-reason-activity`

When a write changes only an item's `read_only_reason`, the server MUST leave the item's `last_activity_at` as it was.

**Reason:** a mark is the service's state and not something a person did, so it does not move the item in the feed.

**Tests:** `compliance/connector-read-only.test.ts › advances the version on a change to the mark alone and leaves the fingerprint and last_activity_at as they were`.

### `items/read-only-reason-merge`

When a stale `PATCH /items/{id}?conflict=auto` names a version that only changes to `read_only_reason` have moved on from, the server MUST apply the write without a conflicted copy and keep the item's `read_only_reason`.

**Reason:** the mark is not a property, so it collides with no change a person makes.

**Tests:** `compliance/connector-read-only.test.ts › merges a stale conflict=auto write over a version only the mark moved, with no conflicted copy`.

## Every write

### `items/refusal-writes-nothing`

If the server refuses a write to an item, then the server MUST leave every item, tag, edge and extension as it was and announce nothing.

**Tests:** `compliance/claimed-sources.test.ts › refuses a source the key does not claim, naming it`, `compliance/field-enforcement.test.ts › device: no such field ships, and a body naming one is refused by name and stores nothing`, `correctness/dedup.test.ts › refuses a create naming an id that is not the item its natural key resolves`, `correctness/item-versioning.test.ts › refuses a retype into a type nothing registered, and moves nothing`, `compliance/links.test.ts › refuses a link on an update, in either mode and at a stale version`.

### `items/properties-limit`

If a write would make an item's properties longer than they are and longer, as JSON with no spaces, than the largest body the bulk write operations take, then the server MUST refuse the write with `request_too_large` and that number of bytes in `details.limit_bytes`.

**Reason:** an export, a backup and a restore take no item with longer properties (`archive/restore-item-over-cap`), so an item that outgrew them could not be kept. Changes to one item add up, so the cap on a body does not hold them.

**Tests:** `compliance/properties-limit.test.ts › take a write that brings them to exactly the limit, and refuse a byte more with 413 request_too_large, leaving the item as it stood`, `› are refused past the limit by %s, which leaves the item as it stood`, `› are refused past the limit for one item of a bulk action or a type move, which changes the others`, `› are refused past the limit for one record of an import, which writes the others`.

### `items/properties-limit-archived`

When an item's properties come to exactly what `items/properties-limit` allows, the server MUST take the item in an export and restore it from that export.

**Tests:** `compliance/properties-limit.test.ts › that come to the limit are exported, and restored whole onto another instance`.

### `items/properties-limit-shorter`

While an item's properties are longer than `items/properties-limit` allows, the server MUST take a write that makes them shorter or leaves them as they are.

**Reason:** an owner can lower `max_bulk_request_bytes` after an item was written, and must be able to correct the item.

**Tests:** `compliance/properties-limit.test.ts › already past the limit are read whole, and take a write that shortens them or leaves them as they are and none that adds to them`.

### `items/properties-limit-read`

While an item's properties are longer than `items/properties-limit` allows, the server MUST answer the item with all of them.

**Tests:** `compliance/properties-limit.test.ts › already past the limit are read whole, and take a write that shortens them or leaves them as they are and none that adds to them`.

## Creating an item

### `items/create`

When `POST /items` names a `type` and `properties` the type accepts, the server MUST answer `201` with the new `item` and its `metadata`.

**Tests:** `correctness/persistence.test.ts › item is retrievable by ID after creation`.

### `items/create-defaults`

When `POST /items` creates an item and names no `id`, `state` or `tags`, the server MUST answer an `item` with a UUIDv7 `id` the server minted, `version` 1, `state` `active` and an ISO 8601 `created_at`, and `metadata` with empty `tags`.

**Tests:** `correctness/persistence.test.ts › item is retrievable by ID after creation`, `correctness/lifecycle-transitions.test.ts › note starts in active state`.

### `items/create-client-id`

When `POST /items` names a lowercase UUIDv7 `id` that no item holds, the server MUST create the item under that `id`, on the item and on its `item.created` event.

**Reason:** a client that works offline names its items before the server sees them.

**Tests:** `sync/identity.test.ts › keeps the id a client mints for an item, on the item and on the event`.

### `items/create-id-format`

If `POST /items` names an `id` that is not a lowercase UUIDv7, then the server MUST answer `400 invalid_id`.

**Reason:** a lowercase UUIDv7 is 36 characters: groups of 8, 4, 4, 4 and 12 lowercase hexadecimal digits joined by hyphens, with the digit `7` first in the third group and one of `8`, `9`, `a` or `b` first in the fourth. Every statement that names an id as a lowercase UUIDv7 means this form.

**Tests:** `compliance/validation.test.ts › refuses a client-minted id that is not a lowercase UUIDv7`.

### `items/create-repeat`

When `POST /items`, without `mode: create_only` or `conflicted_copy_of`, names an `id` that an item of the same type, which the key may read, holds and names no natural key that resolves an item, the server MUST answer `200` with the stored item as it stands and `acknowledged: true`.

**Reason:** a client that lost the answer to its create sends it again, and must get the item it made without overwriting an edit made since.

**Tests:** `sync/acknowledged.test.ts › answers an item repeat with the stored item and announces nothing`, `correctness/dedup.test.ts › applies a create naming the id and the natural key of one item as an upsert onto it`.

### `items/create-repeat-silent`

When the server answers a create with `acknowledged: true`, the server MUST NOT announce an event for it.

**Tests:** `sync/acknowledged.test.ts › answers an item repeat with the stored item and announces nothing`.

### `items/create-id-other-type`

If `POST /items`, without `mode: create_only`, names an `id` that an item of another type holds, and the key may read that type, then the server MUST answer `409 id_reused` with `details.differs` naming `type`.

**Tests:** `sync/acknowledged.test.ts › refuses an item repeat whose body names a different type`.

### `items/create-id-unreadable`

If `POST /items` names an `id` that an item of a type the key may not read holds, then the server MUST answer `409 id_reused` naming neither that item's type nor any of its properties.

**Reason:** the key learns the id is taken, which it must to choose another, and nothing else about an item it may not read.

**Tests:** `compliance/unreadable-items.test.ts › POST /items naming the id of an item it cannot read learns the id is taken, and not the type`.

### `items/create-id-and-natural-key`

When `POST /items`, without `mode: create_only`, names both the `id` and the natural key of one item, the server MUST apply it as a natural-key upsert onto that item, as `items/natural-key-upsert` states.

**Reason:** the natural key decides before the id, so a connector that sends each item under its own id and its vendor's key updates the item on every sync.

**Tests:** `correctness/dedup.test.ts › applies a create naming the id and the natural key of one item as an upsert onto it`.

### `items/create-undeclared-key`

If `POST /items` carries a top-level body key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a dropped key is a request half performed and answered as success: `data` sent where the operation takes `properties` creates an empty item. Keys inside `properties` are the type's, not the operation's.

**Tests:** `compliance/field-enforcement.test.ts › device: no such field ships, and a body naming one is refused by name and stores nothing`, `› a key inside properties is the type's, and a create carrying one is written`.

### `items/no-device-field`

The server MUST NOT answer a `device` field on an item.

**Reason:** a column whose meaning each writer decides alone, which a caller could filter on though only that caller wrote it, is worse than none.

**Tests:** `compliance/field-enforcement.test.ts › device: no such field ships, and a body naming one is refused by name and stores nothing`.

### `items/no-device-filter`

If a filter names `device` as a field, then the server MUST answer `400 validation_error` naming it.

**Tests:** `compliance/field-enforcement.test.ts › device: the filter grammar does not know the name`.

## The source and the natural key

An item's natural key is its `source` and `source_id` together.

### `items/source-own`

When `POST /items` or a `POST /items/bulk` entry names no `source`, or the credential's own, the server MUST stamp the item with the credential's source.

**Tests:** `compliance/claimed-sources.test.ts › writes under a source the key claims, and the item carries it`, `compliance/field-enforcement.test.ts › source: a body naming a source the key does not claim is refused, naming it`.

### `items/source-claimed`

When `POST /items` or a `POST /items/bulk` entry names a source the credential's key claims (`keys-and-oauth/claims-answered`), the server MUST stamp the item with that source.

**Reason:** a key keeps writing under a claim it held before a prefix was reserved, whatever its spelling, an import source's included.

**Tests:** `compliance/claimed-sources.test.ts › writes under a source the key claims, and the item carries it`, `compliance/import-sources.test.ts › keeps an import source a key claimed before it was reserved for that key alone`.

### `items/source-unclaimed`

If `POST /items` or a `POST /items/bulk` entry names a source that is neither the credential's own, nor one its key claims, nor an import source `items/source-import` admits, then the server MUST refuse it `403 forbidden` with `details.source` naming that source.

**Tests:** `compliance/field-enforcement.test.ts › source: a body naming a source the key does not claim is refused, naming it`, `compliance/claimed-sources.test.ts › refuses a source the key does not claim, naming it`, `› refuses a bulk entry naming a source its key does not claim, and rolls an atomic page back`, `compliance/import-sources.test.ts › keeps an import source a key claimed before it was reserved for that key alone`.

### `items/source-import`

When a key or an app that may write an item's type names on `POST /items` or a `POST /items/bulk` entry an import source that `items/source-import-name` admits, whose type is the type the write declares, and that no key holds as its own source or claims and no connector holds, the server MUST stamp the item with that source.

**Reason:** an import source belongs to no credential, so two machines that import one export under one name land on one item without a claim. It is bound to one type, so it reaches only items of that type. It does give a writer of that type something its credential alone does not: the writer can learn that an import natural key of that type is taken, even where it may not read the item (`items/natural-key-unreadable`), and it can take a natural key first, so that a later import under that name lands on the item it made. The type gate, the type's source allow-list (`items/source-allow-list`) and every read stay as they are: a source filter (`types/source-filter`) names an import source to show its items, and a connector's mapping holds only under the connector key's own source. Moving an item's `source_id` and settling a tombstone stay with a credential that owns or claims the source (`items/update-source-id-forbidden`, `items/tombstone-settle-source`). No new key, claim or plugin may take an import source (`keys-and-oauth/claims-reserved`); a key or a connector that held one before the prefix was reserved keeps it as its own, and the import exception does not reach it. Changing an import source's name or mark requires `keys.manage`; a reader can list it when a visible item carries it. A restore keeps it unchanged, as it keeps every source but an app's. A browser session writes under no source it names, an import source included.

**Tests:** `compliance/import-sources.test.ts › lands one import source written by two keys on one item, with no claim`, `› refuses an import source to a key that may not write the entry's type`, `› lands an OAuth app's write under an import source on the item a key's write made`, `› keeps an import source a key claimed before it was reserved for that key alone`.

### `items/source-import-name`

If `POST /items` or a `POST /items/bulk` entry names a source that starts with `import:`, ignoring case, that the credential neither holds as its own nor claims, and that is not `import:` followed by a type identifier `types/id-grammar` admits, `/`, and a name of 1 to 64 characters that are each a lowercase letter `a` to `z`, a digit, `.`, `_` or `-`, then the server MUST refuse it `400 validation_error` with `details.field` naming `source`.

**Reason:** one import is one name in one type, so `Import:core.note/Notes` and `import:core.note/notes` are never two natural keys, and the name is safe in a path, a file name and a command line. A type identifier of at most 128 characters and a name of at most 64 keep the source within its 200 characters.

**Tests:** `compliance/import-sources.test.ts › refuses an import source name outside its grammar, naming source`.

### `items/source-import-type`

If `POST /items` or a `POST /items/bulk` entry names an import source that the credential neither holds as its own nor claims, whose type is not exactly the type the write declares, then the server MUST refuse it `400 validation_error` with `details.field` naming `source`.

**Reason:** an import source is bound to one type, so a writer of one type learns nothing of the natural keys of another. A type under it, or the type it is under, is another type. An item may be moved to another type and keeps its source; an import of that natural key under the old type then answers as `items/natural-key-unreadable` says, or `409 type_mismatch` to a key that may read the item (`items/natural-key-other-type`).

**Tests:** `compliance/import-sources.test.ts › refuses an import source bound to another type, a type under it included, naming source`.

### `items/source-allow-list`

When the server asks a type's source allow-list (`types/source-allowlist`) of a write to an item, the server MUST ask it of the source the write resolves to, on `POST /items` and on each `POST /items/bulk` entry.

**Reason:** a source a key claims carries no write past the allow-list.

**Tests:** `compliance/schema-enforcement.test.ts › asks it of every bulk entry, under the source the entry resolves to`, `› refuses an import source the allow-list does not name, and takes one it names`.

### `items/source-allow-list-item`

If a `POST /items/bulk` entry under `mode: upsert` resolves by its `id` or its natural key an item that is active or archived, and the source allow-list (`types/source-allowlist`) that names the type the item has after the write does not name the item's source, then the server MUST refuse it `403 forbidden` with `details.type`, `details.source` and `details.allowed`, whether or not the entry would leave the item as it stands.

**Reason:** an entry that resolves an item by its `id` writes the item under the source the item holds, not the one the entry names, so the list is asked of that source and of no other. `PATCH /items/{id}` (`items/source-allow-list-patch`) and a job that updates items (`items/source-allow-list-job`) ask it of the same source.

**Tests:** `compliance/schema-enforcement.test.ts › asks it of the source an item holds when a bulk entry updates the item by its id`, `› asks it of the source an item holds when PATCH, a bulk entry by its id and a bulk action update it`, `› asks it of the source an item holds when a bulk entry updates it by its natural key, as PATCH does`, `› asks it of the type a PATCH, a bulk entry and a type move leave the item with`.

### `items/source-allow-list-patch`

If `PATCH /items/{id}` names an item the key may write, and the source allow-list (`types/source-allowlist`) that names the type the item has after the write does not name the item's source, then the server MUST refuse it `403 forbidden` with `details.type`, `details.source` and `details.allowed`, whether or not the write would leave the item as it stands.

**Reason:** an item's source never moves after its create (`items/source-fixed`), so the source the write resolves to is the one the item holds, whichever credential sends it.

**Tests:** `compliance/schema-enforcement.test.ts › asks it of the source an item holds when PATCH, a bulk entry by its id and a bulk action update it`, `› asks it of the source an item holds when a bulk entry updates it by its natural key, as PATCH does`, `› asks it of the type a PATCH, a bulk entry and a type move leave the item with`.

### `items/source-allow-list-job`

If a job of `POST /items/bulk-actions` that updates properties, tiers or occurrence times, or the job of `POST /types/{id}/move`, reaches an item, and the source allow-list (`types/source-allowlist`) that names the type the item has after the write does not name the item's source, then the server MUST report the item in the job's `errors` with `code` `forbidden` and `details.type`, `details.source` and `details.allowed`.

**Reason:** a job changes each item it reaches under the source the item holds, as a single update does (`items/source-allow-list-patch`).

**Tests:** `compliance/schema-enforcement.test.ts › asks it of the source an item holds when PATCH, a bulk entry by its id and a bulk action update it`, `› asks it of the type a PATCH, a bulk entry and a type move leave the item with`.

### `items/source-fixed`

When `PATCH /items/{id}` names a `source`, the server MUST answer `400 validation_error`.

**Reason:** an item's source never moves after its create.

**Tests:** `compliance/claimed-sources.test.ts › keeps an item's source where its create put it`.

### `items/natural-key-upsert`

When `POST /items` without `mode: create_only`, or a `POST /items/bulk` entry under `mode: upsert`, names a `source_id` that, under the source it resolves to, an item of the declared type holds that is active or archived, names no `edges`, and the write changes a field of the item, the server MUST apply it as an update to that item, answered `200` at the item's next version, whichever credential sends it.

**Reason:** two keys that claim one source share its natural keys, so a connector's item is one item whichever of its keys writes it. A write that changes nothing returns the held version on `POST /items` (`versions/unchanged-upsert`) and is reported `skipped` in bulk (`items/bulk-unchanged`). A write that names `edges` is covered by the edge chapter (`edges/parts-late-binned`) and the version statements (`versions/update-edges-only`).

**Tests:** `correctness/dedup.test.ts › duplicate (source, source_id) upserts onto the existing item (natural-key upsert)`, `compliance/claimed-sources.test.ts › upserts onto one item from two keys claiming one source`, `› lands a bulk entry naming a claim on the claim's item, not on its own source's`, `compliance/create-only.test.ts › updates the item as before under mode upsert and under no mode`, `correctness/upsert-state-tags.test.ts › updates an archived item in place on POST /items and on POST /items/bulk, as it updates an active one`.

### `items/natural-key-merge`

When a create is applied as a natural-key upsert, the server MUST lay its `properties` over the item's.

**Tests:** `correctness/dedup.test.ts › merges a natural-key upsert's properties over the item's, and keeps its tags unless it names them`.

### `items/natural-key-tags`

When a create applied as a natural-key upsert names no `tags`, the server MUST leave the item's tags as they stand.

**Tests:** `correctness/dedup.test.ts › merges a natural-key upsert's properties over the item's, and keeps its tags unless it names them`.

### `items/natural-key-tags-named`

When a create applied as a natural-key upsert names `tags`, on `POST /items` or in an entry of `POST /items/bulk`, the server MUST replace the item's tags with the tags it names.

**Reason:** a connector's next run removes a tag a person added if the connector sends a tag list that omits it. An upsert without a tag list keeps the tags (`items/natural-key-tags`).

**Tests:** `correctness/upsert-state-tags.test.ts › replaces the tags of an item with the tags it names, removing a tag a person added, on POST /items and on POST /items/bulk`, `› replaces the tags of an archived item with the tags it names, as it does for an active one`.

### `items/natural-key-state`

When a create applied as a natural-key upsert names a `state`, on `POST /items` or in an entry of `POST /items/bulk`, the server MUST ignore the `state` it names.

**Reason:** a connector cannot bring an archived item back by naming `active`.

**Tests:** `correctness/upsert-state-tags.test.ts › ignores the state it names on POST /items and on POST /items/bulk, an archived item included`.

### `items/natural-key-concurrent`

When two `POST /items` without `mode: create_only` naming one natural key that no item holds arrive together, the server MUST create one item and apply every other as the natural-key upsert onto it.

**Tests:** `correctness/dedup.test.ts › lands concurrent creates of one natural key on one item`.

### `items/natural-key-other-type`

If the natural key of `POST /items`, without `mode: create_only`, resolves an item of a type other than the one the create declares, then the server MUST answer `409 type_mismatch`.

**Tests:** `correctness/dedup.test.ts › refuses an upsert whose natural key lands on an item of another type`.

### `items/natural-key-new`

When a create names neither a `source_id` that an item holds under its source nor an `id` that an item holds, the server MUST create a new item.

**Tests:** `correctness/dedup.test.ts › same source but different source_id is not a duplicate`, `› items without source/source_id are never duplicates`.

### `items/create-version-missing`

If `POST /items` names a `version` other than 0, and neither its `id` nor its natural key resolves an item, in the bin or out of it, then the server MUST answer `404 item_not_found` and create nothing, under `mode: upsert` and under `mode: create_only`.

**Reason:** a version names an item the writer read, as `items/bulk-version-missing` says for a bulk entry. A version of 0 says the writer read no item (`versions/create-claim-none`).

**Tests:** `sync/idempotency.test.ts › refuses a create naming a version for an item no id or natural key resolves, item_not_found, and creates nothing`.

### `items/natural-key-id-mismatch`

If `POST /items`, without `mode: create_only`, names a natural key that resolves an item and an `id` that is not that item's, then the server MUST answer `400 validation_error` with `details.field` `id`, `details.requested_id`, `details.existing_id`, `details.source` and `details.source_id`.

**Reason:** the natural key and the id each name an item, and writing onto either would ignore the other.

**Tests:** `correctness/dedup.test.ts › refuses a create naming an id that is not the item its natural key resolves`.

### `items/natural-key-unreadable`

If the natural key of `POST /items`, or of a `POST /items/bulk` entry under `mode: upsert`, resolves an item of a type the key may not read, then the server MUST refuse it `type_not_permitted` naming nothing of that item, before any other answer about it.

**Reason:** a key that shares a source with another can reach an item of a type it holds nothing on, and learns only that its natural key is taken.

**Tests:** `compliance/claimed-sources.test.ts › tells a key its natural key is taken, and nothing of an item it may not read`, `› refuses a create naming another id than the item its natural key resolves, to a key that may not read the item, without naming it`.

### `items/natural-key-trashed`

When the natural key or the `id` of `POST /items`, without `mode: create_only`, resolves an item in the bin, of the type the create declares, that the key may read, and `items/natural-key-expired` does not apply, the server MUST answer `200` with that item, still in the bin, and `acknowledged: true`.

**Reason:** a connector re-syncing an item the person trashed must neither bring it back nor fail.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › answers an item a person trashed as acknowledged and writes nothing, where an expired one beside it is replaced`, `› acknowledges a write that names the binned item's own id with its key, and writes nothing`, `compliance/cascade-marks.test.ts › marks an item a cascade trashed on the acknowledgement of a create naming its source and source id, and names the item trashed only to a key that may read its type`, `› marks an item a cascade trashed on the answer to a create repeated under its id, and names the item trashed only to a key that may read its type`.

### `items/natural-key-expired`

When the natural key of `POST /items`, without `mode: create_only`, resolves an item in the bin that records no mover (`trashed_by` null), of the type the create declares, and the create names no `id` or an `id` that no item holds, the server MUST create a new item from the write and answer `201`, whatever `version` and `read_edges` the write names.

**Reason:** the server reads an item in the bin with no mover recorded as one the `feed-expiry` job moved, which is how the job leaves it (`housekeeping/feed-expiry-no-mover`); every other way into the bin records the sign-in, key or app that moved it. An archive line of an item in the bin that records no `trashed_by` restores to the same state (`items/trash-archive-unrecorded`), so the server reads it the same way. The job moves an item to the bin that a connector's feed still lists, so the connector's next sync would otherwise be acknowledged for ever and the item never come back. Restoring the item would set its `restored_at`, and the job then leaves it in the feed for good (`housekeeping/feed-expiry-restored`), so the window would not start again; a new item starts the window from its own `created_at`. An item a person, a key or an app moved to the bin is another matter (`items/natural-key-trashed`): that was a choice. A `version` or `read_edges` names what the writer read of the item in the bin, which the new item is not (`versions/create-expired-version`, `edges/inline-read-expired`). A write that names the id of the item in the bin is a repeat of a create, answered under `items/natural-key-trashed`.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › creates a new item, moves the key off the binned one and announces both`, `› creates the item when the binned item went with its host`, `› creates the item under an id no item holds`, `› creates the item on a save through marfa_create`, `› answers an item a person trashed as acknowledged and writes nothing, where an expired one beside it is replaced`.

### `items/natural-key-expired-freed`

When the server creates an item under `items/natural-key-expired`, the server MUST remove the natural key from the item in the bin, as a new version of it announced with `item.updated`, in the write that creates the new item.

**Reason:** the key is held by one item at most, so a person who restores the item in the bin finds it without the key, and not a restore refused for a key the new item holds. The item stays in the bin, and a reader of the events sees the key leave one item before it arrives on the other.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › creates a new item, moves the key off the binned one and announces both`.

### `items/natural-key-expired-link`

When the server removes the natural key from the item in the bin under `items/natural-key-expired-freed` and the item's type names a `link_field`, the server MUST remove the link from the item in the same new version, with no value left in that field of its properties.

**Reason:** a link is one item's within its type, in any state (`items/link-taken`), so an item in the bin that kept its link would refuse the create with `409 link_taken` and roll the key back. The value goes from the properties beside the link, as a keep-both copy leaves it off (`items/link-keep-both`), so the properties and the link say the same.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › takes the link off the binned item with its key, so a create of a type with a link succeeds`.

### `items/natural-key-expired-restored`

When an item that `items/natural-key-expired-freed` took the natural key from is restored, the server MUST bring it back active with no natural key and no value in its type's `link_field`, and leave the key and the link with the new item.

**Reason:** the restore does not give back what the new item holds, so it is not refused for a key or a link the new item holds. An item of a type that requires its link field comes back without it, and its next edit must give one.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › brings the binned item back without the key, and the new item keeps it`, `› brings a binned item back without its link, and the new item keeps the link`, `› brings back a binned item of a type that requires its link without one, and refuses an edit that names none`.

### `items/natural-key-expired-once`

When two writes of `POST /items` name the natural key of an item in the bin that records no mover (`trashed_by` null), and each is one `items/natural-key-expired` applies to, the server MUST make one item of them, so that the one it admits second answers under `items/natural-key-upsert`.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › makes one item of two such writes sent at once`, `› applies a repeat of the write as an upsert onto the new item`.

### `items/natural-key-expired-bulk`

When a `POST /items/bulk` entry under `mode: upsert` names a natural key that resolves an item in the bin that records no mover (`items/natural-key-expired`), of the type the entry declares, and names no `id` an item holds, the server MUST create a new item from the entry, whatever `version` it names, report it `created`, and remove the natural key from the item in the bin as `items/natural-key-expired-freed` states.

**Reason:** the bulk door is how a connector syncs a page, so it meets the expired item as the single door does, and ignores a `version` there as `versions/create-expired-version` does. An entry that names an item a person trashed is still `skipped` (`items/bulk-trashed`). An entry that names the `id` of another item stays an `id` mismatch, whatever `version` it names, and writes nothing: the key stays on the item in the bin.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › creates the item for a bulk entry under upsert, and skips one that a person trashed`, `› creates the item for a bulk entry under upsert that names an id no item holds and a version`, `› refuses a bulk entry on an expired key that names the id of another live item and a version, and writes nothing`.

### `items/create-only-source`

When `POST /items` names `mode: create_only` and a `source_id` that an item holds under the create's source, live or in the bin, and the key may read the item's type, the server MUST answer `409 item_exists` with `details.existing_id` naming that item and `details.matched_by` `source_id`.

**Reason:** a caller that must never change an item silently, such as an agent repeating a create, learns that the key is taken and which item holds it. The bulk door reports the same case `skipped` with `reason: "duplicate_source"` (`items/bulk-create-only`).

**Tests:** `compliance/create-only.test.ts › refuses a source and source id an item holds, and leaves the item as it was`, `› refuses one that an item in the bin holds, and leaves it in the bin`.

### `items/create-only-id`

When `POST /items` names `mode: create_only` and an `id` that an item holds, live or in the bin, and names no natural key that resolves an item, and the key may read the item's type, the server MUST answer `409 item_exists` with `details.existing_id` naming that item and `details.matched_by` `id`.

**Reason:** `create_only` asks for no change, so the repeat of a create under the id the caller minted is a refusal naming the item, not the acknowledgment the same request gets without the mode (`items/create-repeat`). The bulk door reports the same case `skipped` with `reason: "duplicate_id"` (`items/bulk-create-only-id`).

**Tests:** `compliance/create-only.test.ts › refuses an id an item holds, of any type, and leaves the item as it was`, `› refuses one that an item in the bin holds, and leaves it in the bin`.

### `items/create-only-no-write`

When the server answers a `POST /items` `409 item_exists`, the server MUST NOT write.

**Tests:** `compliance/create-only.test.ts › refuses a source and source id an item holds, and leaves the item as it was`, `› refuses one that an item in the bin holds, and leaves it in the bin`, `› refuses an id an item holds, of any type, and leaves the item as it was`.

### `items/create-only-natural-key-first`

When `POST /items` names `mode: create_only`, a natural key that resolves an item and an `id` that another item holds, the server MUST answer `409 item_exists` naming the item the natural key resolves, with `details.matched_by` `source_id`.

**Reason:** the natural key decides before the id, as it does without the mode (`items/create-id-and-natural-key`) and on the bulk door (`items/bulk-create-only-id`).

**Tests:** `compliance/create-only.test.ts › names the item its natural key resolves before the one its id names`.

### `items/create-only-new`

When `POST /items` names `mode: create_only` and no item holds its natural key or its `id`, the server MUST create the item and answer `201` as it does without the mode.

**Tests:** `compliance/create-only.test.ts › creates an item no one holds the keys of`.

### `items/create-only-concurrent`

When two `POST /items` naming `mode: create_only` and one natural key that no item holds arrive together, the server MUST create one item and answer every other `409 item_exists` naming it.

**Reason:** the check and the write are one step, so two sends of one key cannot both find nothing.

**Tests:** `compliance/create-only.test.ts › creates one item when sends of one natural key arrive together`.

### `items/create-only-source-unreadable`

If the natural key of `POST /items` naming `mode: create_only` resolves an item of a type the key may not read, then the server MUST answer `403 type_not_permitted` naming neither that item nor its type.

**Reason:** the key learns only that its natural key is taken, as it does without the mode (`items/natural-key-unreadable`).

**Tests:** `compliance/create-only.test.ts › tells a key whose natural key an unreadable item holds nothing of the item`.

### `items/create-only-id-unreadable`

If `POST /items` naming `mode: create_only` names an `id` that an item of a type the key may not read holds, and a natural key that resolves no item, then the server MUST answer `409 id_reused` naming neither that item's type nor any of its properties.

**Reason:** the answer is the one the create gets without the mode (`items/create-id-unreadable`).

**Tests:** `compliance/create-only.test.ts › tells a key whose id an unreadable item holds nothing of the item`.

### `items/create-only-replay`

When a credential repeats a `POST /items` naming `mode: create_only` under one `Idempotency-Key`, the server MUST answer with the first answer's status and body, whichever it was, as `items/idempotency-replay` states.

**Reason:** a caller whose answer was lost learns whether its create wrote the item or an earlier one held the key, and does not mistake the item its own first send created for one that was already there.

**Tests:** `compliance/create-only.test.ts › answers a create repeated under one Idempotency-Key with its first answer, the item it created included`, `› replays the refusal of a create that found an item`.

### `items/create-only-mode`

If `POST /items` names a `mode` other than `upsert` or `create_only`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/create-only.test.ts › refuses a mode the door does not take`.

## Own time, tier and initial state

### `items/occurred-at-utc`

When a write to an item names an `occurred_at`, on any operation that writes one, the server MUST store and answer it in UTC at millisecond precision, as `YYYY-MM-DDTHH:mm:ss.sssZ`.

**Tests:** `compliance/canonical-time.test.ts › stores own time in UTC and orders and bounds it by instant`, `› normalizes bulk upserts, queued time updates and restored own time`.

### `items/occurred-at-stale-compare`

When the server compares an `occurred_at` in a write at a stale version with the stored one, the server MUST compare the two as instants.

**Tests:** `compliance/canonical-time.test.ts › normalizes a patch before comparing stale changes`.

### `items/occurred-at-form`

If a write names an `occurred_at` that is not an RFC 3339 date-time, being one with no zone, no seconds, a date alone, an hour of 24, a second of 60 or an offset written without its colon, then the server MUST refuse it `validation_error` with `details.field` `occurred_at`; a lowercase `t` or `z`, which RFC 3339 section 5.6 allows, is none of these faults, and the stored time is answered in uppercase.

**Reason:** a client states the instant it means, so the server guesses no zone, and every client reads one spelling the same way. A fraction of a second of any length is taken, and cut to milliseconds. The zone is `Z`, or `+` or `-` with hours and minutes as `hh:mm`.

**Tests:** `compliance/occurred-at-form.test.ts › refuses an occurred_at that %s, as it is not an RFC 3339 date-time`, `› takes an occurred_at with a zone, however it is spelled, as the instant it names`.

### `items/occurred-at-invalid`

If a write names an `occurred_at` that is not a timestamp, then the server MUST refuse it `validation_error` with `details.field` `occurred_at`.

**Tests:** `compliance/occurred-at.test.ts › refuses an occurred_at that is not a timestamp, naming the field`, `› names the field when a bulk page or a bulk action sends an occurred_at that is not a timestamp`.

### `items/occurred-at-range`

If a write names an `occurred_at` whose UTC year is outside 0000 to 9999, then the server MUST answer `400 validation_error`.

**Reason:** every stored instant then has the same width, so instants sort as text.

**Tests:** `compliance/canonical-time.test.ts › refuses a timestamp outside the four-digit UTC range`.

### `items/occurred-at-default`

When a create names no `occurred_at`, the server MUST set it to the item's `created_at`.

**Tests:** `compliance/occurred-at.test.ts › create without occurred_at defaults to created_at`, `› create with occurred_at preserves the value`, `› occurred_at persists on fetch`, `compliance/field-enforcement.test.ts › occurred_at: a specific ISO date is preserved`, `› occurred_at: a far-future ISO date is preserved`, `› occurred_at: a far-past ISO date is preserved`.

### `items/capture-coordinates`

When a write names `capture_latitude` or `capture_longitude`, the server MUST store the number as sent, whatever its range.

**Tests:** `compliance/field-enforcement.test.ts › capture coordinates are preserved verbatim, including out-of-range values`.

### `items/tier-new`

When a write creates an item, the server MUST give it the `tier` the write names, else, for a credential other than a plugin's connector key (`items/tier-connector`), the credential's `default_tier`, else `library`.

**Tests:** `compliance/tier-axis.test.ts › default-when-omitted is library`, `› credential default_tier stamps tier when client omits`, `› client per-item tier overrides credential default_tier`, `› uses the credential default and explicit tier on new bulk items ($mode, $defaultTier)`.

### `items/tier-connector`

When a plugin's connector key creates an item without naming a `tier`, the server MUST give it the `tier` of the enabled kind of its mapping whose `target_type` is the item's type, or `feed` where no enabled kind has that `target_type` or two such kinds name different tiers, never the key's `default_tier`.

**Reason:** the mapping is the one place the owner sets a connector's tier (`plugins/mapping-read`), and a new connector starts at the feed. A write that names a tier keeps it (`items/tier-new`).

**Tests:** `compliance/connector-reach.test.ts › gives a connector's new item the tier of its mapping, the feed by default, whatever the key's default_tier`.

### `items/tier-invalid`

If `POST /items`, `PATCH /items/{id}`, an entry of `POST /items/bulk` or an `update_tier` action of `POST /items/bulk-actions` names a `tier` other than `library` or `feed`, then the server MUST refuse it `validation_error` with `details.errors[0].path` `/tier`.

**Tests:** `compliance/refusal-entries.test.ts › points into what was sent, at every door that writes`.

### `items/tier-upsert`

When a natural-key upsert names no `tier`, on `POST /items` or `POST /items/bulk`, the server MUST leave the item's tier as it stands.

**Reason:** an item a person moved to the feed stays there through the connector's next sync.

**Tests:** `compliance/tier-axis.test.ts › keeps an item's tier through a natural-key re-sync on both doors`.

### `items/initial-state`

When a create names a `state` the type's lifecycle can reach from `active`, the server MUST create the item in that state.

**Tests:** `correctness/lifecycle-transitions.test.ts › refuses an initial state the type's lifecycle cannot reach, and stores one it can`.

### `items/initial-state-refused`

If a create names a `state` the type's lifecycle cannot reach from `active`, then the server MUST answer `400 validation_error`.

**Tests:** `correctness/lifecycle-transitions.test.ts › refuses an initial state the type's lifecycle cannot reach, and stores one it can`, `compliance/bulk.test.ts › leaves a state alone on an entry that resolves an item rather than creating one`.

### `items/initial-state-bulk-update`

When a `POST /items/bulk` entry resolves an existing item, the server MUST ignore the entry's `state`.

**Reason:** the update the entry describes does not read `state`, so refusing it would roll a page back over a field the write ignores.

**Tests:** `compliance/bulk.test.ts › leaves a state alone on an entry that resolves an item rather than creating one`, `correctness/upsert-state-tags.test.ts › ignores the state it names on POST /items and on POST /items/bulk, an archived item included`.

## Property values

### `items/property-verbatim`

When a write stores a string property, the server MUST answer it back unchanged, emoji, ZWJ sequences, right-to-left text, zero-width characters and HTML included.

**Tests:** `compliance/adversarial.test.ts › stores emoji and ZWJ sequences unchanged`, `› stores mixed RTL and LTR text unchanged`, `› stores zero-width characters unchanged`, `› stores HTML and script text as plain data, unchanged`.

### `items/property-empty-string`

When a write names an empty string for a property, the server MUST store it as that property's value.

**Tests:** `compliance/validation.test.ts › accepts item with minimal valid properties`.

### `items/property-nul`

If a write names a string property containing U+0000, then the server MUST answer `400 invalid_properties` naming the field.

**Tests:** `compliance/validation.test.ts › refuses a NUL in a string property, naming the field`.

### `items/property-length-cap`

If a write leaves an item with a string property longer than the length its field allows, and the write is a create, changes that property's value or moves the item to another type, then the server MUST answer `400 invalid_properties` naming the field.

**Reason:** a create, an update, a bulk write and a move are each judged by the type the item would hold the value under, so a move can be refused for a value that was allowed where it stood. A value the write leaves as it is stands (`items/property-length-held-over`).

**Tests:** `compliance/validation.test.ts › refuses a string one unit over the default length cap, naming the field`, `compliance/adversarial.test.ts › refuses a body over the field's length cap with invalid_properties`, `compliance/body-field-length.test.ts › holds a create, an update and a bulk write to the body's length`, `compliance/body-field-length.test.ts › refuses a move that puts a long body under a shorter field, and keeps the item`.

### `items/property-length-declared`

Where a string field declares a `max_length`, the server MUST allow it that many characters and no more.

**Reason:** a field's own `max_length` wins over either default, lower or higher.

**Tests:** `compliance/body-field-length.test.ts › lets a body field's own max_length win, lower or higher`.

### `items/property-length-body`

Where a string field declares no `max_length` and its type names it as `display_hints.body_field`, the server MUST allow it 1,000,000 characters and no more.

**Reason:** a body holds a whole document. The hint is read nearest type first (`types/read-display-hint`), so a child naming another field gives its parent's body the default for other text. The next limit is the request size, which 1,000,000 characters of multi-byte text, or of text JSON escapes, can pass.

**Tests:** `compliance/validation.test.ts › stores a body at the field's length cap intact`, `compliance/body-field-length.test.ts › follows a body a type names, inherits or renames`, `compliance/body-field-length.test.ts › gives core.event's description the body's length, and a child that renames its body puts it back`, `compliance/body-field-length.test.ts › answers the same at each limit for a character outside the Basic Multilingual Plane`.

### `items/property-length-default`

Where a string field declares no `max_length` and its type does not name it as `display_hints.body_field`, the server MUST allow it 100,000 characters and no more.

**Reason:** the limit follows what a type names, not what a field is called, so a field called `body` on a type that names no body takes this default.

**Tests:** `compliance/validation.test.ts › refuses a string one unit over the default length cap, naming the field`, `compliance/body-field-length.test.ts › holds a field called body to 100,000 where the type names no body`, `compliance/body-field-length.test.ts › answers the same at each limit for a character outside the Basic Multilingual Plane`.

### `items/property-length-hint-changed`

When a replacement of a type changes its `display_hints.body_field`, the server MUST leave every value items of the type hold as it is.

**Tests:** `compliance/body-field-length.test.ts › keeps a long value when the type names another body, takes an edit that leaves it, and refuses an edit that changes it`.

### `items/property-length-held-over`

If an item holds a string value longer than its field allows, then the server MUST NOT refuse an update of the item for that value unless the update changes the property's value or moves the item to another type.

**Reason:** an edit to an item's title is not the write that has to shorten another property, and a synced file sends every property back, so naming the value unchanged is not a change (`types/field-tightened-held`). A write that changes the value is judged as a create is (`items/property-length-cap`). The value stays readable meanwhile, and the type can be changed back.

**Tests:** `compliance/body-field-length.test.ts › keeps a long value when the type names another body, takes an edit that leaves it, and refuses an edit that changes it`.

### `items/property-length-units`

When the server measures a string property against a length cap, the server MUST count Unicode characters (scalar values).

**Reason:** a character outside the Basic Multilingual Plane counts once, however a client encodes it, so the server and a working copy give the same verdict (`device/declared-checked`).

**Tests:** `compliance/body-field-length.test.ts › answers the same at each limit for a character outside the Basic Multilingual Plane`, `device/property-validation-live.test.ts › matches a real server's field decisions and keeps queued writes across a catalog change`.

### `items/property-invalid`

If a write leaves out a property its type requires, or names one the type declares with a value of another shape, then the server MUST answer `400 invalid_properties` with `details.errors[].path` naming it.

**Tests:** `compliance/validation.test.ts › rejects core.entity with no properties with invalid_properties naming name`, `compliance/core-message.test.ts › rejects a message missing from with invalid_properties naming it`, `compliance/entity-subtypes.test.ts › rejects entity without required name with invalid_properties naming it`, `compliance/highlight.test.ts › rejects a highlight missing the required text property`, `compliance/thumbnails.test.ts › refuses a thumbnail over the cap or not an image, naming the field`.

### `items/property-number-exact`

If a write to `POST /items`, `PATCH /items/{id}`, the `patch` of `POST /items/bulk-actions`, the `defaults.properties` of `POST /folders` or `PATCH /folders/{id}`, the `properties` of `POST /edges` or `PATCH /edges/{id}`, or the data of `PUT /items/{id}/extensions/{namespace}` names a value, at any depth, that is a whole number written with digits other than the shortest decimal that reads back as the same IEEE 754 double (`items/property-number-kept`), then the server MUST answer `400 invalid_properties` with `details.errors` naming the first such value in `path`, as `/properties/list/1`, and no other, with the message `Must be a whole number that Marfa serves back with the same digits, not <digits>, which it serves as <served>. An integer field takes a whole number from -9007199254740991 to 9007199254740991, and a property that takes text takes it as a string.`, leaving out `, which it serves as <served>` where the float is infinite.

**Reason:** the server holds a number as an IEEE 754 double, the number a JSON client in Swift or JavaScript holds, and serves it in those shortest digits, so `1500000000000000001` would be stored and served back as `1500000000000000000`, and `1152921504606846976` (2^60) as `1152921504606847000`, with nothing said. The same holds for `-0`, which the float keeps as negative zero and the server serves as `0`. An app that compares 64-bit integers reads either as a different number. A caller who needs the digits sends a string to a property that takes text; an integer field holds only whole numbers up to 2^53 - 1 and refuses a string, and a number field holds a float. A device refuses the same numbers with the same message (`device/number-exact`).

**Tests:** `compliance/exact-integers.test.ts › refuses %s in a property of a create, nested at any depth, and stores nothing`, `› refuses %s in an update, a bulk entry, a bulk action's patch and a folder's defaults`, `› refuses %s in the properties of an edge, a bulk entry of edges and the data of an extension`, `device/property-validation-live.test.ts › refuses %s in a declared number, an undeclared property, an array and a nested object on both paths with one message`.

### `items/property-number-exact-bulk`

If an entry of `POST /items/bulk` or `POST /edges/bulk` names a value `items/property-number-exact` refuses, then the server MUST answer `400 invalid_properties` for the whole batch, with the entry's position in `details.index`, and write none of its entries.

**Tests:** `compliance/exact-integers.test.ts › refuses %s in an update, a bulk entry, a bulk action's patch and a folder's defaults`, `› refuses %s in the properties of an edge, a bulk entry of edges and the data of an extension`.

### `items/property-number-kept`

When a write names a property whose value is a whole number written with the shortest decimal that reads back as the same IEEE 754 double, or a number written with a fraction or an exponent, the server MUST take it as the double it names, whatever its size, and serve it back as the shortest decimal that reads back as that double, in fixed notation from 1e-6 up to below 1e21 and otherwise with an exponent and its sign, such as `1e+21` and `1.5e-7`.

**Reason:** every whole number a double holds exactly up to 2^53 is written in those digits, except `-0`, which `items/property-number-exact` refuses, and so is `1152921504606847000`, which the server serves for a stored 2^60, so a value read back can be written back and read again as the same number. A number with a fraction or an exponent names a float, not digits.

**Tests:** `compliance/exact-integers.test.ts › keeps %s as the number a float holds`, `› leaves the digits of a string alone`, `device/property-validation-live.test.ts › keeps %s on both paths as the same stored number`, `› keeps a large number in the digits a float is served as inside an array and a nested object on both paths`, `› holds the digits %s as written on the server and in the local item, before and after a drain`.

### `items/property-named-as-own-field`

While an item holds a property whose name `types/field-shadows-item` lists, the server MUST answer the item's own field under that name at the top level of the item, and the property under `properties`.

**Reason:** a type stored before a release reserved a name keeps its field of that name (`types/replace-reserved-name-held`). A filter and a sort name the property as `properties.<name>`, so the two never meet.

**Tests:** `compliance/restore-definitions.test.ts › answers an item's own field apart from a property of the same name, and filters by the property`.

### `items/property-name-empty`

If a write names a property with no characters, other than an archive restore, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/odd-input.test.ts › refuses a property named with no characters`, `› refuses a tag or property name the item doors refuse`, `› accepts valid tags and property names and refuses invalid ones on each write`, `correctness/clear-properties.test.ts › refuses an empty name, as it refuses an empty property name`.

### `items/create-null-optional`

When a create that makes an item carries a null for a field its type declares and does not require, or for `attachments` or `links`, the server MUST make the item without that field.

**Reason:** a null on an optional field means the field is unset. A null on a property the type does not declare is held as the value it is.

**Tests:** `compliance/validation.test.ts › leaves out a create's null on a declared optional field, and keeps one on an undeclared property`.

### `items/property-order-create`

When a create makes an item, the server MUST answer its properties with the fields the type declares first, in the order a read of the type lists them, then every other property in the order the write sent it, on the write's answer, a read by id and a listing.

**Tests:** `compliance/validation.test.ts › orders properties by the type's fields, then by the order they were sent`, `› puts no property ahead of the type's own that a read of the type does not list`.

### `items/property-order-merge`

When a merge writes an item's properties, through `PATCH /items/{id}`, a natural-key upsert or a `replace` at a stale version, the server MUST keep the properties the item holds in their places and put each one it adds after them, in the order sent.

**Tests:** `compliance/validation.test.ts › keeps the order a merge finds and adds after it, and takes the order a whole edit sends`, `› keeps the order a whole edit behind the item finds, as a merge does`, `compliance/property-order.test.ts › adds a view's new settings in the order the change sent them`.

### `items/property-order-replace`

When `PATCH /items/{id}` under `properties_mode: replace` names the version the item holds, the server MUST answer the properties in the order the write sent them.

**Tests:** `compliance/validation.test.ts › keeps the order a merge finds and adds after it, and takes the order a whole edit sends`.

### `items/property-order-index`

The server MUST give a property whose name reads as a number no place of its own, ordering it as it orders any other property under `items/property-order-create`, `items/property-order-merge` and `items/property-order-replace`.

**Reason:** a client in any language gets the order the rules give; no name moves ahead of another for reading as a number.

**Tests:** `compliance/property-order.test.ts › answers the properties in the order they were written, names that read as numbers included`.

### `items/thumbnail-format`

If a write names a `thumbnail` that is not `data:image/png;base64,`, `data:image/jpeg;base64,` or `data:image/webp;base64,` followed by canonical base64 of at most 16 KiB decoded whose leading bytes carry that format's signature, then the server MUST refuse it `invalid_properties` naming the field.

**Tests:** `compliance/thumbnails.test.ts › refuses a thumbnail over the cap or not an image, naming the field`, `› refuses a thumbnail that is not an image on an update and inside a bulk page`, `› refuses a thumbnail over the cap or not an image on a create and an update, naming the field`.

### `items/thumbnail-inline`

The server MUST answer an item's `thumbnail` as a property on every operation and event that answers the item.

**Reason:** a device holds the thumbnail with the item and never fetches it (`device/thumbnail-from-item`).

**Tests:** `compliance/thumbnails.test.ts › travels inside its item on a get, a list, an event frame and an export`.

### `items/thumbnail-not-searched`

The server MUST NOT match an item's `thumbnail` in full-text search.

**Tests:** `compliance/thumbnails.test.ts › is not found by a search that finds the same token in a body`, `› is not found after an update writes it, where the same token in a body is`.

## Tags on a create

### `items/tags-empty`

When a create names an empty `tags` list, the server MUST store the item with `tags` `[]`.

**Tests:** `correctness/tags.test.ts › accepts empty tags array`, `compliance/validation.test.ts › accepts item with empty tags array`.

### `items/tags-count`

If a write names more than 100 tags, or would leave an item more than 100 tags and more than it held, on a create or any tag operation, then the server MUST refuse it `validation_error`.

**Tests:** `compliance/item-limits.test.ts › refuses a create carrying more than 100 tags, and takes one of 100`, `› refuses a tag write that would leave an item more than 100 tags, on each tag operation`, `compliance/bulk-limits.test.ts › refuses an update_tags action adding more than 100 tags`, `compliance/item-limits.test.ts › refuses a tag add naming more than 100 tags even when they are copies of one, and stores nothing`.

### `items/tag-text`

If a write other than an archive restore carries a tag that is empty, holds only Unicode `White_Space` or exceeds 128 characters, then the server MUST answer `400 validation_error`.

**Reason:** every tag the server holds stays nameable in the path that removes it.

**Tests:** `compliance/odd-input.test.ts › refuses an empty, blank or over-long tag, and takes one of 128 characters`, `› refuses a tag or property name the item doors refuse`, `› accepts valid tags and property names and refuses invalid ones on each write`.

### `items/tag-dot-segment`

If a write other than an archive restore carries a tag that is exactly `.` or `..`, then the server MUST answer `400 validation_error` with a `details.errors[].message` that names the tag.

**Reason:** a URL parser drops a `.` or `..` path segment, so `DELETE /items/{id}/tags/{tag}` (`items/tags-remove`) could never name such a tag.

**Tests:** `compliance/odd-input.test.ts › refuses a tag that is . or .., naming it, and takes ._ and ...`.

## Refusals on create

### `items/create-no-type`

If `POST /items` names no `type`, then the server MUST answer `400 missing_required_field` with `details.field` `type`.

**Tests:** `compliance/error-codes.test.ts › rejects item without type`, `compliance/adversarial.test.ts › valid JSON with no type returns 400 missing_required_field`.

### `items/create-malformed-type`

If a write names a type identifier that the grammar refuses, then the server MUST answer `400 validation_error` with `details.errors[].path` naming the field.

**Tests:** `compliance/error-codes.test.ts › rejects item with malformed type identifier`.

### `items/create-unknown-type`

If a write names a well-formed type identifier that nothing registered, and the key may write it, then the server MUST answer `400 unknown_type`.

**Tests:** `compliance/type-registry.test.ts › rejects item with an unregistered type`.

### `items/create-type-not-permitted`

If a key writes an item of a type its type map does not grant write on, other than as `plugins/reach-target-own-source` or `plugins/reach-owner-write` allows, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/error-codes.test.ts › rejects creation of out-of-scope type`.

### `items/system-types`

If any key the API can mint writes a `system.*` type through an item operation, then the server MUST answer `403 type_not_permitted`, whatever the key's type map grants.

**Reason:** a `system.*` item is written only through its own operation, such as `items/folder-create` or `views/create`.

**Tests:** `compliance/system-types.test.ts › rejects system.* writes from every key the API can mint`, `› refuses a system.folder write on every item door, from a key the folder door admits`, `› refuses a system.view write on every item door, from a key the view door admits`.

## Reading

### `items/hidden-types`

The server MUST leave each item of a hidden type, a type under the root `system` or `app`, out of every operation that lists, searches, counts or reads items in bulk, except the bin (`items/hidden-types-bin`), a backup, `GET /export`, a transfer export that names the hidden type exactly (`transfers/export-type-hidden`), and a request that names `include=hidden` or names the hidden type exactly (`search-and-filters/type-hidden-exact`).

**Reason:** a `system.*` item is the server's own record and an `app.*` item is an app's own machinery, so neither belongs among the items a person reads. A listing, a search or a count returns them only when it asks for hidden items or names a hidden type exactly, and a type named opens only the items of that hidden type and its hidden subtypes. A `system.*` item is also written only by the server (`items/system-types`), which an `app.*` item is not: an app writes its own through the item operations. A backup carries every item, and `GET /export` carries hidden items in the states and types it selects, while a transfer export by filter alone leaves hidden items out as a listing does, and the bin is how a person recovers what was deleted.

**Tests:** `compliance/hidden-types.test.ts › leaves an app item out of a listing, in either tier, unless the listing asks for hidden items`, `› leaves an app item out of a search unless the search asks for hidden items`, `› leaves an app item out of the counts unless they ask for hidden items`, `› leaves an app item out of a view, and its type out of the overview`, `› omits app items from lookup and title search and returns them in a bulk read with include=hidden`, `› still lets the app write, read and change its own hidden item through the item doors`, `› opens a type filter to the hidden type it names and no other, though a visible type it names has that other as a subtype`, `› opens no hidden type to a wildcard, which narrows hidden items only where include=hidden asks for them`, `device/hidden-types-live.test.ts › holds no app item in a slice of every type, by hydration or by event, and holds a user item the same way`.

### `items/hidden-types-bin`

When a caller lists the bin, restores an item from it or purges one, the server MUST treat an `app.*` item in the bin as it treats an item of any other type the caller's type map reaches.

**Reason:** the bin is how the owner, or an app the owner allowed, recovers what was deleted, and an item an app deleted is recoverable the same way, with its deletion date. Only a `system.*` item, which the server revokes and never bins, is outside it.

**Tests:** `compliance/hidden-types.test.ts › lists an app item in the bin, and restores and purges it, as it does any item the type map reaches`.

### `items/hidden-types-webhooks`

If an item is of a hidden type that a webhook's `type_filter` does not ask for under `items/hidden-types-webhooks-asked`, then the server MUST NOT deliver an event about the item to that webhook.

**Reason:** a webhook posts outside the instance, so an owner who asks for no type is told about their own items and not what apps keep for themselves (`items/hidden-types`). An event is judged when it is matched to the webhook and again at each attempt, so a webhook made before, a retry and a redelivery are judged alike, and an item already purged is judged by the type its event carries. An edge event is not about one item (`events/webhook-filter-edges`).

**Tests:** `compliance/hidden-types.test.ts › sends a webhook no event of a hidden item unless its type_filter asks for the type`, `› sends a webhook whose type_filter names a visible type no event of a hidden subtype of it`, `› cancels a redelivery of a hidden item's event once the type_filter no longer asks for its type`.

### `items/hidden-types-webhooks-asked`

While a webhook's `type_filter` is a hidden type written exactly, or a pattern under `app.`, the server MUST deliver to it the events about each item of a hidden type that the filter selects and the webhook's credential may read.

**Reason:** a webhook takes no `include`, so a pattern under `app.` is how an owner asks for an app's types, where a listing opens none to a wildcard (`search-and-filters/type-hidden-exact`). A pattern under `system.` asks for nothing, as in a listing.

**Tests:** `compliance/hidden-types.test.ts › sends a webhook no event of a hidden item unless its type_filter asks for the type`.

### `items/get`

When a key sends `GET /items/{id}` for an item it may read that is not in the bin, the server MUST answer `200` with the `item` and its `metadata`, every field as the write that made it stored it.

**Tests:** `correctness/persistence.test.ts › item is retrievable by ID after creation`, `› all fields are preserved after round-trip`.

### `items/get-matches-list`

The server MUST answer an item's `type`, `state`, `properties` and `created_at` the same by id as in a listing.

**Tests:** `correctness/persistence.test.ts › item data is consistent across getItem and listItems`.

### `items/found-after-create`

When an item is created, the server MUST find it in a listing and in full-text search from the create's answer on.

**Tests:** `correctness/persistence.test.ts › item appears in listItems after creation`, `› item appears in search results after creation`.

### `items/get-malformed-id`

If an operation on an item or a folder names an id that is not a lowercase UUIDv7, then the server MUST answer `400 invalid_id`.

**Tests:** `compliance/error-codes.test.ts › rejects request with malformed ID`, `compliance/extensions.test.ts › answers 404 for an unknown item and 400 for a malformed id on every door`, `compliance/folders.test.ts › refuses a change naming no version or no setting, and one to an id that is not a folder`.

### `items/get-missing`

If `GET /items/{id}` names an id no item holds, an item of a type the key may not read, or, with no `state`, an item in the bin, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/error-codes.test.ts › returns 404 for non-existent item`, `correctness/trash.test.ts › deleted item returns 404 on direct get`, `compliance/state-default.test.ts › a read by id answers an archived item and refuses one in the bin`.

### `items/get-state`

When `GET /items/{id}` names a `state` and the item is of a type the key may read, the server MUST answer `200` with the item if the states `state` names hold the item's state, and `404 item_not_found` if they do not, reading `state` as a listing reads it (`search-and-filters/state-named`).

**Reason:** a client that holds the id of an item in the bin reads it with `state=trashed` or `state=any`, as the listing of the bin already shows it, instead of meeting a `404` it cannot act on.

**Tests:** `compliance/state-default.test.ts › a read by id that names states answers an item in one of them, the bin included, and refuses the rest`.

### `items/get-state-invalid`

If `GET /items/{id}` names a `state` that is empty, holds a value that is not a state, or holds `any` beside another state, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/state-default.test.ts › refuses a state that is not a state, on every door that reads items`.

### `items/bulk-get`

When a key sends `POST /items/bulk-get` with `ids`, the server MUST answer `200` with `data` holding each item it may read that is not in the bin, and is not a hidden item (`items/hidden-types`) unless the request's `include` holds `hidden`, once each, in the order the request named them.

**Tests:** `compliance/bulk-get.test.ts › returns the requested items by id`, `› omits ids that do not resolve rather than erroring`, `compliance/links.test.ts › looks items up by id in every state, where bulk-get leaves the bin out, and leaves a system item out`, `compliance/reach.test.ts › answers a system item to a bulk read under a reach only when include names hidden`.

### `items/bulk-get-omits`

When `POST /items/bulk-get` names an id that no item holds, or that holds an item the key may not read, the server MUST leave it out of the answer rather than refuse the request.

**Tests:** `compliance/bulk-get.test.ts › omits an id whose type the key cannot read, and an id naming nothing`.

### `items/bulk-get-no-type`

If a key whose type map reaches no type sends `POST /items/bulk-get`, then the server MUST answer `403 type_not_permitted`.

**Reason:** an empty answer would say the ids named nothing, rather than that the key may see nothing.

**Tests:** `compliance/key-management.test.ts › management permissions do not grant content access`.

### `items/bulk-get-cap`

If `POST /items/bulk-get` names more than 100 ids, then the server MUST answer `400 validation_error` with `details.cap` 100.

**Tests:** `compliance/bulk-get.test.ts › rejects a request with more than 100 ids`.

### `items/bulk-get-not-list`

If `POST /items/bulk-get` names `ids` that is not a list, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/bulk-get.test.ts › refuses a body whose ids is not a list`.

### `items/bulk-get-undeclared-key`

If `POST /items/bulk-get` carries a top-level body key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a misspelled `include` would otherwise be dropped, and the answer would leave out the metadata, edges or extensions the caller asked for without saying so.

**Tests:** `compliance/undeclared-body-keys.test.ts › refuses %j as undeclared, naming each key, and writes nothing`.

### `items/bulk-get-metadata`

When `POST /items/bulk-get` names `metadata` in `include`, the server MUST answer a `metadata` list holding each answered item's metadata.

**Tests:** `compliance/bulk-get.test.ts › hydrates metadata when include carries metadata`.

### `items/bulk-get-writer`

When `POST /items/bulk-get` names `writer` in `include`, the server MUST answer each item's `writer` as `versions/writer-current-bulk` states.

**Tests:** `compliance/version-writers.test.ts › answers the key that wrote the current version, from version 1 on, on both doors`.

### `items/bulk-get-include-unknown`

If `POST /items/bulk-get` names in `include` a value other than `edges`, `metadata`, `extensions`, `writer`, `display` or `hidden`, then the server MUST answer `400 validation_error`.

**Reason:** a misspelled value would otherwise be dropped, and the answer would leave out what the caller asked for without saying so.

**Tests:** `compliance/version-writers.test.ts › refuses an include value it does not know beside writer, on both doors`.

### `items/get-include-unknown`

If `GET /items/{id}` names in `include` a value other than `metadata`, `edges`, `backrefs`, `neighbors`, `versions`, `writer`, `reading` or `display`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/version-writers.test.ts › refuses an include value it does not know beside writer, on both doors`.

### `items/bulk-get-system`

If `POST /items/bulk-get` names a hidden item and its `include` does not hold `hidden`, then the server MUST leave the item out of the answer.

**Tests:** `compliance/reach.test.ts › answers a system item to a bulk read under a reach only when include names hidden`.

### `items/titles`

When a key sends `POST /items/titles` with `names`, the server MUST answer `200` with `data`, one entry for each name in the order the request named them, each holding the `name` as sent and the `items` that the key may read, in the state active or archived, that are not hidden items (`items/hidden-types`) and whose title equals the name under `items/titles-fold`, with each item's `id`, `type`, `title` as stored and whether its `blob_ref` holds a blob.

**Reason:** a device resolving the links of a folder asks for many names at once, and the answer to a name is a lookup in an index, so it costs the same on a million items as on a hundred.

**Tests:** `compliance/item-titles.test.ts › answers each name in the order named with the items it titles`, `› finds an archived item, and leaves out an item in the bin`, `› matches a whole title, not a part of one`.

### `items/titles-fold`

When a key sends `POST /items/titles`, the server MUST match a title to a name if they are equal after each loses the Unicode `White_Space` at either end, is put in normalization form NFC, has Unicode full case folding applied with no locale rule, and is put in NFC again.

**Reason:** a device compares names the same way (`folder-documents/name-comparison`), so a lookup that folded otherwise would find an item the device calls another name, or miss one it calls the same. Full case folding makes `ΟΔΟΣ` and `οδος` one name, and `Straße` and `STRASSE` one name.

**Tests:** `compliance/item-titles.test.ts › finds a title by its folded form and by the name as typed, for every case of the shared fold`.

### `items/titles-blank`

When a name sent to `POST /items/titles` is empty after the Unicode `White_Space` at its ends is removed, the server MUST answer it with no items.

**Tests:** `compliance/item-titles.test.ts › finds no title for a name that folds to nothing`.

### `items/titles-title`

When a key sends `POST /items/titles`, the server MUST read an item's title from the property that the nearest `display_hints.title_field` up its type's parents names, or from `title` where none names one.

**Reason:** the property is the one a device reads an item's title from, so the two agree on what an item is called.

**Tests:** `compliance/item-titles.test.ts › reads a title from the property its type is titled by, inherited down the type's parents`, `device/folders-frontmatter.test.ts › matches a title only in the property its type keeps it in`.

### `items/titles-scope`

When a key sends `POST /items/titles`, the server MUST leave out every item that the key could not list through `GET /items` in any state.

**Reason:** a title lookup reveals only items the key can list. A connector mapping gives the key access to its own source on the current target type (`plugins/reach-list-own`), to the owner's items there where the owner chose it (`plugins/reach-owner-read`), and to its own source on a former target type during its rewrite (`plugins/reach-former-read`).

**Tests:** `compliance/item-titles.test.ts › leaves out an item whose type the key may not read, and refuses a key that reads no type`, `compliance/connector-reach.test.ts › finds its own items of the mapped type by bytes and by title and none of the owner's, and on the former target type only while a rewrite is open`.

### `items/titles-no-type`

If the key sending `POST /items/titles` reaches no type, then the server MUST answer `403` with `type_not_permitted`.

**Tests:** `compliance/item-titles.test.ts › leaves out an item whose type the key may not read, and refuses a key that reads no type`.

### `items/titles-limits`

If `POST /items/titles` names more than 200 names, or a name longer than 1,000 characters, or is not a list of names, or carries a key the operation does not declare, then the server MUST answer `400` with `validation_error`.

**Tests:** `compliance/item-titles.test.ts › takes at most 200 names of at most 1,000 characters`, `› counts a name in characters, so 1,000 emoji are taken and 1,001 refused`, `› refuses a body that is not a list of names`.

### `items/titles-long-title`

When an item's title is longer than 1,000 characters once the Unicode `White_Space` at its ends is removed, the server MUST match no name sent to `POST /items/titles` to that item.

**Reason:** a name sent is at most 1,000 characters (`items/titles-limits`), yet a shorter name can fold to a longer title, and a title past that limit is a body typed into the wrong field, not a name anyone links by.

**Tests:** `compliance/item-titles.test.ts › matches no name to a title longer than 1,000 characters after trimming`.

### `items/titles-list`

When more than 20 items match a name sent to `POST /items/titles`, the server MUST answer the first 20 by `id` with `more` set to `true`.

**Tests:** `compliance/item-titles.test.ts › lists at most 20 items for a name and says when there are more`.

### `items/blobs`

When a key sends `POST /items/blobs` with `hashes`, the server MUST answer `200` with `data`, one entry for each hash in the order the request named them, each holding the `hash` as sent and the `items` that the key may read, in the state active or archived, that are not hidden items (`items/hidden-types`) and whose `blob_ref` property is that hash, with each item's `id`, `type` and `title`.

**Reason:** an app about to add a file asks whether the person already keeps the same bytes, so it can offer the item already there before it adds another.

**Tests:** `compliance/item-blobs.test.ts › answers each hash in the order named with the items that hold it`, `› finds an archived item, and leaves out an item in the bin and a hidden item`.

### `items/blobs-blob-ref`

When a key sends `POST /items/blobs`, the server MUST decide whether an item holds a hash by its `blob_ref` property alone, whatever its other properties name.

**Reason:** an item can mention a file's hash in its text without holding the file.

**Tests:** `compliance/item-blobs.test.ts › leaves out an item that names the hash in another property`, `› finds an item by its blob_ref when another of its properties also names the hash`.

### `items/blobs-title`

When a key sends `POST /items/blobs`, the server MUST read an item's `title` from the property `items/titles-title` names, and answer `null` where that property is absent or does not hold text.

**Reason:** a title is text an app shows and links by; a number or a list in the title property is not a name.

**Tests:** `compliance/item-blobs.test.ts › reads a title from the property its type is titled by, and answers null where there is none`, `› answers null for a title property that holds no text`.

### `items/blobs-scope`

When a key sends `POST /items/blobs`, the server MUST leave out every item that the key could not list through `GET /items` in any state.

**Reason:** knowing a file's bytes reveals only holders the key can list. The same connector mapping rules apply as for a title lookup (`items/titles-scope`).

**Tests:** `compliance/item-blobs.test.ts › leaves out an item whose type the key may not read, and refuses a key that reads no type`, `compliance/connector-reach.test.ts › finds its own items of the mapped type by bytes and by title and none of the owner's, and on the former target type only while a rewrite is open`.

### `items/blobs-unreadable-same`

When no item that the key sending `POST /items/blobs` could list through `GET /items` holds a hash in its `blob_ref`, the server MUST answer that hash with the same entry whether the instance holds the bytes under items the key may not list, under an item in the bin, under a hidden item, or not at all.

**Reason:** any difference would tell a key that the instance holds bytes it may not read, which `blobs/read-unreadable` keeps from it.

**Tests:** `compliance/item-blobs.test.ts › answers a hash no item the key may list holds the same, whatever holds the bytes`.

### `items/blobs-no-type`

If the key sending `POST /items/blobs` reaches no type, then the server MUST answer `403` with `type_not_permitted`.

**Tests:** `compliance/item-blobs.test.ts › leaves out an item whose type the key may not read, and refuses a key that reads no type`.

### `items/blobs-limits`

If `POST /items/blobs` names more than 200 hashes, or a hash that is not `sha256:` and 64 lowercase hexadecimal digits, or sends `hashes` as anything but a list of strings, or carries a key the operation does not declare, then the server MUST answer `400` with `validation_error`.

**Tests:** `compliance/item-blobs.test.ts › takes at most 200 hashes, and answers none for none`, `› refuses a hash that is not a blob hash, and a body that is not a list of hashes`.

### `items/blobs-list`

When more than 20 of the items that `items/blobs` would answer hold a hash sent to `POST /items/blobs`, the server MUST answer the first 20 of them by `id` with `more` set to `true`, and otherwise answer them all with `more` set to `false`.

**Reason:** an item the key may not list, an item in the bin and a hidden item neither take one of the 20 places nor set `more`, so the answer says nothing of them (`items/blobs-unreadable-same`).

**Tests:** `compliance/item-blobs.test.ts › lists at most 20 items for a hash and says when there are more`, `› counts only the items the key may list towards the 20, so a left-out item neither takes a place nor sets more`.

## Finding items by a web address

An item's address fields are the fields `items/addresses-url-fields` names. Two addresses name the same page when their normalized forms, by `items/addresses-same-page`, `items/addresses-site-params`, `items/addresses-escapes` and `items/addresses-other-schemes`, are equal.

### `items/addresses`

When a key sends `POST /items/addresses` with `addresses`, the server MUST answer `200` with `data`, one entry for each address in the order the request named them, each holding the `address` as sent, its `normalized` form and the `items` whose address fields (`items/addresses-url-fields`) hold an address of the same normalized form, with each item's `id`, `type`, `title`, `state` and `fields`.

**Reason:** a browser extension asks, for every open tab at once, whether the page is already kept, and the comparison holds however the page's address was written.

**Tests:** `compliance/item-addresses.test.ts › answers each address in the order named with its normalized form and the items that hold it`.

### `items/addresses-same-page`

When the server normalizes an `http` or `https` address, the server MUST write it with the scheme `https`; the host in lowercase Punycode, less one trailing dot and less a leading `www.` that leaves a dot after it; no user name, password or default port; dot segments resolved and trailing slashes removed from any path but `/`; no fragment, unless the fragment still holds `/`, `!`, `=`, `&` or `?` once anything from `:~:` on is removed; and the query's parameters, each name and value read as the bytes its percent escapes name with `+` as a space, sorted stably by name byte by byte and written as `application/x-www-form-urlencoded`, less each whose name in ASCII lowercase starts with `utm_` or is one of `fbclid`, `gclid`, `gclsrc`, `dclid`, `gbraid`, `wbraid`, `msclkid`, `twclid`, `ttclid`, `li_fat_id`, `epik`, `yclid`, `igshid`, `igsh`, `srsltid`, `mc_cid`, `mc_eid`, `_ga`, `_gl`, `_hsenc`, `_hsmi`, `__hstc`, `__hssc`, `__hsfp`, `mkt_tok`, `oly_anon_id`, `oly_enc_id` and `vero_id`, with no `?` when none is left.

**Reason:** the scheme, a `www.` alias, a tracking tag and an in-page anchor such as `#History` or `#L10` do not make another page, while an app's route (`#inbox/…`, `#gid=0`) and any other query parameter can select other content. A browser's `URLSearchParams.sort()` writes the same query where it is UTF-8 and no name holds a character past U+FFFF, since a browser sorts names by UTF-16 code units.

**Tests:** `compliance/item-addresses.test.ts › takes www, a trailing slash, tracking tags and an in-page anchor as the same page`, `› keeps query values apart by their bytes, even where they are not UTF-8`, `› takes http and https, a default port, a trailing dot, host case and a Unicode host as the same page`, `› takes query order as the same page and drops an empty query`.

### `items/addresses-site-params`

When the server normalizes an `http` or `https` address, the server MUST also leave out of its query the parameters `si`, `feature` and `pp` where the host is `youtube.com`, `m.youtube.com`, `music.youtube.com` or `youtu.be`, `si` where it is `open.spotify.com`, and `source` where it is `medium.com` or a host below it, each name compared in ASCII lowercase.

**Reason:** these sites add them to every shared link, while on another site the same names, like `ref`, `source`, `share` and `spm`, can select content and are kept.

**Tests:** `compliance/item-addresses.test.ts › drops a site's own share parameters there and keeps them on any other site`.

### `items/addresses-apart`

When two addresses differ in the case of their path, in the bytes of a query parameter that `items/addresses-same-page` and `items/addresses-site-params` keep, in a port other than the default, or in a fragment that `items/addresses-same-page` keeps, the server MUST normalize them to different forms.

**Tests:** `compliance/item-addresses.test.ts › keeps an app's route, another query, a ref parameter and the path's case apart`, `› keeps query values apart by their bytes, even where they are not UTF-8`, `› drops a site's own share parameters there and keeps them on any other site`.

### `items/addresses-escapes`

When the server normalizes an address, the server MUST write each percent escape in its path, whether or not the address has a host, and in its kept fragment, as the character it names where that is a letter, a digit, `-`, `.`, `_` or `~`, and otherwise with uppercase hexadecimal digits.

**Tests:** `compliance/item-addresses.test.ts › compares percent escapes whatever their hex case`.

### `items/addresses-other-schemes`

When the server normalizes an address whose scheme is neither `http` nor `https`, the server MUST write it as the WHATWG URL Standard serializes it, after `items/addresses-escapes`, with its fragment kept.

**Tests:** `compliance/item-addresses.test.ts › compares another scheme by its parsed form`.

### `items/addresses-untidy`

When the server normalizes an address, the server MUST read it without the white space at either end and without the tabs and line breaks within it.

**Tests:** `compliance/item-addresses.test.ts › takes untidy input as the address it names`.

### `items/addresses-length`

The server MUST match two addresses whose normalized forms are equal, whatever their length.

**Reason:** a `url` value has no length limit, so an address is matched by its whole form, not a prefix of it.

**Tests:** `compliance/item-addresses.test.ts › finds a very long address`.

### `items/addresses-url-fields`

When a key sends `POST /items/addresses`, the server MUST read an item's addresses only from each field of its type, its own or inherited, whose type is `url`, and from each element of each field that is an array of `url`.

**Reason:** a member of an object entry and an undeclared property are data the type does not call an address.

**Tests:** `compliance/item-addresses.test.ts › finds the owner's own type by a url field and by a list of urls, and not by an undeclared property`.

### `items/addresses-fields`

When `POST /items/addresses` answers an item, the server MUST give its `fields` as the names of the fields that hold the address, in name order, each once.

**Reason:** `url` is the item's own web address, and what that means depends on its type: a bookmark's is the page saved, a task's is a page it relates to, and another field such as `source_url` only mentions it. An app that asks whether a page is saved as an item narrows by `type` as well as by `fields` naming `url`.

**Tests:** `compliance/item-addresses.test.ts › names the fields that hold the address, url for the page and another field for a mention`.

### `items/addresses-field-filter`

When `POST /items/addresses` names `fields`, the server MUST answer only the items whose named fields hold the address.

**Tests:** `compliance/item-addresses.test.ts › narrows to the fields named, so mentions take no place`.

### `items/addresses-type`

When `POST /items/addresses` names `type`, the server MUST answer only the items whose type is one it names or a subtype of one, as the `type` filter of `GET /items` reads it.

**Tests:** `compliance/item-addresses.test.ts › narrows to the types named and their subtypes`.

### `items/addresses-type-refused`

If `POST /items/addresses` names a `type` that `GET /items` refuses for the same key, then the server MUST answer the status and code that `GET /items` answers for it.

**Reason:** a mistyped type answered with no items would read as a page nobody saved.

**Tests:** `compliance/item-addresses.test.ts › refuses a type as GET /items refuses it, whether mistyped or one the key may not read`.

### `items/addresses-state`

When a key sends `POST /items/addresses`, the server MUST answer only the items in a state that `state` names, or in the state active or archived where it names none.

**Reason:** an extension shows a page in the bin apart from one that is kept, so it asks for the bin by name.

**Tests:** `compliance/item-addresses.test.ts › finds an item in the bin only when state names trashed, and answers its state`.

### `items/addresses-hidden`

When a key sends `POST /items/addresses` whose `include` does not name `hidden`, the server MUST leave out every hidden item (`items/hidden-types`).

**Tests:** `compliance/item-addresses.test.ts › leaves out a hidden item unless include names hidden`.

### `items/addresses-scope`

When a key sends `POST /items/addresses`, the server MUST leave out every item that the key could not list through `GET /items` in any state.

**Tests:** `compliance/item-addresses.test.ts › leaves out an item whose type the key may not read, and refuses a key that reads no type`.

### `items/addresses-unreadable-same`

When no item that the key sending `POST /items/addresses` could list, in a state the request names, holds an address, the server MUST answer that address with the same entry whether items the key may not list hold it, an item in another state holds it, or none does.

**Reason:** any difference would tell a key what it may not read.

**Tests:** `compliance/item-addresses.test.ts › answers an address no item the key may list holds the same, whatever else holds it`.

### `items/addresses-no-type`

If the key sending `POST /items/addresses` reaches no type, then the server MUST answer `403` with `type_not_permitted`.

**Tests:** `compliance/item-addresses.test.ts › leaves out an item whose type the key may not read, and refuses a key that reads no type`.

### `items/addresses-not-url`

If an address sent to `POST /items/addresses` is not an absolute URL, then the server MUST answer `400` with `validation_error` whose `details.field` names the address's position, such as `addresses.2`.

**Tests:** `compliance/item-addresses.test.ts › refuses an address that is not an absolute URL, naming its position`.

### `items/addresses-limits`

If `POST /items/addresses` names no address or more than 100, sends `addresses` as anything but a list of strings, names an empty `state`, `fields` or `type`, a `state` that is not a lifecycle state, more than 20 fields or 10 types, or an `include` other than `hidden`, or carries a key the operation does not declare, then the server MUST answer `400` with `validation_error`.

**Tests:** `compliance/item-addresses.test.ts › refuses no addresses, more than 100, and a state, field list, include or key it does not take`.

### `items/addresses-list`

When more than 20 of the items that `items/addresses` would answer hold an address, the server MUST answer the first 20 of them by `id` with `more` set to `true`, and otherwise answer them all with `more` set to `false`.

**Reason:** an item the key may not list, an item in a state the request does not name and a hidden item neither take one of the 20 places nor set `more`.

**Tests:** `compliance/item-addresses.test.ts › lists at most 20 items for an address by id, and counts only the items the key may list`, `› narrows to the fields named, so mentions take no place`.

### `items/addresses-unparsed-stored`

When an address field holds a value that is not an absolute URL, the server MUST match no address sent to `POST /items/addresses` to that value.

**Tests:** `compliance/item-addresses.test.ts › matches nothing for a stored value that is not a URL, keeps it as stored, and finds it once a type change makes it one`.

### `items/addresses-stored-unchanged`

The server MUST NOT store the normalized form of an address in place of the value written to an address field.

**Tests:** `compliance/item-addresses.test.ts › keeps a stored address exactly as it was saved`, `› matches nothing for a stored value that is not a URL, keeps it as stored, and finds it once a type change makes it one`.

### `items/addresses-current`

When a write commits, the server MUST answer `POST /items/addresses` by the items as that write left them, whether it updated, wrote in bulk, retyped, moved to or from the bin, purged, restored an archive, or changed a type so that a field became an address field or stopped being one.

**Tests:** `compliance/item-addresses.test.ts › answers by each committed write: an update, a bulk write, a retype, a trash, a restore and a purge`, `› answers the last of many concurrent writes to one item`, `› matches nothing for a stored value that is not a URL, keeps it as stored, and finds it once a type change makes it one`, `› finds the items an archive restore wrote by the addresses they hold`.

### `items/addresses-upgrade`

When the server starts on a database an earlier release wrote, the server MUST answer `POST /items/addresses` with the items that database holds from its first request on.

**Reason:** items stored before the server could look up addresses are found at once, while it indexes them.

**Tests:** `compliance/upgrade-from-release.test.ts › finds the items of the release's database by the web addresses they hold, at once after the upgrade`.

### `items/addresses-rules-upgrade`

When the server starts on a database a release with other address normalization rules wrote, the server MUST answer `POST /items/addresses` by its own rules from its first request on.

**Reason:** a release that narrows a rule would otherwise answer from what the older rules matched until it had walked every item again.

**Tests:** `compliance/upgrade-from-release.test.ts › answers by this release's address rules at once, after a release with other rules indexed the items`.

### `items/addresses-feature`

The server MUST name `addresses` among the `features` that `GET /` answers.

**Tests:** `compliance/instance.test.ts › describes itself at the root`.

## Updating an item

What a write at a stale version does is `versions.md`'s.

### `items/update-merge`

When `PATCH /items/{id}` names `properties` and no `properties_mode`, or `properties_mode: merge`, the server MUST lay them over the item's properties.

**Tests:** `compliance/validation.test.ts › clears nothing with a null under a merge, declared or not`, `correctness/item-versioning.test.ts › merges a stale write on an item field nobody else changed`.

### `items/update-replace`

When `PATCH /items/{id}` names `properties_mode: replace`, the server MUST take its `properties` as the item's whole properties, clearing each property it leaves out.

**Tests:** `correctness/item-versioning.test.ts › takes a replace at the current version as the item's whole properties, and refuses one that drops a required field`.

### `items/update-replace-required`

If `PATCH /items/{id}` under `properties_mode: replace` leaves out a property the type requires, then the server MUST answer `400 invalid_properties`.

**Tests:** `correctness/item-versioning.test.ts › takes a replace at the current version as the item's whole properties, and refuses one that drops a required field`.

### `items/update-null-merge`

When a merge names a null for a property the item's type declares optional, or does not declare, the server MUST leave that property as it stands.

**Reason:** a null under a merge means unset. `clear_properties` (`items/update-clear`) is how a property is removed, and `properties_mode: replace` clears each property it leaves out.

**Tests:** `compliance/validation.test.ts › clears nothing with a null under a merge, declared or not`, `correctness/item-versioning.test.ts › reads a null on a move by the type entered`.

### `items/update-null-required`

If a merge names a null for a property the item's type requires, then the server MUST answer `400 invalid_properties` naming it.

**Tests:** `compliance/validation.test.ts › refuses a null on a field the type requires under a merge`.

### `items/update-null-replace`

When `PATCH /items/{id}` under `properties_mode: replace` names a null for a property, the server MUST treat that property as left out.

**Tests:** `correctness/item-versioning.test.ts › reads a null on a move by the type entered`.

### `items/update-clear`

When `PATCH /items/{id}` names `clear_properties`, the server MUST remove each property it names from the item and leave every property it does not name as it stands.

**Reason:** a writer removes only what it names, so a property it could not read, or one added since it read the item, is never lost to a write that sends the whole set back.

**Tests:** `correctness/clear-properties.test.ts › removes each property it names and keeps every other`, `› clears beside the properties it sets, and takes a name the item lacks as done`.

### `items/update-clear-absent`

When `PATCH /items/{id}` names in `clear_properties` a property the item does not hold, the server MUST apply the rest of the write and answer `200`.

**Reason:** a removal that has already happened is done, so a retry or a second device asking for it is not refused.

**Tests:** `correctness/clear-properties.test.ts › clears beside the properties it sets, and takes a name the item lacks as done`.

### `items/update-clear-set`

If `PATCH /items/{id}` names a property in both `properties` and `clear_properties`, then the server MUST answer `400 validation_error` naming each such property in `details.clear_properties`, and write nothing.

**Tests:** `correctness/clear-properties.test.ts › refuses a property both set and cleared, and writes nothing`.

### `items/update-clear-required`

If `PATCH /items/{id}` names in `clear_properties` a property the item's type, or the type the write moves it to, requires, then the server MUST answer `400 invalid_properties`.

**Tests:** `correctness/clear-properties.test.ts › refuses clearing a field the type requires, and clears an optional one`.

### `items/update-tier`

When `PATCH /items/{id}` names a `tier`, the server MUST move the item to that tier.

**Tests:** `correctness/item-versioning.test.ts › moves an item's tier on an update`.

### `items/update-source-id`

When `PATCH /items/{id}` names a `source_id` on an item under the credential's own source or one its key claims, the server MUST give the item that `source_id`.

**Tests:** `correctness/items-source-id-mutation.test.ts › mutates source_id, returns 200, and round-trips on subsequent GET`.

### `items/update-source-id-forbidden`

If a write gives a new `source_id` to an item under a source that is neither the credential's own nor one its key claims, then the server MUST answer `403 forbidden` with `details.source` naming the item's source.

**Reason:** a natural key belongs to its source, and moving it takes the item from the key that syncs it. An import source is neither the credential's own nor one its key claims, so a writer that may land items under one may not move their natural keys.

**Tests:** `compliance/claimed-sources.test.ts › refuses a key moving a natural key under a source it does not write under`, `compliance/import-sources.test.ts › refuses to move a natural key or settle a tombstone under an import source, which no credential owns`.

### `items/update-source-id-taken`

If a write gives an item a `source_id` that another item holds under the same source, in any state, the bin included, then the server MUST answer `409 source_id_conflict`.

**Tests:** `correctness/items-source-id-mutation.test.ts › refuses a move onto a natural key another item already holds`, `› refuses a move onto the natural key of an item in the bin`.

### `items/update-type-mismatch`

If `PATCH /items/{id}` names a `type` other than the item's without `retype: true`, then the server MUST answer `409 type_mismatch`.

**Tests:** `correctness/dedup.test.ts › refuses an update declaring a type the item is not`.

### `items/update-undeclared-key`

If `PATCH /items/{id}` carries a top-level body key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a dropped key is a request half performed and answered `200`. Keys inside `properties` are the type's, not the operation's.

**Tests:** `correctness/item-versioning.test.ts › refuses a body key the update door does not declare`, `compliance/field-enforcement.test.ts › device: no such field ships, and a body naming one is refused by name and stores nothing`.

### `items/update-inline-edges`

When `PATCH /items/{id}` names `edges`, the server MUST replace the item's outbound edges of each edge type named with edges to the to items listed, and leave every other edge type as it stands.

**Tests:** `correctness/edges/edges-crud.test.ts › PATCH /items with edges replaces edges of specified types only`, `› PATCH /items keeps the edge to a to item it still lists, with its id, version and properties, and announces only what it changes`.

### `items/update-inline-edges-all`

When `PATCH /items/{id}`, or a `POST /items` that lands on an item by its natural key, names `edges` for an edge type, the server MUST remove each outbound edge of that type from the item to a to item the list leaves out, whichever key added the edge.

**Reason:** the list is the item's whole set of edges of that type, so an edge another key added is replaced as one the writer added.

**Tests:** `compliance/edge-inline-replace.test.ts › removes an edge another key added, and keeps the edges it lists`.

### `items/update-inline-edges-keep`

When `PATCH /items/{id}`, a `POST /items` that lands on an item by its natural key or a `POST /items/bulk` entry that lands on an item names `edges` and lists a to item the item already has an outbound edge of that edge type to, the server MUST leave that edge with its id, version and properties.

**Reason:** an app that sends back the list it read is not asking to change the edges in it, and an edge's properties, such as `position` on `in-collection` or `path` on `in-folder`, are not part of the list.

**Tests:** `correctness/edges/edges-crud.test.ts › PATCH /items keeps the edge to a to item it still lists, with its id, version and properties, and announces only what it changes`, `› %s landing on an item by its natural key keeps the edge to a to item it still lists, and announces only what it changes`.

### `items/update-inline-edges-quiet`

When `PATCH /items/{id}`, a `POST /items` that lands on an item by its natural key or a `POST /items/bulk` entry that lands on an item names `edges` and lists a to item the item already has an outbound edge of that edge type to, the server MUST NOT send an `edge.deleted` or `edge.created` event for that edge.

**Tests:** `correctness/edges/edges-crud.test.ts › PATCH /items keeps the edge to a to item it still lists, with its id, version and properties, and announces only what it changes`, `› %s landing on an item by its natural key keeps the edge to a to item it still lists, and announces only what it changes`.

## Moving an item to another type

### `items/retype`

When a write names `retype: true` and a `type`, the server MUST move the item to that type, with or without `properties`.

**Tests:** `correctness/item-versioning.test.ts › moves the type with retype alone, holding the item to the type entered`, `› reads a null on a move by the type entered`.

### `items/retype-validated`

If the properties an item would hold after a move fall short of the type it enters, then the server MUST answer `400 invalid_properties`.

**Tests:** `correctness/item-versioning.test.ts › moves the type with retype alone, holding the item to the type entered`.

### `items/retype-unknown`

If a move names a type nothing registered, on `PATCH /items/{id}` or a `POST /items/bulk` entry, then the server MUST refuse it `unknown_type` with `details.type`.

**Tests:** `correctness/item-versioning.test.ts › refuses a retype into a type nothing registered, and moves nothing`, `compliance/bulk-limits.test.ts › answers unknown_type for a bulk entry retyped into a type nothing registered, and moves nothing`.

### `items/retype-destination-write`

If a move names a type the key may not write, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/type-permissions.test.ts › refuses a retype into a type the key may not write`.

### `items/retype-same-type`

When a move names the type the item already has at the version it holds, the server MUST answer the item as it is, at its version, with no snapshot written.

**Tests:** `correctness/item-versioning.test.ts › moves nothing when retype names the type the item already has`.

### `items/retype-same-type-stale`

If a move naming the type the item already has names a version the item no longer holds, then the server MUST answer `409 version_conflict`.

**Tests:** `correctness/item-versioning.test.ts › refuses a retype naming the item's own type at a stale version, as any stale write that changes nothing`.

### `items/retype-null`

When a merge moves an item, the server MUST read each null by the type the item enters.

**Tests:** `correctness/item-versioning.test.ts › reads a null on a move by the type entered`.

### `items/retype-search`

When a write moves an item, the server MUST index it for search under the type it enters.

**Tests:** `correctness/item-versioning.test.ts › indexes an item under the type it entered on a stale move`.

## Writes that race

### `items/write-race`

When two writes to one item race, the server MUST judge each against the item and its type as they stand when that write lands, with the same outcome as a request sent after any move, type change or trash that committed before it.

**Reason:** a check made before the write lands is made of an item another write may change first. A preceding change does not always require refusal: the current permissions, lifecycle and version rules determine the outcome. SQLite serializes writers, so each write checks the state left by the writes admitted before it.

**Tests:** `compliance/write-order.test.ts › judges an item update after a trash against the trashed item`, `› judges an exact item update after a move against the current version`, `› judges an item update after retyping against the current type`.

### `items/write-race-key-narrowed`

When a change to a key's grants that leaves it read but not write on a type the write needs commits before an item write bearing that key begins to write, the server MUST refuse the write `403 type_not_permitted`, for a write through `POST /items`, `PATCH /items/{id}`, `DELETE /items/{id}`, `POST /items/{id}/restore`, `POST /items/{id}/transition` or `POST /items/{id}/purge`.

**Reason:** a key is judged as it stands when the write commits, not as it stood when the request was admitted, so a narrowing the owner has saved never lets one more write through.

**Tests:** `compliance/item-write-live-key.test.ts › refuses a create 403 type_not_permitted when its key is narrowed to read after the write is held`, `› refuses an update 403 type_not_permitted when its key is narrowed to read after the write is held`, `› refuses a delete 403 type_not_permitted when its key is narrowed to read after the write is held`, `› refuses a purge 403 type_not_permitted when its key is narrowed to read after the write is held`, `› refuses a restore 403 type_not_permitted when its key is narrowed to read after the write is held`, `› refuses a transition 403 type_not_permitted when its key is narrowed to read after the write is held`.

### `items/write-race-key-hidden`

When a change to a key's grants that leaves it no read on the type of the item a write addresses commits before a write bearing that key begins to write, the server MUST refuse the write `404 item_not_found`, for a write through `PATCH /items/{id}`, `DELETE /items/{id}`, `POST /items/{id}/restore`, `POST /items/{id}/transition` or `POST /items/{id}/purge`.

**Reason:** a key that cannot read a type is told nothing of its items, so the refusal is the one it meets with no race.

**Tests:** `compliance/item-write-live-key.test.ts › refuses an update 404 item_not_found when its key loses read on the item's type after the write is held`, `› refuses a delete 404 item_not_found when its key loses read on the item's type after the write is held`, `› refuses a purge 404 item_not_found when its key loses read on the item's type after the write is held`, `› refuses a restore 404 item_not_found when its key loses read on the item's type after the write is held`, `› refuses a transition 404 item_not_found when its key loses read on the item's type after the write is held`.

### `items/write-race-key-narrowed-atomic`

When a change to a key's grants that leaves it read but not write on a type an entry needs commits before a `POST /items/bulk` page under `atomic: true` begins to write, the server MUST answer the page as `items/bulk-atomic` says, with `type_not_permitted` in `details.code`.

**Tests:** `compliance/item-write-live-key.test.ts › refuses an atomic bulk page 403 bulk_atomic_rollback with type_not_permitted in details.code when its key is narrowed to read after the write is held`.

### `items/write-race-key-narrowed-entry`

When a change to a key's grants that leaves it read but not write on a type an entry needs commits before a `POST /items/bulk` page under `atomic: false` begins to write, the server MUST report the entry `errored` with `error.code` `type_not_permitted`.

**Tests:** `compliance/item-write-live-key.test.ts › errors a best-effort bulk entry type_not_permitted when its key is narrowed to read after the write is held`.

### `items/write-race-key-revoked`

When the revocation of a key commits before an item write bearing that key begins to write, the server MUST refuse the write `401 unauthorized`, for a write through `POST /items`, `PATCH /items/{id}`, `DELETE /items/{id}`, `POST /items/{id}/restore`, `POST /items/{id}/transition`, `POST /items/{id}/purge`, or a `POST /items/bulk` page under either `atomic`.

**Reason:** `keys-and-oauth/revoke-immediate` holds for a request already admitted when the key is revoked.

**Tests:** `compliance/item-write-live-key.test.ts › refuses a create 401 when its key is revoked after the write is held`, `› refuses an update 401 when its key is revoked after the write is held`, `› refuses a delete 401 when its key is revoked after the write is held`, `› refuses a purge 401 when its key is revoked after the write is held`, `› refuses a restore 401 when its key is revoked after the write is held`, `› refuses a transition 401 when its key is revoked after the write is held`, `› refuses an atomic bulk page 401 when its key is revoked after the write is held`, `› refuses a best-effort bulk page 401 when its key is revoked before it is written`.

## Idempotency keys

### `items/idempotency-operations`

The server MUST honor an `Idempotency-Key` on `POST /items`, `PATCH /items/{id}`, `DELETE /items/{id}`, `POST /items/trash`, `POST /items/trash-named`, `POST /items/{id}/purge`, `POST /items/{id}/transition`, `POST /items/{id}/restore`, `POST /items/{id}/tags`, `DELETE /items/{id}/tags/{tag}`, `PUT /items/{id}/tags`, `PUT /items/{id}/extensions/{namespace}`, `DELETE /items/{id}/extensions/{namespace}`, `POST /edges`, `PATCH /edges/{id}`, `DELETE /edges/{id}`, `POST /folders`, `PATCH /folders/{id}`, `POST /folders/{id}/revoke`, `POST /views`, `PATCH /views/{id}`, `DELETE /views/{id}`, `POST /items/bulk`, `POST /items/bulk-actions`, `POST /types/{id}/move`, `POST /transfers` and the two doors `tables/rows-keyed` names, and on no other operation.

**Reason:** a client resends a write whose answer it lost. A tag or extension write checks what its sender read only when it names it, so one applied a second time would undo a change made between the two sends.

**Tests:** `sync/idempotency-replay.test.ts › guards the replay on every idempotent write operation`, `› takes no Idempotency-Key on the operations that do not list it, and runs each repeat`, `› a metadata or extension write sent again under its key`, `› answers a type move and its dry run sent again under their keys from the record`, `compliance/edge-move.test.ts › answers a move repeated under one Idempotency-Key from its record`, `compliance/views.test.ts › answers a view create repeated under one Idempotency-Key once`, `compliance/table-rows-keyed.test.ts › answers a batch sent again under its key from the record, keeping a change made between the two`, `compliance/trash-named.test.ts › replays a repeated key without trashing again, and refuses the key for another body`, `compliance/bulk-keyed.test.ts › answers a page sent again under its key from the record, keeping a change made between the two`.

### `items/idempotency-replay`

When a credential repeats, under one `Idempotency-Key`, the request whose answer the server kept, the server MUST answer with the first answer's status and body and the header `Idempotency-Replayed: true`, which the first answer lacks.

**Tests:** `sync/idempotency.test.ts › answers a repeated create with the first result rather than a second item`, `› announces a replayed edge create`, `› announces a replayed delete, which would otherwise be a 404`, `compliance/bulk.test.ts › Idempotency-Key returns the same job id on replay`, `compliance/folders.test.ts › answers a folder create repeated under one Idempotency-Key once`.

### `items/idempotency-once`

When the server replays an answer, the server MUST NOT perform or announce the write again.

**Tests:** `sync/idempotency.test.ts › makes a repeated update one version step, not two`, `› answers a repeated create with the first result rather than a second item`.

### `items/idempotency-reused`

If a credential sends an `Idempotency-Key` it used with another request, differing in method, path, query as written or body text, then the server MUST answer `422 idempotency_key_reused`.

**Tests:** `sync/idempotency.test.ts › refuses a key that names a different request rather than serving it`, `compliance/declared-refusals.test.ts › is refused 422 on every idempotent write door when sent with another request`, `compliance/folders.test.ts › refuses 422 a key sent again with another request on each folder door`, `compliance/bulk.test.ts › refuses a different request under a key already used`, `compliance/metadata-routes.test.ts › answers a key reused with other read tags as another request, and replays the same request`.

### `items/idempotency-contract`

If a credential repeats a request under its `Idempotency-Key` after the server has moved to another contract version, then the server MUST answer `422 idempotency_contract_changed`.

**Reason:** the kept answer is shaped for the contract it was made under, so it cannot be replayed, and the request is the same one, so the key was not reused.

**Tests:** `compliance/idempotency-refusals.test.ts › answers 422 idempotency_contract_changed, naming the first status, and writes nothing again`.

### `items/idempotency-credential`

When a credential sends an `Idempotency-Key` that another credential used, the server MUST answer that credential's own request.

**Tests:** `sync/idempotency.test.ts › holds a key to the credential that sent it`, `compliance/bulk.test.ts › runs another credential's own job under a key this one used, and never hands it this job`.

### `items/idempotency-signed-in`

When a signed-in app repeats a request under an `Idempotency-Key` with another access token for the same app and person, the server MUST treat it as the same credential's.

**Tests:** `compliance/idempotency-signed-in.test.ts › holds a key to the app and person across a token refresh`.

### `items/idempotency-key-length`

If an `Idempotency-Key` is empty or longer than 255 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/declared-refusals.test.ts › refuses an empty key 400 rather than treating it as absent`, `sync/idempotency-replay.test.ts › refuses a key longer than 255 characters, and takes one of 255`.

### `items/idempotency-not-kept`

When the server answers a request under an `Idempotency-Key` with `401`, `403` or a `5xx` status, the server MUST NOT keep the answer.

**Reason:** the same key works once the credential or the grant is fixed.

**Tests:** `sync/idempotency-replay.test.ts › does not keep a 403 answer, so the key works once the grant is added`.

### `items/idempotency-kept-for`

The server MUST replay the answer it kept under an `Idempotency-Key` to a repeat sent less than `event_log_retention_days` after the first request.

**Reason:** the answer is kept by the same clean-up as the event log, so an owner who shortens the event log shortens this window too ([Settings](instance.md#stored-settings)). A client that resends a queued write after the window runs it again.

**Tests:** `compliance/housekeeping-idempotency.test.ts › replays an answer until event_log_retention_days has passed, and runs the key as a first attempt after`.

### `items/idempotency-kept-for-ever`

Where `event_log_retention_days` is 0, the server MUST keep the answers it holds under an `Idempotency-Key` without a time limit.

**Tests:** `compliance/housekeeping-idempotency.test.ts › replays an answer for as long as the event log is kept when event_log_retention_days is 0`.

### `items/idempotency-expired`

When a credential repeats a request under an `Idempotency-Key` after `event_log_retention_days` has passed since the first request and the `event-log-cleanup` job has run, the server MUST treat the repeat as a first request.

**Tests:** `compliance/housekeeping-idempotency.test.ts › replays an answer until event_log_retention_days has passed, and runs the key as a first attempt after`.

### `items/idempotency-unproven-file-not-kept`

When the server refuses a write under an `Idempotency-Key` with `404 blob_not_found` under `blobs/proof-file-refused`, the server MUST NOT keep the answer.

**Reason:** the refusal writes nothing and answers the same whether or not the instance holds the bytes, and it asks the writer to upload the bytes and write again. A kept answer would refuse that write for as long as the key is kept.

**Tests:** `compliance/file-blob-proof.test.ts › keeps no answer under the Idempotency-Key, so the write sent again after the upload is taken`.

### `items/replay-reauthorized`

When the server replays an answer, the server MUST first hold the credential to every grant the first request needed and to read on everything the first answer disclosed, as they stand at the replay.

**Reason:** a credential narrowed since its first request must not read, through the kept answer, what it may no longer read.

**Tests:** `sync/idempotency.test.ts › reauthorizes a retained answer after its credential is narrowed`, `sync/idempotency-replay.test.ts › guards the replay on every idempotent write operation`.

### `items/replay-write-lost`

If a replay's credential may still read the item's type but no longer write it, then the server MUST answer `403 type_not_permitted`.

**Tests:** `sync/idempotency-replay.test.ts › refuses a replay 403 type_not_permitted to a key that now only reads the type, and replays once write returns`.

### `items/replay-read-lost`

If a replay's credential may no longer read the item's type, then the server MUST answer `404 item_not_found` without the kept answer's body.

**Tests:** `sync/idempotency.test.ts › reauthorizes a retained answer after its credential is narrowed`.

### `items/replay-grant-lost`

If a replay's credential no longer holds a grant the first request needed, such as `items.purge`, a source claim, write on an edge type or read on any type, then the server MUST refuse the replay as it would refuse the request sent fresh.

**Tests:** `sync/idempotency-replay.test.ts › refuses a purge replay once the key no longer holds items.purge`, `› refuses a replay once the key no longer claims the source the write named, naming the source`, `› refuses an edge replay once the key loses write on the edge type`, `› refuses a replay to a key that now reaches no type`.

### `items/replay-disclosure-lost`

If a kept answer discloses a conflict snapshot, an extension namespace, a hydrated edge, a cascade mark or a bulk-action match that the replay's credential may no longer read, then the server MUST refuse the replay.

**Tests:** `sync/idempotency-replay.test.ts › refuses the replay of a conflict envelope once the key cannot read the item it disclosed`, `› refuses a replay disclosing an extension namespace the key can no longer read`, `› refuses the replay of a namespace %s that lists another namespace the key can no longer read`, `› refuses a replay disclosing hydrated edges the key can no longer read`, `› reauthorizes a retained cascade mark after the item it names is purged`, `› refuses a bulk-action replay once the key may no longer write the matched items, naming none of them`.

### `items/replay-current-state`

When the server reauthorizes a replay about an item or edge that still exists, the server MUST judge it by the item's or edge's current type and source as well as those the first answer recorded.

**Tests:** `sync/idempotency-replay.test.ts › judges a replay by the item's current type after a retype`, `› judges a tag replay by the item's current type after a retype`, `› judges an edge replay by the edge's current from item`.

### `items/replay-removed-subject`

When the server reauthorizes a replay about an item or edge since purged, the server MUST judge it by the type and source the first answer recorded.

**Tests:** `sync/idempotency-replay.test.ts › judges a replay about a purged item by its original type and source`.

### `items/replay-blocking-edges`

When the server reauthorizes a kept `edge_constraint_violation`, the server MUST require read on both ends of each blocking edge the answer named.

**Tests:** `sync/idempotency-replay.test.ts › refuses a blocking-edge refusal's replay once the key cannot read both ends`.

### `items/replay-hidden-blocker`

When the server reauthorizes a kept `edge_constraint_violation`, the server MUST NOT require anything of a blocking edge the answer did not name.

**Tests:** `sync/idempotency-replay.test.ts › replays a blocking-edge refusal whose hidden blocker the first answer never named`.

### `items/replay-edge-to`

When the server reauthorizes a kept answer about an edge, the server MUST NOT require read on the edge's to item.

**Reason:** an edge's ordinary answer names its to item to whoever may read the edge (`edges/to-named`).

**Tests:** `sync/idempotency-replay.test.ts › replays an edge answer without read on its to item`.

### `items/replay-refused-inert`

When the server refuses a replay, the server MUST write nothing and announce nothing.

**Tests:** `sync/idempotency-replay.test.ts › writes and announces nothing on a refused replay`.

### `items/replay-refused-kept`

When the server refuses a replay, the server MUST keep the first answer for a later replay.

**Tests:** `sync/idempotency-replay.test.ts › refuses a replay 403 type_not_permitted to a key that now only reads the type, and replays once write returns`.

### `items/replay-refused-names-nothing`

When the server refuses a replay, the server MUST NOT name an item, edge or source in the refusal that the request and the first answer did not name.

**Tests:** `sync/idempotency-replay.test.ts › refuses a bulk-action replay once the key may no longer write the matched items, naming none of them`.

### `items/replay-source-withheld`

If a replay's credential may no longer read the item a kept answer disclosed a source for, then the server MUST answer the refusal without that source.

**Tests:** `sync/idempotency-replay.test.ts › withholds a disclosed source once the key cannot read the item`, `› keeps the source refusal's details for a source the key still reads`.

### `items/replay-restored`

When the grants a refused replay lacked are restored, the server MUST replay the first answer, without asking again any version or lifecycle condition the first write changed.

**Tests:** `sync/idempotency-replay.test.ts › refuses a replay 403 type_not_permitted to a key that now only reads the type, and replays once write returns`, `sync/idempotency.test.ts › makes a repeated update one version step, not two`, `› announces a replayed delete, which would otherwise be a 404`.

## Lifecycle

An item of a canonical or custom type is `active`, `archived` or `trashed`; one of a `system.*` type is `active` or `revoked`. The bin is the `trashed` state.

### `items/transition`

When `POST /items/{id}/transition` names `active`, `archived` or `trashed`, the server MUST move the item along the graph `active` to `archived` or `trashed`, `archived` to `active` or `trashed`, and `trashed` to `active`, for every type that is not `system.*`.

**Tests:** `correctness/lifecycle-transitions.test.ts › transitions note from active to archived`, `compliance/custom-type-lifecycle.test.ts › active -> archived -> active -> trashed -> (invalid) archived`, `compliance/core-message.test.ts › transitions active -> archived`.

### `items/transition-invalid`

If `POST /items/{id}/transition` names a move the graph does not hold, the state the item is in included, then the server MUST answer `400 invalid_transition`.

**Tests:** `compliance/custom-type-lifecycle.test.ts › active -> archived -> active -> trashed -> (invalid) archived`, `correctness/lifecycle-transitions.test.ts › refuses a move to the state the item is in`.

### `items/transition-unknown-state`

If `POST /items/{id}/transition` names a `state` other than `active`, `archived` or `trashed`, `revoked` included, then the server MUST answer `400 validation_error` naming `state`.

**Tests:** `correctness/lifecycle-transitions.test.ts › rejects a state outside the enum`, `› offers a canonical type three states, and not the fourth`.

### `items/transition-undeclared-key`

If `POST /items/{id}/transition` carries a top-level body key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a key dropped from a request that otherwise fits would move the item as though nothing else had been asked.

**Tests:** `compliance/undeclared-body-keys.test.ts › refuses %j as undeclared, naming each key, and writes nothing`.

### `items/transition-from`

If `POST /items/{id}/transition` names a `from` of `active`, `archived` or `trashed` other than the state the item is in, and names no `version` other than the item's current version and no `fingerprint` other than the item's, then the server MUST answer `409 state_conflict`.

**Reason:** a writer that decided on the item in one state, such as a device that queued an undo while offline, never overwrites a state another writer set since, such as a move to the bin that took other items with it. Any other `from` is refused as `items/transition-from-unknown-state` says, and a stale `version` or `fingerprint` as `items/transition-version-before-from` says.

**Tests:** `correctness/lifecycle-transitions.test.ts › refuses 409 state_conflict a transition whose from the item has left, naming both states, and moves nothing`, `› answers version_conflict rather than state_conflict when the version is stale and from is wrong`, `compliance/version-fingerprint-writes.test.ts › answers a transition with another fingerprint and a wrong from version_conflict, not state_conflict, and state_conflict only where the fingerprint is the item's`.

### `items/transition-version-before-from`

If `POST /items/{id}/transition` names a `version` query parameter other than the item's current version, or the item's current version and a `fingerprint` query parameter other than the item's, and a `from` that names a lifecycle state other than the one the item is in, then the server MUST answer `409 version_conflict`, not `409 state_conflict`.

**Reason:** the server checks the version and its fingerprint (`versions/lifecycle-fingerprint`) before `from`, so a writer whose read is stale is told to read the item again, which also gives it the state.

**Tests:** `correctness/lifecycle-transitions.test.ts › answers version_conflict rather than state_conflict when the version is stale and from is wrong`, `compliance/version-fingerprint-writes.test.ts › answers a transition with another fingerprint and a wrong from version_conflict, not state_conflict, and state_conflict only where the fingerprint is the item's`.

### `items/transition-from-details`

When the server answers a transition `409 state_conflict`, the server MUST name the state `from` named in `details.expected` and the state the item is in in `details.actual`.

**Tests:** `correctness/lifecycle-transitions.test.ts › refuses 409 state_conflict a transition whose from the item has left, naming both states, and moves nothing`.

### `items/transition-from-matches`

When `POST /items/{id}/transition` names as `from` the state the item is in, the server MUST move the item as `items/transition` says.

**Tests:** `correctness/lifecycle-transitions.test.ts › moves an item that is in the state from names`.

### `items/transition-from-absent`

Where `POST /items/{id}/transition` names no `from`, the server MUST move the item from whichever state it is in that the graph of `items/transition` leaves.

**Tests:** `correctness/lifecycle-transitions.test.ts › moves an item in any state the graph leaves when the transition names no from`.

### `items/transition-from-unknown-state`

If `POST /items/{id}/transition` names a `from` other than `active`, `archived` or `trashed`, then the server MUST answer `400 validation_error` naming `from`.

**Tests:** `correctness/lifecycle-transitions.test.ts › refuses a from that is not a state 400 validation_error naming from`, `› refuses a from of revoked 400 validation_error rather than state_conflict, and moves nothing`.

### `items/transition-from-before-graph`

If `POST /items/{id}/transition` names a `from` other than the state the item is in and a move the graph does not hold, then the server MUST answer `409 state_conflict`, not `400 invalid_transition`.

**Reason:** the writer read a state the item has left, so the graph's verdict on that state would tell it nothing it can act on.

**Tests:** `correctness/lifecycle-transitions.test.ts › answers state_conflict rather than invalid_transition when from is wrong and the graph holds no such move`.

### `items/transition-announced`

When a transition moves the item it names to another state, the server MUST announce `item.state_changed` for that item.

**Tests:** `compliance/events-contract.test.ts › announces item.state_changed on a lifecycle transition`, `compliance/cascade-marks.test.ts › announces item.trashed with its mark for each item a transition into the bin takes`, `› announces item.trashed for the item a bulk transition into the bin names, and with its mark for each item it takes`, `› names the item moved on each item a transition out of the bin brings back, only to a key that may read its type`, `› names the item moved on each item a bulk transition out of the bin brings back, only to a key that may read its type`.

### `items/system-lifecycle`

The server MUST hold a `system.*` item to the lifecycle `active` to `revoked`, where `revoked` is final.

**Tests:** `compliance/folders.test.ts › revokes a folder once, and a revoked folder does not change`.

### `items/delete`

When `DELETE /items/{id}` names an item not in the bin, the server MUST move it to the bin.

**Tests:** `correctness/trash.test.ts › deleted item is hidden from default queries`.

### `items/bin-hidden`

The server MUST leave an item in the bin out of a listing that names no `state`.

**Tests:** `compliance/state-default.test.ts › a listing that names no state answers the active state`, `correctness/trash.test.ts › deleted item is hidden from default queries`.

### `items/bin-listed`

When a listing names `state=trashed` or `state=any`, the server MUST list the items in the bin the key may read.

**Tests:** `compliance/state-default.test.ts › a named state and the sentinel still reach every item`, `sync/catchup.test.ts › reads across every lifecycle state in one pass`.

### `items/trashed-at`

When an item moves to the bin, or a `system.*` item is revoked, the server MUST record the time in its `trashed_at` and answer it on the item to every key that may read the item.

**Reason:** a client orders and labels its bin by when each item went there. `trashed_by` stays on `GET /trash` (`items/owner-trash-summary`), because it names the sign-in or app that moved the item, which a key reading the item has no claim to.

**Tests:** `compliance/trashed-at.test.ts › records the time an item went to the bin, to any key that may read it, and clears it on restore`.

### `items/trashed-at-null`

The server MUST answer `trashed_at` on every item, `null` while the item is outside the bin.

**Tests:** `compliance/trashed-at.test.ts › is null on a live item, never missing`, `› records the time an item went to the bin, to any key that may read it, and clears it on restore`.

### `items/trashed-at-fresh`

When an item that left the bin moves to it again, the server MUST record the new time in its `trashed_at`.

**Tests:** `compliance/trashed-at.test.ts › takes a new time when a restored item goes to the bin again`.

### `items/restored-at`

When a restore or a transition brings an item back from the bin, the server MUST record the time in its `restored_at` and answer it on the item to every key that may read the item.

**Reason:** the `feed-expiry` job leaves such an item alone for good (`housekeeping/feed-expiry-restored`), so an app that shows when a feed item leaves the feed needs to know. It is the stored fact rather than a leaving date, which a change to the type's `feed_days` would leave stale with no write to the item.

**Tests:** `compliance/trashed-at.test.ts › answers when an item was last brought back from the bin, by a restore or a transition`.

### `items/restored-at-null`

The server MUST answer `restored_at` on every item, `null` while it has never been brought back from the bin.

**Tests:** `compliance/trashed-at.test.ts › is null on a live item, never missing`, `› answers when an item was last brought back from the bin, by a restore or a transition`.

### `items/restored-at-kept`

When an item that has been brought back from the bin is written, or moves to the bin again, the server MUST keep its `restored_at`.

**Tests:** `compliance/trashed-at.test.ts › answers when an item was last brought back from the bin, by a restore or a transition`.

### `items/restored-at-fresh`

When an item that had been brought back from the bin is brought back again, the server MUST record the new time in its `restored_at`.

**Tests:** `compliance/trashed-at.test.ts › answers when an item was last brought back from the bin, by a restore or a transition`.

### `items/restored-at-restore`

When `POST /restore` names an archive of an item that had been brought back from the bin, the server MUST answer the item with the `restored_at` the archive holds.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › keeps an item brought back from the bin through an archive restored into a new instance`.

### `items/archived-hidden`

The server MUST leave an archived item out of a listing that names no `state`.

**Tests:** `compliance/state-default.test.ts › a listing that names no state answers the active state`.

### `items/archived-readable`

When `GET /items/{id}` names an archived item the key may read, the server MUST answer it.

**Tests:** `compliance/state-default.test.ts › a read by id answers an archived item and refuses one in the bin`.

### `items/write-in-bin`

If `PATCH /items/{id}`, `DELETE /items/{id}`, `PUT /items/{id}/tags`, `POST /items/{id}/tags`, `DELETE /items/{id}/tags/{tag}`, or `PUT` or `DELETE /items/{id}/extensions/{namespace}` names an item in the bin, then the server MUST answer `404 item_not_found`, with `details.trashed: true` only to a key that may read the item's type (`errors/bin-trashed`).

**Tests:** `correctness/trash.test.ts › deleted item is hidden from default queries`, `compliance/write-refusal-details.test.ts › answers 404 with details.trashed to a key that may read the type, and nothing to one that may not`.

### `items/write-archived`

When `PATCH /items/{id}`, `DELETE /items/{id}`, `PUT /items/{id}/tags`, `POST /items/{id}/tags`, `DELETE /items/{id}/tags/{tag}`, or `PUT` or `DELETE /items/{id}/extensions/{namespace}` names an archived item, the server MUST apply the write as it applies it to an active item.

**Reason:** an app can keep editing, tagging, and extending an item a person archived. A write to an item in the bin is refused (`items/write-in-bin`).

**Tests:** `correctness/archived-writes.test.ts › takes PATCH /items/{id} as it takes it on an active item, and leaves the state`, `› takes a move to the bin from DELETE /items/{id}, as an active item does`, `› take POST, PUT and DELETE on /items/{id}/tags as they do on an active item, and leave the state`, `› take PUT and DELETE on /items/{id}/extensions/{namespace} as they do on an active item, and leave the state`.

### `items/write-archived-state`

When `PATCH /items/{id}`, `PUT /items/{id}/tags`, `POST /items/{id}/tags`, `DELETE /items/{id}/tags/{tag}`, or `PUT` or `DELETE /items/{id}/extensions/{namespace}` names an archived item, names no `edges`, and the server applies the write, the server MUST leave the item archived.

**Reason:** a write that names `edges` can move the item as the edge chapter states (`edges/parts-late-binned`).

**Tests:** `correctness/archived-writes.test.ts › takes PATCH /items/{id} as it takes it on an active item, and leaves the state`, `› take POST, PUT and DELETE on /items/{id}/tags as they do on an active item, and leave the state`, `› take PUT and DELETE on /items/{id}/extensions/{namespace} as they do on an active item, and leave the state`.

### `items/archive-no-cascade`

When a transition moves an item to `archived`, on `POST /items/{id}/transition` or in a bulk action, the server MUST NOT change the state of an item that an edge of a type that cascades on delete (`edges/cascade-parent-of` and `edges/cascade-custom`) reaches from it.

**Reason:** archiving a host leaves its children's states as they stand. A move into the bin takes the items a cascading edge reaches (`items/trash-cascade`), and `edges/parts-archive` covers the host's parts.

**Tests:** `correctness/archived-writes.test.ts › changes the state of no other item, whatever edges the item holds`, `› changes the state of no other item on a bulk transition to archived`.

### `items/delete-version`

When `DELETE /items/{id}` names a `version` the item no longer holds, the server MUST answer `409 version_conflict` with the item under `current` and no `ancestor`.

**Reason:** a queued delete cannot remove an edit it never saw.

**Tests:** `compliance/write-refusal-details.test.ts › refuses a stale one as a stale write carrying nothing to merge, and trashes nothing`.

### `items/delete-unconditional`

When `DELETE /items/{id}` names no `version`, the server MUST move the item to the bin as it stands.

**Tests:** `compliance/write-refusal-details.test.ts › deletes unconditionally where no version is named`.

### `items/version-parameter`

If `DELETE /items/{id}` or `POST /items/{id}/purge` names a `version` that is not a positive whole number, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/purge-preconditions.test.ts › refuses a delete or purge version that is not a positive whole number`.

### `items/trash-cascade`

When a delete or a transition into the bin moves an item, on its own operation or in a bulk action, the server MUST move into the bin every item a cascading edge (`edges/cascade-parent-of` and `edges/cascade-custom`) reaches from it, at every depth.

**Reason:** the same trash also takes the parts that go with their hosts (`edges/parts-trash`), and what it takes is one set, so a `block` edge on any of it refuses the whole (`items/trash-blocked`).

**Tests:** `correctness/edges/edges-cascade.test.ts › a transition into the bin takes what a delete takes, and a restore brings it back`, `› takes what a cascade reaches on a bulk transition into the bin, and brings it back on a restore`.

### `items/trash-cascade-announced`

When a cascade moves an item into the bin, the server MUST announce `item.trashed` for it.

**Tests:** `compliance/cascade-marks.test.ts › marks an item a cascade trashed with the item named, and no item trashed on its own`, `› announces item.trashed with its mark for each item a transition into the bin takes`.

### `items/delete-announced`

When a delete or a transition into the bin moves an item into the bin, the server MUST announce `item.trashed` for it.

**Tests:** `compliance/cascade-marks.test.ts › marks an item a cascade trashed with the item named, and no item trashed on its own`, `› announces item.trashed with its mark for each item a transition into the bin takes`, `› announces item.trashed for the item a bulk transition into the bin names, and with its mark for each item it takes`.

### `items/trash-blocked`

If a delete or a transition into the bin would move an item that a `block` edge holds, as its from item or its to item, the item named or one the trash takes with it, then the server MUST answer `400 edge_constraint_violation`.

**Tests:** `correctness/edges/edges-cascade.test.ts › a block edge refuses a transition into the bin as it refuses a delete`, `› refuses a transition into the bin held by a block edge into the item, or on an item the cascade reaches`.

### `items/trash-blocked-names`

When the server refuses a move into the bin with `edge_constraint_violation`, the server MUST name in `details.blocking_edges` no edge the key may not read.

**Tests:** `compliance/edge-hidden-limits.test.ts › refuses a delete held by a blocking edge it cannot see, naming no hidden id`, `correctness/edges/edges-cascade.test.ts › a block edge refuses a transition into the bin as it refuses a delete`, `compliance/trash-named.test.ts › names no blocking edge the key may not read`.

### `items/trash-blocked-bulk`

When a bulk-action `transition` into the bin meets a `block` edge, the server MUST report that item in the job's `errors` with `edge_constraint_violation`.

**Tests:** `correctness/edges/edges-cascade.test.ts › a block edge refuses a transition into the bin as it refuses a delete`.

### `items/trash-connection`

If a delete's cascade would take a live `system.connection`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/edge-hidden-limits.test.ts › names nothing of a grant the key cannot read`.

### `items/trash-connection-hidden`

When the server refuses a delete for a live `system.connection` the key may not read, the server MUST NOT name that connection's id or type.

**Tests:** `compliance/edge-hidden-limits.test.ts › names nothing of a grant the key cannot read`.

### `items/trash-preview`

When `POST /items/trash-preview` names items that `POST /items/trash` would move to the bin, the server MUST answer `200` with, under `items`, each named item once in the order named, with its `id`, `type` and `version`, under `takes` each other item the key may read that trashing the named items together would move beneath it (`items/trash-cascade` and `edges/parts-trash-together`), leaves first and at most 100 with `truncated: true` where more were left out, and under `count` how many items the key may read that trash would move with it, the item included.

**Reason:** an agent or a person confirms a trash against what it takes, so the preview and the trash must agree.

**Tests:** `compliance/trash-preview.test.ts › names the item and everything a cascade would take with it, leaves first, and the trash then takes exactly that`.

### `items/trash-preview-count`

When the server answers `POST /items/trash-preview`, the server MUST answer under `count` how many items the key may read that trashing all the named items would move to the bin, counting once an item that more than one named item would take.

**Reason:** a person told how many items go needs the number that goes, not the sum of what each item would take on its own.

**Tests:** `compliance/trash-preview.test.ts › counts an item two named items would both take once in the whole`.

### `items/trash-preview-digest`

When the server answers `POST /items/trash-preview`, the server MUST answer under `digest` a SHA-256 hash, in lowercase hex, of every item `count` counts, each with its version, that differs between two previews of the same IDs whenever an item joins or leaves those items or one of them changes version.

**Reason:** `takes` lists at most 100 items, and a confirmation given against a preview must still cover the items it does not list.

**Tests:** `compliance/trash-preview.test.ts › changes its digest when an item past its list changes, and not otherwise`.

### `items/trash-digest-fingerprint`

When the server computes the `digest` of `POST /items/trash-preview`, the server MUST include in it the fingerprint of each item `count` counts beside the item's version.

**Reason:** a server restored between the preview and the trash can hold an item at the version the preview read with other content, and the person agreed to trash what the preview showed. `count` counts only items the key may read, so the digest discloses nothing the key may not read (`versions/fingerprint-disclosure`).

**Tests:** `compliance/fingerprint-confirmations.test.ts › refuses a trash naming a preview's digest once an item it counts holds other content at the version the preview read, and takes one whose item holds what the preview read`, `compliance/fingerprint-confirmations.test.ts › refuses a trash naming a preview's digest once such an item holds other content at the version the preview read, and counts it`, `compliance/fingerprint-unfilled.test.ts › judges a write naming a fingerprint for a version not yet filled as one naming another, binds a preview's digest and each confirmation to the fingerprint its content gives, and judges the same write as one naming that version once filled`.

### `items/trash-several`

When `POST /items/trash` names items, the server MUST move every named item, and every item trashing them together would take (`items/trash-cascade` and `edges/parts-trash-together`), to the bin.

**Reason:** two named items can share an item beneath them, and trashing them one at a time would change what the second takes once the first has gone.

**Tests:** `compliance/trash-preview.test.ts › trashes every named item and an item they share when what the trash would take is what the preview showed`.

### `items/trash-several-atomic`

If `POST /items/trash` fails after it has begun to move items, then the server MUST leave every named item, and every item trashing them together would take, as it was.

**Reason:** a trash that stopped partway would leave a person with some of the items they named in the bin and some not, and no way to tell which.

**Tests:** `compliance/trash-faults.test.ts › leaves every named item and the children their trash takes as they were when the trash fails, and trashes them all without the fault`.

### `items/trash-several-refused`

If `DELETE /items/{id}` would be refused for any one of the items `POST /items/trash` names, then the server MUST answer the trash with that refusal and move no item to the bin.

**Tests:** `compliance/trash-preview.test.ts › trashes none of the named items when one of them is refused`.

### `items/trash-digest-match`

When `POST /items/trash` names a `digest` equal to the one `POST /items/trash-preview` answers for the same IDs at the moment the trash commits, the server MUST move the named items and what their trash takes to the bin.

**Tests:** `compliance/trash-preview.test.ts › trashes every named item and an item they share when what the trash would take is what the preview showed`.

### `items/trash-digest-changed`

If `POST /items/trash` names a `digest` other than the one `POST /items/trash-preview` answers for the same IDs at the moment the trash would commit, then the server MUST answer `409 trash_plan_changed` with the digest now as `details.digest` and move no item to the bin.

**Reason:** a preview and the trash are two requests, so what was shown is compared inside the trash's own transaction, and a change landing between the two cannot slip past.

**Tests:** `compliance/trash-preview.test.ts › refuses with 409 trash_plan_changed and trashes nothing when a child was attached or edited since the preview`.

### `items/trash-digest-malformed`

If `POST /items/trash` names a `digest` that is not 64 lowercase hex characters, then the server MUST answer `400 validation_error` and move no item to the bin.

**Tests:** `compliance/trash-preview.test.ts › refuses a digest that is not a SHA-256 hash in hex with 400 validation_error`.

### `items/trash-preview-writes-nothing`

When the server answers `POST /items/trash-preview`, the server MUST NOT change the named items or any item beneath them.

**Tests:** `compliance/trash-preview.test.ts › writes nothing`.

### `items/trash-ids-bounds`

If `ids` on `POST /items/trash` or `POST /items/trash-preview` holds no ID or more than 20, then the server MUST answer `400 validation_error` naming `ids`.

**Tests:** `compliance/trash-preview.test.ts › takes 1 to 20 ids and refuses none or 21 with 400 validation_error naming ids, moving nothing`.

### `items/trash-preview-hidden`

When the trash a preview describes would move an item whose type the key may not read, the server MUST NOT list that item or count it.

**Tests:** `compliance/trash-preview.test.ts › neither lists nor counts an item beneath that the key cannot read`.

### `items/trash-preview-refusals`

If `DELETE /items/{id}` would be refused with `400 edge_constraint_violation`, `400 validation_error`, `403 type_not_permitted` or `404 item_not_found` for an item `POST /items/trash-preview` names, then the server MUST answer the preview with the same refusal.

**Tests:** `compliance/trash-preview.test.ts › refuses with the same edge_constraint_violation a delete is refused with, where a block edge holds the item`, `› refuses a key that may only read the item's type with 403 type_not_permitted`, `› answers 404 item_not_found for an item in the trash, and 400 invalid_id for an ID that is not one`.

### `items/trash-named`

When `POST /items/trash-named` names items, the server MUST move into the bin each distinct item its `items` name and no other item.

**Reason:** an app removes its own item without taking what hangs from it, so the cascades of `items/trash-cascade` and the parts of `edges/parts-trash` do not apply, even where every host of a part is named.

**Tests:** `compliance/trash-named.test.ts › bins exactly the named items, leaving cascade children and parts as they were`, `› bins a named item once however often it is named`.

### `items/trash-named-edges`

When `POST /items/trash-named` moves an item into the bin, the server MUST keep every edge the item holds.

**Tests:** `compliance/trash-named.test.ts › bins exactly the named items, leaving cascade children and parts as they were`.

### `items/trash-named-atomic`

If the server refuses an entry of `POST /items/trash-named`, then the server MUST leave every item the request names as it was.

**Tests:** `compliance/trash-named.test.ts › refuses a stale version and leaves every named item as it was`, `› refuses the whole request for a block edge on either end, and between two named items`.

### `items/trash-named-version`

If an entry of `POST /items/trash-named` names a `version` other than the one its item holds, then the server MUST answer `409 version_conflict` with the item's state under `current`.

**Reason:** each version is judged in the write that moves the items, so an item changed since the caller read it is never binned unseen.

**Tests:** `compliance/trash-named.test.ts › refuses a stale version and leaves every named item as it was`.

### `items/trash-named-from`

If an entry of `POST /items/trash-named` names a `from` of `active` or `archived` other than the state its item is in, and names no `version` other than the one its item holds and no `fingerprint` other than its item's, then the server MUST answer `409 state_conflict` with the state `from` named in `details.expected`, the state the item is in in `details.actual`, and the item's `id` in `details.id`.

**Reason:** a change of state moves no version (`versions/state-keeps-version`), so a version alone does not show that another writer archived an item since the caller saw it active. Nothing moves (`items/trash-named-atomic`).

**Tests:** `compliance/trash-named.test.ts › refuses an entry naming a from its item has left 409 state_conflict naming both states and the item, binning none of the named items, and bins entries whose from is their item's state`.

### `items/trash-named-from-same-write`

The server MUST judge the `from` of each entry of `POST /items/trash-named` in the write that moves the items, against the state each item is in when that write is made.

**Reason:** a state judged before the write and a move made after it would let another writer's change of state land between them unseen, as `items/trash-named-version` keeps a version from doing.

**Tests:** `compliance/trash-named.test.ts › refuses an entry naming a from its item has left 409 state_conflict naming both states and the item, binning none of the named items, and bins entries whose from is their item's state`.

### `items/trash-named-version-before-from`

If an entry of `POST /items/trash-named` names a `version` other than the one its item holds, or the item's current `version` and a `fingerprint` other than the item's, and a `from` other than the state its item is in, then the server MUST answer `409 version_conflict`, not `409 state_conflict`.

**Reason:** the server asks the version and its fingerprint (`versions/trash-named-fingerprint`) before `from`, as a transition does (`items/transition-version-before-from`), and the item it answers in `current` gives the writer its state too.

**Tests:** `compliance/trash-named.test.ts › answers an entry naming a stale version, or its item's version with another fingerprint, and a from its item has left version_conflict, not state_conflict`.

### `items/trash-named-access`

If `DELETE /items/{id}` would be refused with `403 type_not_permitted` or `404 item_not_found` for an item `POST /items/trash-named` names, then the server MUST answer the request with the same refusal.

**Tests:** `compliance/trash-named.test.ts › refuses a named item the key may not write, read or find out of the bin, as a delete does`.

### `items/trash-named-blocked`

If a `block` edge holds an item `POST /items/trash-named` names, as its from item or its to item, including an edge between two named items, then the server MUST answer `400 edge_constraint_violation`.

**Tests:** `compliance/trash-named.test.ts › refuses the whole request for a block edge on either end, and between two named items`.

### `items/trash-named-beneath-block`

When a `block` edge holds no item `POST /items/trash-named` names, the server MUST NOT refuse the request for that edge, even where the edge holds an item a cascade would reach from a named one.

**Reason:** the cascade does not move that item, so nothing the edge holds goes to the bin.

**Tests:** `compliance/trash-named.test.ts › is not refused for a block edge on a child it leaves in place`.

### `items/trash-named-repeat`

If two entries of `POST /items/trash-named` name one item with different `version`, `fingerprint` or `from` values, an entry that names none of one of them counting as a value of its own, then the server MUST answer `400 validation_error` naming `items`.

**Tests:** `compliance/trash-named.test.ts › refuses one item named with two versions or two states, or with a version or a state and without`, `› bins a named item once however often it is named`, `compliance/version-fingerprint-writes.test.ts › answers a trash-named entry naming its item's version with another fingerprint version_conflict, and bins none of the named items`.

### `items/trash-named-bounds`

If `items` on `POST /items/trash-named` holds no entry or more than 20, then the server MUST answer `400 validation_error` naming `items`.

**Tests:** `compliance/trash-named.test.ts › takes 1 to 20 entries and refuses none or 21`.

### `items/trash-named-malformed`

If an entry of `POST /items/trash-named` holds a member other than `id`, `version`, `fingerprint` and `from`, no `id`, a `version` that is not a positive whole number, or a `from` other than `active` or `archived`, then the server MUST answer `400`.

**Reason:** an item in the bin is not found by a named trash (`items/trash-named-access`), so `trashed` is never a state an entry can expect. A malformed `fingerprint` is answered under `versions/base-fingerprint-form`.

**Tests:** `compliance/trash-named.test.ts › refuses an entry that does not read, binning nothing`.

### `items/trash-named-marks`

When `POST /items/trash-named` moves an item into the bin, the server MUST answer it with no `trashed_by_cascade` or `trashed_with`.

**Reason:** each named item went on its own, so a restore of one brings back no other item the request named.

**Tests:** `compliance/trash-named.test.ts › bins exactly the named items, leaving cascade children and parts as they were`.

### `items/trash-named-announced`

When `POST /items/trash-named` moves items into the bin, the server MUST announce an `item.trashed` for each of them.

**Tests:** `compliance/trash-named.test.ts › announces item.trashed for each named item and for no other`.

### `items/trash-named-restore`

When a restore brings back an item `POST /items/trash-named` moved into the bin, the server MUST leave in the bin every other item that request moved.

**Tests:** `compliance/trash-named.test.ts › brings back one named item at a time, and leaves what an earlier trash took where it is`.

### `items/trash-named-earlier-marks`

When a restore brings back an item `POST /items/trash-named` moved into the bin, the server MUST leave in the bin each item an earlier trash moved there without marking it `trashed_with` that item.

**Tests:** `compliance/trash-named.test.ts › brings back one named item at a time, and leaves what an earlier trash took where it is`.

### `items/cascade-mark`

While an item a cascade moved into the bin stays there, the server MUST answer it with `trashed_by_cascade: true` wherever it answers the whole item and on every item event it records.

**Reason:** a connector must know a trash was a cascade, or it carries to the vendor a trash the person never made. A summary carries no mark: `GET /trash`, an owner trash action, `POST /items/addresses`, `GET /app-vendors/{vendor}/data` and the MCP `marfa_find` tool answer summaries.

**Tests:** `compliance/cascade-marks.test.ts › marks an item a cascade trashed with the item named, and no item trashed on its own`, `› answers the marks on POST /items/lookup, to each reader as it may be told`, `› marks an item a cascade trashed on the acknowledgement of a create naming its source and source id, and names the item trashed only to a key that may read its type`, `› marks an item a cascade trashed on the answer to a create repeated under its id, and names the item trashed only to a key that may read its type`, `› delivers the item.trashed of an item a cascade trashed with its mark, and the item trashed's own without one`.

### `items/cascade-mark-names`

While an item a cascade moved into the bin stays there, the server MUST answer it with `trashed_with` naming the item the delete or transition named, to a key that may read that item's type, and to no other key.

**Tests:** `compliance/cascade-marks.test.ts › names the item trashed only to a key that may read its type, and says a cascade took the item to any key that reads it`.

### `items/cascade-mark-none`

The server MUST NOT mark with `trashed_by_cascade` or `trashed_with` the item a delete named, an item trashed on its own, or a `system.*` item a cascade revokes.

**Tests:** `compliance/cascade-marks.test.ts › marks an item a cascade trashed with the item named, and no item trashed on its own`, `› marks no item a cascade revokes rather than trashes`.

### `items/cascade-mark-life`

The server MUST keep an item's cascade marks through a purge of the item they name.

**Tests:** `compliance/cascade-marks.test.ts › keeps the mark through a purge of the item named, and drops it when the item leaves the bin`.

### `items/cascade-mark-dropped`

When an item a cascade moved into the bin leaves it, by a restore or a transition, the server MUST drop its cascade marks.

**Tests:** `compliance/cascade-marks.test.ts › keeps the mark through a purge of the item named, and drops it when the item leaves the bin`.

### `items/server-mark`

While an item in the bin records no mover (`trashed_by` null), the server MUST answer it with `trashed_by_server: true`, to every credential that may read the item, wherever it answers the whole item and on every item event it records, an archive apart (`archive/archive-no-server-mark`).

**Reason:** a client that sends deletes back to the service an item came from must tell the server's own clean-up from a person's delete, or it deletes there what nobody chose to delete. The mark names no sign-in, so it needs no permission that `trashed_by` does. An item that an archive restored to the bin with no mover recorded carries it too (`items/restore-server-mark`): nothing shows that a person moved it, so the server reads it as the item the `feed-expiry` job moved, as `items/natural-key-expired` does. A summary carries no mark: `GET /trash`, an owner trash action, `POST /items/addresses`, `GET /app-vendors/{vendor}/data` and the MCP `marfa_find` tool answer summaries.

**Tests:** `compliance/trashed-by-server.test.ts › marks an expired item and what a cascade took with it on every read, to a key that sees no mover, and not what a key moved`, `› marks an expired item that a create repeated under its id answers, and the update that frees its key`.

### `items/server-mark-moved`

While an item in the bin records the sign-in, key or app that moved it (`items/trash-identity`), the server MUST answer it with `trashed_by_server: false`, to every credential that may read the item, wherever it answers the whole item and on every item event it records, an archive apart (`archive/archive-no-server-mark`).

**Reason:** an event is sent as it was recorded, so one recorded by a server that did not know the mark has none. An item in the bin, or its event, without the mark therefore means that the mover is not known, and a client can hold back instead of taking it for a person's delete. `false` says that a mover is recorded, not that anyone deleted this item: a part linked to a host already in the bin (`edges/parts-late-binned`) records whoever wrote the edge, with `trashed_by_cascade: true`. So a client that sends deletes on to another service skips an item on which either `trashed_by_cascade` or `trashed_by_server` is `true`.

**Tests:** `compliance/trashed-by-server.test.ts › marks an expired item and what a cascade took with it on every read, to a key that sees no mover, and not what a key moved`, `› answers false beside the cascade mark on a part linked to a host already in the bin`.

### `items/server-mark-none`

The server MUST NOT carry `trashed_by_server` on an item outside the bin.

**Tests:** `compliance/trashed-by-server.test.ts › marks an expired item and what a cascade took with it on every read, to a key that sees no mover, and not what a key moved`, `› drops the mark when the item leaves the bin, and answers false when a key moves the item there again`.

### `items/server-mark-dropped`

When an item in the bin leaves it, by a restore or a transition, the server MUST drop `trashed_by_server`, on the answer, on the item and on its `item.restored`.

**Tests:** `compliance/trashed-by-server.test.ts › drops the mark when the item leaves the bin, and answers false when a key moves the item there again`.

### `items/server-mark-delete-refused`

If `DELETE /items/{id}` names an item in the bin that carries `trashed_by_server: true`, then the server MUST leave the mark `true`.

**Reason:** the delete is answered `404 item_not_found` (`items/write-in-bin`) and moves nothing, so it records no mover.

**Tests:** `compliance/trashed-by-server.test.ts › keeps the mark on an expired item that a key then deletes, and answers the delete 404`.

### `items/server-mark-purged`

When the server purges an item in the bin, the server MUST carry on its `item.purged` the `trashed_by_server` the item had, whether the `trash-purge` job or a request purged it.

**Reason:** a client that was away for both the move and the purge may read the purge alone, and the item is gone, so the frame is the one place left that says whether anyone moved it.

**Tests:** `compliance/trashed-by-server.test.ts › marks the item.purged of an expired item that a key purged and of one the sweep purged, and answers false on that of an item a key moved`.

### `items/restore`

When `POST /items/{id}/restore` names an item in the bin, the server MUST move it to `active`, whatever state it had before the bin.

**Reason:** naming an item is a choice to make it active. What comes back with it comes back as it was (`items/restore-state`).

**Tests:** `correctness/trash.test.ts › deleted item can be restored`, `compliance/restore-state.test.ts › is active for an archived item trashed on its own and restored by its ID`, `› is active for an archived child restored by its ID while its parent stays in the bin, and as it was for what lies beneath it`.

### `items/restore-announced`

When a restore or a transition out of the bin moves an item out of the bin, the server MUST announce `item.restored` for it.

**Tests:** `compliance/events-contract.test.ts › announces item.restored when a trashed item comes back`, `› announces item.restored for an item a transition out of the bin brings back, at any depth`, `› announces item.restored for the item a transition out of the bin names`, `compliance/cascade-marks.test.ts › names the item moved on each item a transition out of the bin brings back, only to a key that may read its type`, `› names the item moved on each item a bulk transition out of the bin brings back, only to a key that may read its type`.

### `items/restore-announced-state`

When the server announces `item.restored`, the server MUST carry on the event's item the `state` the item came back to.

**Reason:** the event is how a client learns that an item came back `archived`. The server announces no `item.state_changed` for it.

**Tests:** `compliance/restore-state.test.ts › is the one it had when its parent or host took it, at every depth, by %s, on the item and on its item.restored`.

### `items/restore-live`

If `POST /items/{id}/restore` names an item not in the bin, then the server MUST answer `400 invalid_transition`.

**Tests:** `correctness/trash.test.ts › restoring a non-deleted item returns error`.

### `items/restore-version`

If `POST /items/{id}/restore` names a `version` the item no longer holds, then the server MUST answer `409 version_conflict` with the item under `current`, before it judges whether the item is in the bin.

**Reason:** a restore that names the version it was decided on lands only on that content (`versions/lifecycle-fingerprint`), and a writer learns from the answer that the item changed, whatever state it is now in.

**Tests:** `compliance/version-fingerprint-writes.test.ts › answers a restore naming a version the item no longer holds version_conflict with the item under current, before it asks whether the item is in the bin`.

### `items/restore-cascade`

When a restore, or a transition out of the bin on its own operation or in a bulk action, moves an item, the server MUST bring back every item that item's trash took through a cascading edge at every depth, and no item already in the bin when that trash ran.

**Reason:** a person who trashed a project by mistake gets it back whole, and nothing they had trashed before comes back with it. The state each item comes back to is `items/restore-state`, and the parts that come back with a host are `edges/parts-restore`.

**Tests:** `correctness/edges/edges-cascade.test.ts › restoring a parent brings back what its trash took, at every depth, and nothing trashed on its own`, `› does not restore with a parent a child that left the bin and was trashed on its own since`, `› a transition out of the bin brings back what the trash took, as a restore does`, `compliance/events-contract.test.ts › announces item.restored for an item the restore of its parent brings back`, `› announces item.restored for an item a transition out of the bin brings back, at any depth`, `compliance/bulk.test.ts › restores an item and what its trash took in one transition, counting each item once`.

### `items/restore-state`

When a restore, or a transition out of the bin on its own operation or in a bulk action, moves an item and brings back another with it, the server MUST move the other item to the state, `active` or `archived`, that it had when it went to the bin, unless `items/restore-state-unkept` applies to it.

**Reason:** a person who trashed a project by mistake does not archive again by hand what they had archived beneath it, and a connector does not take an item it archived for one the owner wants back.

**Tests:** `compliance/restore-state.test.ts › is the one it had when its parent or host took it, at every depth, by %s, on the item and on its item.restored`, `› is active for an archived child restored by its ID while its parent stays in the bin, and as it was for what lies beneath it`, `› is as it was for what lies beneath an item restored after the item whose trash took both is purged`, `› is the one a late part had when an edge took it to its host in the bin`, `› is the one it had for a key that may not read the type of the item whose trash took it`, `compliance/restore-cascade-marks.test.ts › brings the item back archived after a restore of the backup into a fresh server`.

### `items/restore-state-unkept`

When a restore or a transition out of the bin brings back an item it did not name, and a release that kept no earlier state put that item in the bin, the server MUST move the item to `active`.

**Tests:** `compliance/upgrade-from-release.test.ts › brings back active an item that v0.0.90 left in the bin with its parent, and as it was one a later trash takes`.

### `items/restore-audited`

When `POST /items/{id}/restore` or `POST /items/{id}/transition` brings back an item it did not name, the server MUST record an audit entry for that item whose `details` hold `from_state` `trashed` and, as `to_state`, the state the item came back to.

**Tests:** `compliance/restore-state.test.ts › is in the audit entry of each item a restore or a transition brings back`.

### `items/restore-bulk-order`

When a bulk transition out of the bin matches an item and the item whose trash took it, the server MUST bring the first back with the second, and not as an item the action names.

**Reason:** the bin lists the newest first, so a job that kept that order would name most children before their parent and make them `active` (`items/restore`). Where the action does not match the item whose trash took two others, because the filter leaves it out or it is purged, the job's order decides between those two: one named before the item above it comes back `active`.

**Tests:** `compliance/restore-state.test.ts › brings each back as it was where the children are matched before their parent and fill more than one page of the job`, `› is the one it had when its parent or host took it, at every depth, by %s, on the item and on its item.restored`.

### `items/restore-counted-once`

When a bulk transition out of the bin brings back an item both because the filter matched it and because a matched item's trash took it, the server MUST count it once.

**Tests:** `compliance/bulk.test.ts › restores an item and what its trash took in one transition, counting each item once`.

### `items/restore-child`

When a restore moves an item that a trash above it took, the server MUST bring back what that trash took beneath the item, and none of the item's siblings.

**Reason:** the state each comes back to is `items/restore-state`.

**Tests:** `correctness/edges/edges-cascade.test.ts › restoring an item the trash above took brings back what that trash took beneath it, and not its siblings`, `› restoring a child alone brings back only that child`.

### `items/restore-after-purge`

When the item a trash was keyed to is purged, the server MUST keep each item that trash took restorable as its own trash, with what lay beneath it.

**Tests:** `correctness/edges/edges-cascade.test.ts › restoring an item brings back what lay beneath it after the parent whose trash took them is purged`, `› restores a parent whose trash took a child purged since`, `compliance/cascade-marks.test.ts › keeps the mark through a purge of the item named, and drops it when the item leaves the bin`.

### `items/restored-with`

When a restore or a transition out of the bin brings back an item it did not name, the server MUST carry `restored_with` on that item's `item.restored`, naming the item named, to a key that may read the named item's type and to no other key.

**Tests:** `compliance/cascade-marks.test.ts › names the item restored on each item its restore brings back, and not on the item itself`, `› names the item moved on each item a transition out of the bin brings back, only to a key that may read its type`, `› names the item moved on each item a bulk transition out of the bin brings back, only to a key that may read its type`, `› names the item restored only to a key that may read its type`.

### `items/restored-with-none`

The server MUST NOT carry `restored_with` on the `item.restored` of the item a restore or a transition named.

**Tests:** `compliance/cascade-marks.test.ts › names the item restored on each item its restore brings back, and not on the item itself`, `› names the item moved on each item a transition out of the bin brings back, only to a key that may read its type`, `› names the item moved on each item a bulk transition out of the bin brings back, only to a key that may read its type`.

### `items/restore-archive-marks`

When an archive restore writes an item into the bin whose line records `trashed_by_cascade` and `trashed_with`, and the instance or the archive holds the item named, the server MUST keep both, so that restoring the item named from the bin brings the item back with it.

**Reason:** a restore that dropped the marks would leave each item a cascade trashed in the bin when its parent comes back, which the instance that was backed up would not.

**Tests:** `compliance/restore-cascade-marks.test.ts › brings the children back with their parent after a restore into a fresh server, as on the instance that was backed up`, `› skips an item the instance already holds and leaves it as it is`, `› marks a child with a parent the instance holds and the archive leaves out`.

### `items/restore-archive-marks-state`

When an archive restore keeps the cascade marks of an item whose line records `archived_before_trash`, the server MUST move the item to `archived` when a later restore from the bin brings it back with another item.

**Reason:** an archive from a release that writes no such field records none, and its items come back `active`.

**Tests:** `compliance/restore-cascade-marks.test.ts › records archived_before_trash on its line and on no other, and brings it back archived after a restore into a fresh server`, `› brings the item back active where its line records no archived_before_trash`.

### `items/restore-archive-marks-unheld`

When an archive restore writes an item into the bin whose line names in `trashed_with` an item that neither the instance nor the archive holds, the server MUST hold the item as its own trash, with no cascade marks.

**Reason:** an export names an item a purge removed, or one a `type`, `source` or time filter, or a key's reach, left out of the archive, and the instance that was backed up keeps the mark.

**Tests:** `compliance/restore-cascade-marks.test.ts › holds a child as its own trash when its parent was purged from the bin before the export`, `› holds a child as its own trash when a type filter left its parent out of the export`.

### `items/restore-archive-marks-alone`

When an archive restore writes an item into the bin whose line records `trashed_by_cascade` without `trashed_with`, the server MUST hold the item as its own trash, with no cascade marks.

**Reason:** an export names `trashed_with` only to a key that may read the type of the item named, so a line may record the cascade and not its host.

**Tests:** `compliance/restore-cascade-marks.test.ts › holds an item as its own trash when its line records trashed_by_cascade without trashed_with`.

### `items/restore-server-mark`

When an archive restore writes an item into the bin, the server MUST answer it with `trashed_by_server: true` where its line records no `trashed_by`, and with `trashed_by_server: false` where the line records one.

**Reason:** an archive line carries the mover and not the mark (`archive/archive-no-server-mark`), so the restored item answers what the item that was exported did.

**Tests:** `compliance/trashed-by-server.test.ts › keeps the mark through an archive, from the mover each line records and never from a mark a line names`.

### `items/restore-archive-marks-hosts`

When an archive restore writes an item into the bin that went there with its hosts through a `with-hosts` edge, the server MUST hold it as trashed with the item `trashed_with` names, and not as a part that waits for its other hosts.

**Reason:** an export records no `with-hosts` edge's part in a trash, so a restore cannot tell a part from any other item a cascade took.

**Tests:** `compliance/restore-cascade-marks.test.ts › holds the part as trashed with the host the line names, not as a part waiting for its other hosts`.

### `items/purge`

When `POST /items/{id}/purge` names an item in the bin, the server MUST delete it.

**Tests:** `correctness/trash.test.ts › purges a trashed item, after which every read answers 404`.

### `items/purge-announced`

When the server purges an item, the server MUST announce `item.purged` with the item as it stood, its cascade marks included.

**Tests:** `sync/deletions.test.ts › announces a purge, so a client offline across it learns the item is gone`, `compliance/cascade-marks.test.ts › names the item whose trash took it on the purge of an item a cascade trashed`, `compliance/cascade-marks.test.ts › names the item whose trash took it on each item a bulk purge purges, only to a key that may read its type`, `compliance/events-contract.test.ts › announces each item a bulk purge takes as item.purged`.

### `items/purge-edges`

When a purge deletes an item, the server MUST delete its edges and announce each `edge.deleted` with `purged_with` naming the item.

**Tests:** `compliance/cascade-marks.test.ts › names the purged item on each edge its purge took, and on no edge deleted by its own door`, `sync/deletions.test.ts › announces an edge removed by cascade, not only one removed by its own route`, `compliance/cascade-marks.test.ts › names the purged original on the edge.deleted of the link to its conflicted copy`, `compliance/cascade-marks.test.ts › names the purged item on each edge a bulk purge took`.

### `items/purge-gone`

When an item has been purged, the server MUST answer a read and a restore of its id, and a purge of it by a credential that holds `items.purge`, `404 item_not_found`.

**Reason:** a plugin's connector key without `items.purge` gets `403 forbidden` for a purge of an ID no item holds (`items/purge-permission`).

**Tests:** `correctness/trash.test.ts › purges a trashed item, after which every read answers 404`.

### `items/purge-live`

If `POST /items/{id}/purge` names an item not in the bin that the credential may write, sent by a credential that holds `items.purge` or by a plugin's connector key naming an item it may read that its connector alone wrote (`plugins/purge-own-source`), then the server MUST answer `400 invalid_transition`.

**Reason:** any other key without `items.purge` gets `403 forbidden` (`items/purge-permission`).

**Tests:** `correctness/trash.test.ts › refuses to purge an item that is not trashed`, `compliance/connector-purge.test.ts › refuses a purge of its own item outside the bin 400 invalid_transition, and purges it from the bin`.

### `items/purge-permission`

If a key without `items.purge` sends `POST /items/{id}/purge`, other than a plugin's connector key naming an item it may read that its connector alone wrote (`plugins/purge-own-source`), then the server MUST answer `403 forbidden` with `details.required_scope` `items.purge`.

**Reason:** a plugin's connector key gets this answer for an item of another source, one it may not read, an ID no item holds, a conflicted copy and an item another writer wrote a version of alike, so the answer tells it nothing of an item outside what it may purge.

**Tests:** `compliance/type-permissions.test.ts › a key without items.purge cannot purge`, `compliance/connector-purge.test.ts › refuses a purge of an item under another source, of one it cannot read and of an ID no item holds, 403 forbidden naming items.purge`.

### `items/purge-type-write`

If a key that may read an item's type but not write it sends `POST /items/{id}/restore` for that item in any state, or sends `POST /items/{id}/purge` for it in any state while it holds `items.purge` or is a plugin's connector key naming an item it may read that its connector alone wrote (`plugins/purge-own-source`), then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/type-permissions.test.ts › a key that may only read a type cannot purge a trashed item of it`, `› refuses a read-only key a purge of a live item, 403 type_not_permitted`, `compliance/connector-purge.test.ts › refuses a purge of its own item of a type it may only read 403 type_not_permitted, and purges it once it may write the type`.

### `items/purge-unreadable`

If `POST /items/{id}/purge` from a credential that holds `items.purge` names an item of a type the credential may not read, then the server MUST answer `404 item_not_found`.

**Reason:** a plugin's connector key without `items.purge` gets `403 forbidden` for an item it may not read (`items/purge-permission`).

**Tests:** `compliance/type-permissions.test.ts › answers 404 item_not_found to a purge of an item whose type the key cannot read`.

### `items/purge-version`

If `POST /items/{id}/purge` names a `version` the item no longer holds, then the server MUST answer `409 version_conflict` with the item under `current`.

**Reason:** a move to the bin does not change an item's version, so the version read before the trash is the one to send.

**Tests:** `compliance/purge-preconditions.test.ts › refuses a stale version with version_conflict, and the item survives`, `› purges at the version read before the trash, which trashing does not move`.

### `items/purge-undeclared-query`

If `POST /items/{id}/purge` names a query parameter it does not declare, then the server MUST answer `400 validation_error`.

**Reason:** a misspelled precondition dropped in silence would be an unconditional purge.

**Tests:** `compliance/purge-preconditions.test.ts › refuses a query parameter the purge operation does not declare, and purges nothing`.

### `items/state-writer-field`

When a credential sends `GET /items/{id}` with `include=writer` for an item it may read, the server MUST carry in `item` a `state_writer` holding the `kind`, `id` and `name` of the sign-in whose request last moved the item between active, archived, revoked and the bin, or `null` where no sign-in did.

**Reason:** `writer` names who wrote the item's content (`versions/writer-current`), and a move between states writes no version (`versions/state-keeps-history`), so a client that shows who archived, trashed or restored an item needs its own answer.

**Tests:** `compliance/state-writers.test.ts › answers the key that archived an item to another credential, and the one that brought it back`, `› answers the app that moved an item to the bin by the id and name its sign-in has`, `› answers the local command that restored an item from the bin`.

### `items/state-writer-bulk`

When a key sends `POST /items/bulk-get` with `writer` in `include`, the server MUST carry in each item of `data` a `state_writer` as `items/state-writer-field` states.

**Tests:** `compliance/state-writers.test.ts › answers the key that archived an item to another credential, and the one that brought it back`, `› names the requester of a bulk trash, a bulk action and a restore that a bulk action runs`.

### `items/state-writer-none`

While an item has never moved between states since the server recorded state writers, or a server job moved it last, the server MUST answer its `state_writer` as `null`.

**Reason:** a server job, such as the feed's expiry, moves an item with no sign-in's request, so no sign-in is named for it. A move made before the server recorded state writers is answered as `null` as well, even if a sign-in made it.

**Tests:** `compliance/state-writers.test.ts › answers null for an item that was created and has not moved, in any state it was created in`, `› answers null for an item the feed-expiry job moved to the bin, and the requester once it is restored`, `compliance/upgrade-from-release.test.ts › answers no state writer for an item v0.0.90 wrote, and names the sign-in that moves it after the upgrade`.

### `items/state-writer-recorded`

When a request moves an item between active, archived, revoked and the bin, the server MUST record the sign-in that sent the request as the item's `state_writer`, whichever operation moved it.

**Reason:** the transition, the delete, the restore, the revoking of a folder (which names the key that revoked it), a bulk write, a bulk action and the restore a bulk action runs each move state, and a door that recorded nothing would leave the previous mover named.

**Tests:** `compliance/state-writers.test.ts › answers the key that archived an item to another credential, and the one that brought it back`, `› answers the app that moved an item to the bin by the id and name its sign-in has`, `› answers the local command that restored an item from the bin`, `› names the requester of a bulk trash, a bulk action and a restore that a bulk action runs`, `› answers the key that revoked a folder`.

### `items/state-writer-cascade`

When a request moves an item into the bin or out of it together with other items, the server MUST record the sign-in that sent the request as the `state_writer` of each item the move takes.

**Tests:** `compliance/state-writers.test.ts › names the requester for each item a move to the bin takes along, and for each a restore brings back`.

### `items/state-writer-kept`

When a write leaves an item's state as it is, whether an update, a patch, an upsert that names a state or a transition to the state the item is in, the server MUST leave the item's `state_writer` as it was.

**Reason:** only a move between states makes a sign-in the one that last moved the item.

**Tests:** `compliance/state-writers.test.ts › leaves it as it was for an update, a patch and an upsert that names a state, and for a transition to the state the item is in`.

### `items/state-writer-opt-in`

When `GET /items/{id}` or `POST /items/bulk-get` does not name `writer` in `include`, the server MUST NOT carry a `state_writer` in the item.

**Reason:** the name of a sign-in shows the owner's other sign-ins to every credential that may read it (`versions/writer-field`), so an ordinary read does not widen who sees them.

**Tests:** `compliance/state-writers.test.ts › leaves it off an item read that does not name writer, and off every other member`.

### `items/state-writer-reach`

If a credential may not read the type of an item, then the server MUST NOT name the item's `state_writer` to it on `GET /items/{id}` or `POST /items/bulk-get`.

**Reason:** the credential reads it under the reach that decides whether it reads the item's `writer` (`versions/writer-current-reach`).

**Tests:** `compliance/state-writers.test.ts › gives a key that may not read the item's type no state writer, and no refusal other than the item's`.

### `items/state-writer-archive`

When `GET /export?format=archive` carries an item, the server MUST carry the item's `state_writer` on the item's line, or `null` where it has none.

**Tests:** `compliance/state-writers-archive.test.ts › carries the state writer on each item's line, null where the item never moved, and keeps it on restore`.

### `items/state-writer-restore`

When `POST /restore` writes an item whose line names a `state_writer`, the server MUST keep it as the item's `state_writer`.

**Reason:** a restore puts back a history that others wrote, so the sign-in that restores it moved none of the items (`versions/writer-restore`).

**Tests:** `compliance/state-writers-archive.test.ts › carries the state writer on each item's line, null where the item never moved, and keeps it on restore`.

### `items/state-writer-restore-none`

When `POST /restore` inserts an item from a line that names no `state_writer`, the server MUST write the item with a `state_writer` of `null`.

**Reason:** an archive an earlier release wrote names none, and a restore never refuses one for that. A restore that skips an item the instance already holds leaves that item's `state_writer` as it was.

**Tests:** `compliance/state-writers-archive.test.ts › restores an archive that names no state writer with none, without refusing it`.

### `items/state-writer-restore-bad`

If an item line of an archive names a `state_writer` that is neither `null` nor a writer that `versions/writer-restore-invalid` admits, then the server MUST answer `400 validation_error` naming the field.

**Reason:** the server checks an archived `state_writer` as it checks an archived `writer`. What the restore writes of a refused archive is the archive contract's rule.

**Tests:** `compliance/state-writers-archive.test.ts › refuses an archive that names a malformed state writer`.

## An item's display

An item's `display` is the name and the preview an app shows for it in a list, for an app that holds no working copy. A device answers the same two for an item its copy holds (`device/item-name`, `device/item-preview-field`).

### `items/display-operations`

When a credential names `display` in the `include` of `GET /items/{id}`, `GET /items`, `POST /items/bulk-get`, `POST /items/lookup`, `GET /search`, `GET /views/{id}/items` or `GET /occurrences`, the server MUST carry in each item it answers a `display` holding a `name` and a `preview`, each a string or `null`.

**Reason:** one implementation names and previews an item for every client.

**Tests:** `compliance/item-display.test.ts › answers display on each item where include names it, and never where it does not`, `› names and previews every shared case and part as a device does, null included`, `› ends a page of 200 items where the display it adds fills the page's bytes, and leaves out none`.

### `items/display-neighbors`

When `GET /items/{id}` names both `neighbors` and `display` in `include`, the server MUST carry a `display` in the item of each neighbor.

**Tests:** `compliance/item-display.test.ts › answers display on each neighbor only where include names display beside neighbors`.

### `items/display-opt-in`

When an operation that `items/display-operations` names does not name `display` in `include`, the server MUST NOT carry a `display` in an item.

**Reason:** a part's name comes from its host, so it changes with no write to the part, and a `display` a client kept would go stale with nothing to say so. Computing it also reads each item's body and looks for a host, which the first copy a device reads has no use for.

**Tests:** `compliance/item-display.test.ts › answers display on each item where include names it, and never where it does not`, `› answers display on each neighbor only where include names display beside neighbors`.

### `items/display-include-repeated`

When a query names `display` in `include` more than once in the one list, or with spaces around it, the server MUST answer as it does for `display` named once.

**Tests:** `compliance/item-display.test.ts › reads display named twice, with spaces around it or beside an empty name once`.

### `items/display-name`

The server MUST compute the `name` of an item's `display` by `types/item-name-part`, `types/item-name-binned-host`, `types/item-name-fields`, `types/item-name-markdown` and `types/item-name-text`.

**Tests:** `compliance/item-display.test.ts › names and previews every shared case and part as a device does, null included`, `› names a part after a host only for a credential that reads the host's type, at each operation`, `› names a part in the bin after its host, and by its own fields once the host is in the bin`, `› bounds the name and the preview of a body of hundreds of kilobytes with no line end`, `› names an item whose type is gone by the fields any type falls back on`.

### `items/display-name-none`

When no name candidate produces nonblank text, the server MUST answer the `name` of an item's `display` as `null`.

**Reason:** an app chooses its own placeholder, as it does over a working copy (`device/item-name-none`).

**Tests:** `compliance/item-display.test.ts › names and previews every shared case and part as a device does, null included`, `› names a part of a host with no name by the host's placeholder, and an empty item by null`, `› answers null for a body that is not a string`.

### `items/display-preview`

The server MUST compute the `preview` of an item's `display` by `device/item-preview-field` through `device/item-preview-none`, reading the effective display hints from the instance's type registry, and answer `null` where a device answers that the item has no preview.

**Reason:** an app shows the same line for an item whether it reads the item over HTTP or from a working copy.

**Tests:** `compliance/item-display.test.ts › names and previews every shared case and part as a device does, null included`, `› bounds the name and the preview of a body of hundreds of kilobytes with no line end`, `› answers null for a body that is not a string`, `› names an item whose type is gone by the fields any type falls back on`.

### `items/display-preview-part`

When the server names an item by `types/item-name-part` or `types/item-name-binned-host`, the server MUST compute the `preview` of its `display` as `device/item-preview-part` states.

**Tests:** `compliance/item-display.test.ts › names and previews every shared case and part as a device does, null included`, `› names a part of a host with no name by the host's placeholder, and an empty item by null`, `› names a part after a host only for a credential that reads the host's type, at each operation`.

## Bulk writes

`POST /items/bulk` writes a page of entries. Under `atomic: true`, the default, a refused entry rolls the whole page back; under `atomic: false` a refused entry leaves the others. Either way the page is one transaction, which commits once. A refused entry is an entry `errored` on a best-effort page and the page's rollback on an atomic one.

### `items/bulk-no-type`

If a key whose type map reaches no type sends `POST /items/bulk`, then the server MUST answer `403 type_not_permitted` before it reads the page, an empty page included.

**Tests:** `compliance/bulk-limits.test.ts › refuses a key that reaches no type before it reads the page, an empty page included`.

### `items/bulk-answer`

When the server accepts a `POST /items/bulk` page, the server MUST answer `200` with `counts` of `created`, `updated`, `skipped` and `errored` entries and one `results` entry for each entry sent, in the order sent.

**Tests:** `compliance/bulk.test.ts › round-trips export → bulk (create_only) with a new source_id`, `› atomic=false keeps the good entry and errors the unregistered type`.

### `items/bulk-entry-cap`

If a `POST /items/bulk` page holds more than 5,000 entries, then the server MUST answer `400 validation_error` with `details.cap` 5000.

**Tests:** `compliance/bulk-limits.test.ts › refuses a page of more than 5,000 entries, and takes one of 5,000`.

### `items/bulk-body-cap`

If a `POST /items/bulk` or `POST /items/bulk-actions` body is larger than 16 MiB, then the server MUST answer `413 request_too_large`.

**Tests:** `compliance/bulk-limits.test.ts › refuses a bulk body over 16 MiB with request_too_large, on both bulk item operations`.

### `items/bulk-undeclared-key`

If a `POST /items/bulk` body carries a top-level key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a misspelled `atomic` would otherwise be dropped and the page written under the default.

**Tests:** `compliance/bulk.test.ts › refuses a page or an entry carrying a key the operation does not declare, naming each one`.

### `items/bulk-entry-undeclared-key`

If a `POST /items/bulk` entry carries a key the operation does not declare, then the server MUST refuse that entry as `validation_error` naming each such key in the entry's own `details.unknown_body_fields`.

**Reason:** the entry is a create or an update, refused as `POST /items` and `PATCH /items/{id}` refuse one, and refused as an entry so that `atomic` decides what happens to the rest of the page.

**Tests:** `compliance/bulk.test.ts › refuses a page or an entry carrying a key the operation does not declare, naming each one`.

### `items/bulk-upsert`

When a `POST /items/bulk` entry under `mode: upsert`, the default, names a natural key that resolves an item that is active or archived, names no `edges`, and would change a field of the item, the server MUST update that item and report the entry `updated` with its `id`.

**Reason:** an entry that would change nothing is reported `skipped` (`items/bulk-unchanged`). An entry that names `edges` is covered by the edge chapter (`edges/parts-late-binned`).

**Tests:** `compliance/bulk.test.ts › upsert mode updates an existing (source, source_id) item in place`, `correctness/upsert-state-tags.test.ts › updates an archived item in place on POST /items and on POST /items/bulk, as it updates an active one`.

### `items/bulk-skipped`

When the server reports a `POST /items/bulk` entry `skipped`, the server MUST NOT write it.

**Tests:** `compliance/bulk.test.ts › create_only skips a repeated (source, source_id) as duplicate_source`, `› create_only skips an entry naming a held id as duplicate_id, live or in the bin, and writes nothing`, `› reads a natural key over trashed items, as the single create does`.

### `items/bulk-create-only`

When a `POST /items/bulk` entry under `mode: create_only` names a natural key that resolves an item, live or in the bin, the server MUST report it `skipped` with `reason: "duplicate_source"`.

**Tests:** `compliance/bulk.test.ts › create_only skips a repeated (source, source_id) as duplicate_source`, `› reads a natural key over trashed items, as the single create does`.

### `items/bulk-create-only-id`

When a `POST /items/bulk` entry under `mode: create_only` names an `id` an item holds, live or in the bin, and a natural key that resolves no item, the server MUST report it `skipped` with `reason: "duplicate_id"` and that `id`.

**Reason:** an id the caller minted is its own, so a repeat is an acknowledgment, not a refusal that rolls back every page that re-syncs it.

**Tests:** `compliance/bulk.test.ts › create_only skips an entry naming a held id as duplicate_id, live or in the bin, and writes nothing`.

### `items/bulk-skipped-id`

When the server reports a `POST /items/bulk` entry `skipped` for an item of a type the key may not read, the server MUST NOT name the item's `id`, except under `reason: "duplicate_id"`, where the `id` is the one the entry itself sent.

**Reason:** a caller that sent an id already knows it, so naming it back discloses nothing (`items/bulk-create-only-id`).

**Tests:** `compliance/claimed-sources.test.ts › tells a key its natural key is taken, and nothing of an item it may not read`, `compliance/bulk.test.ts › create_only skips a repeated (source, source_id) as duplicate_source`.

### `items/bulk-trashed`

When a `POST /items/bulk` entry under `mode: upsert` names a natural key or an `id` that resolves an item in the bin, of a type the key may write and the entry declares, and `items/natural-key-expired-bulk` does not apply, the server MUST report it `skipped` with `reason: "trashed"` and the item's `id`.

**Reason:** a connector re-syncing a page that holds an item the person trashed must neither revive it nor fail the page.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › creates the item for a bulk entry under upsert, and skips one that a person trashed`, `compliance/bulk.test.ts › reads a natural key over trashed items, as the single create does`, `› acknowledges an upsert entry naming the id of an item in the bin, and refuses one of another type`, `compliance/schema-enforcement.test.ts › answers a trashed item the same on POST /items and on a bulk entry, whatever the list names`.

### `items/bulk-trashed-unwritable`

If a `POST /items/bulk` entry under `mode: upsert` names a natural key that resolves an item in the bin of a type the key may not write, then the server MUST refuse the entry `type_not_permitted` without the item's `id`.

**Tests:** `compliance/claimed-sources.test.ts › gates a bulk entry resolving a trashed item on the item's type, and names no id`.

### `items/bulk-trashed-other-type`

If a `POST /items/bulk` entry under `mode: upsert` and without `retype: true` names a natural key that resolves an item in the bin of another type than the entry declares, then the server MUST refuse the entry `type_mismatch` with `details.actual_type` naming the item's type.

**Tests:** `compliance/claimed-sources.test.ts › gates a bulk entry resolving a trashed item on the item's type, and names no id`.

### `items/bulk-id-other-type`

If a `POST /items/bulk` entry under `mode: upsert` and without `retype: true` names an `id` that an item of another type the key may read holds, live or in the bin, then the server MUST refuse the entry `id_reused`.

**Tests:** `compliance/bulk.test.ts › tells a reused id from a mistaken declaration, as the single-item doors do`, `› acknowledges an upsert entry naming the id of an item in the bin, and refuses one of another type`.

### `items/bulk-natural-key-other-type`

If a `POST /items/bulk` entry under `mode: upsert` and without `retype: true` names a natural key that resolves a live item of another type, then the server MUST refuse the entry `type_mismatch`.

**Tests:** `compliance/bulk.test.ts › tells a reused id from a mistaken declaration, as the single-item doors do`.

### `items/bulk-version`

If a `POST /items/bulk` entry under `mode: upsert` names a `version` that the item it resolves no longer holds, whose snapshot the key may read, and changes a field another writer changed since, then the server MUST refuse the entry `version_conflict`.

**Tests:** `sync/idempotency.test.ts › a bulk entry naming a stale version is refused, and rolls the page back or not as atomic says`, `compliance/bulk.test.ts › takes properties_mode on an entry as PATCH takes it, stale versions included`, `compliance/version-order.test.ts › merges an entry that collides on nothing, and refuses one that collides as errored with its code and message`, `› rolls the whole batch back under atomic true when one entry collides`.

### `items/bulk-version-missing`

If a `POST /items/bulk` entry names a `version` other than 0, and neither its `id` nor its natural key resolves an item, in the bin or out of it, then the server MUST refuse the entry `item_not_found`, under `mode: upsert` and under `mode: create_only`.

**Reason:** a version names an item the writer read, so an entry that names one for an item that is gone, a purged one included, is never a create. A version of 0 says the writer read no item, and creates one only where neither key matches (`versions/bulk-claim-none`). Under `mode: upsert` an item in the bin answers `skipped` with the reason `trashed` (`items/bulk-trashed`); under `mode: create_only` it answers `duplicate_source` or `duplicate_id`. Under `atomic: true` the page is refused `bulk_atomic_rollback` with status 404.

**Tests:** `compliance/bulk.test.ts › refuses an entry naming a version for an item no id or natural key resolves, item_not_found, and creates nothing`, `sync/idempotency.test.ts › takes a bulk entry's version of zero as the claim that there is no item, in both modes`.

### `items/bulk-version-other-item`

If a `POST /items/bulk` entry names a `version` other than 0 and an `id`, and its natural key resolves an item that is not the item that `id` names, then the server MUST refuse the entry `validation_error` with `details.field` `id`, `details.requested_id` and `details.existing_id`.

**Reason:** a version is the version of the item the writer read, and that item is the one its `id` names, so the entry lands on no other. `POST /items` refuses a natural key and an `id` that name two items whatever the version (`items/natural-key-id-mismatch`). A natural key that resolves an item the key may not read answers `type_not_permitted` first (`items/natural-key-unreadable`).

**Tests:** `compliance/bulk.test.ts › refuses an entry naming a version and an id when its natural key resolves another item, and writes neither`.

### `items/bulk-read-tags-stale`

If a `POST /items/bulk` entry names `read_tags` that are not the same set of tags as the item it writes now holds, or names a tag where it creates an item, then the server MUST refuse the entry `version_conflict`.

**Reason:** a tag write leaves the item's version as it is (`versions/metadata-keeps-version`), so an entry's `version` cannot tell that another writer changed the tags since the reader read them, as `items/tags-replace-read-stale` says for `PUT /items/{id}/tags`. The server compares the tags in the transaction that writes the entry. Under `atomic: false` the refusal is that entry's error, and under `atomic: true` it rolls the page back. An entry skipped for an item in the bin (`items/bulk-trashed`) or as a duplicate under `mode: create_only` writes nothing, so it is not compared. An entry that would leave the item unchanged is compared.

**Tests:** `compliance/bulk.test.ts › writes an entry only when the tags it names as read are the item's, in any order`.

### `items/bulk-read-tags-current`

When a `POST /items/bulk` entry names `read_tags` that are the same set of tags as the item it writes now holds, whatever their order and however often one is named, or names none where it creates an item, the server MUST write the entry as it writes one that names no `read_tags`.

**Tests:** `compliance/bulk.test.ts › writes an entry only when the tags it names as read are the item's, in any order`.

### `items/bulk-source-id-move`

If a `POST /items/bulk` entry resolves an item by its `id` and names another `source_id` for an item under a source that is neither the credential's own nor one its key claims, then the server MUST refuse the entry `forbidden` with `details.source`.

**Reason:** an import source is neither, as `items/update-source-id-forbidden` says.

**Tests:** `compliance/claimed-sources.test.ts › refuses a key moving a natural key under a source it does not write under`, `compliance/import-sources.test.ts › refuses to move a natural key or settle a tombstone under an import source, which no credential owns`.

### `items/bulk-properties-mode`

When a `POST /items/bulk` entry resolves an item, the server MUST apply its `properties_mode` as `PATCH /items/{id}` does, a stale `replace` merged as `versions/merge-replace-clear` states.

**Tests:** `compliance/bulk.test.ts › takes properties_mode on an entry as PATCH takes it, stale versions included`.

### `items/bulk-atomic`

If an entry of a `POST /items/bulk` page under `atomic: true` is refused, then the server MUST write no entry of the page and answer `bulk_atomic_rollback` with the entry's code in `details.code` and its position in `details.index`.

**Tests:** `compliance/bulk.test.ts › atomic rollback on invalid type returns 400 and leaves no items`, `› gates bulk writes per item type, and on nothing else`, `sync/idempotency.test.ts › a bulk entry naming a stale version is refused, and rolls the page back or not as atomic says`.

### `items/bulk-atomic-status`

When the server answers `bulk_atomic_rollback`, the server MUST answer it with the status the refused entry's code carries on its own operation.

**Reason:** the status tells the caller what to do next, and an item that moved is not fixed by re-reading the body.

**Tests:** `compliance/bulk.test.ts › answers a rollback at the status of the refusal inside it`, `compliance/links.test.ts › refuses a bulk entry a link another item holds, on both halves`.

### `items/bulk-atomic-undeclared-first`

When a `POST /items/bulk` page under `atomic: true` holds an entry with a key the operation does not declare, the server MUST answer the rollback for the first such entry before it judges any entry's other fields, types or sources, or looks any entry up.

**Reason:** the shape of a request is judged before anything it names, so a caller fixing a misnamed field is not first sent after a refusal it would meet anyway.

**Tests:** `compliance/bulk.test.ts › judges an undeclared key under atomic before any other entry refusal, and each entry alone without it`.

### `items/bulk-atomic-gates-first`

When the server reads a `POST /items/bulk` page under `atomic: true` that holds no entry with a key the operation does not declare, the server MUST refuse an entry of a type the key may not write, or naming a source it does not claim, before it looks any entry up.

**Reason:** otherwise a stale entry ahead of it answers `409`, and the caller re-reads an item when the cause is a permission it lacks.

**Tests:** `compliance/claimed-sources.test.ts › refuses an atomic page for an entry's source or type before a stale entry ahead of it`.

### `items/bulk-answers-reads`

While a `POST /items/bulk` page is being written, the server MUST answer a read that arrives without waiting for the page to end.

**Reason:** a page may hold thousands of entries, and an instance that stops answering for its length looks down to every other caller.

**Tests:** `compliance/bulk-page-answers-others.test.ts › answers a read of an item an atomic items page is updating, with the item as it was`, `› answers a read of an item an items page under atomic: false is updating, with the item as it was`.

### `items/bulk-atomic-unseen`

While a `POST /items/bulk` page under `atomic: true` is being written, the server MUST answer a read of an item the page writes with the item as it stood before the page.

**Tests:** `compliance/bulk-page-answers-others.test.ts › answers a read of an item an atomic items page is updating, with the item as it was`.

### `items/bulk-best-effort-unseen`

While a `POST /items/bulk` page under `atomic: false` is being written, the server MUST answer a read of an item the page writes with the item as it stood before the page.

**Reason:** the page is durable only once it commits, so an entry another caller could read sooner might still be lost to a power cut after it was read.

**Tests:** `compliance/bulk-page-answers-others.test.ts › answers a read of an item an items page under atomic: false is updating, with the item as it was`.

### `items/bulk-best-effort`

If an entry of a `POST /items/bulk` page under `atomic: false` is refused, then the server MUST report it `errored` with its `error.code` and `error.details`.

**Tests:** `compliance/bulk.test.ts › atomic=false keeps the good entry and errors the unregistered type`, `compliance/claimed-sources.test.ts › refuses a bulk entry naming a source its key does not claim, and rolls an atomic page back`.

### `items/bulk-best-effort-others`

When the server refuses an entry of a `POST /items/bulk` page under `atomic: false`, the server MUST still write the page's other entries.

**Tests:** `compliance/bulk.test.ts › atomic=false keeps the good entry and errors the unregistered type`, `compliance/claimed-sources.test.ts › refuses a bulk entry naming a source its key does not claim, and rolls an atomic page back`.

### `items/bulk-errored-wrote-nothing`

When the server reports a `POST /items/bulk` entry `errored` without `error.details.write_outcome: "unknown"`, the server MUST have written none of its item, tags and inline edges.

**Tests:** `compliance/bulk.test.ts › writes nothing for a best-effort entry whose edge's to item is missing`.

### `items/bulk-outcome-unknown`

If the server cannot confirm whether a `POST /items/bulk` page under `atomic: false` committed, then the server MUST report each entry the page wrote `errored` with `error.details.write_outcome: "unknown"`, counted under `errored` alone, in a `200` answer.

**Reason:** the caller reconciles each of those entries' stored state before retrying it, or sends the same page again under the `Idempotency-Key` it first sent (`items/bulk-keyed-unknown`), and never sends the page again without one.

**Tests:** `compliance/write-faults.test.ts › reports each entry it wrote errored with write_outcome unknown and the code internal_error, counted under errored alone, and a refused entry as refused`.

### `items/bulk-keyed`

The server MUST honor an `Idempotency-Key` on `POST /items/bulk` under `atomic` true and false, as `items/idempotency-replay` says.

**Reason:** a client that lost the answer to a page sends the page again and learns what its own write did, rather than judging it by values another writer may have set.

**Tests:** `compliance/bulk-keyed.test.ts › answers a page sent again under its key from the record, keeping a change made between the two`, `› answers an empty page sent again under its key from the record`.

### `items/bulk-keyed-once`

When a credential repeats a `POST /items/bulk` page under its `Idempotency-Key`, including a page whose first answer the credential never read, the server MUST NOT write an entry of the page again.

**Tests:** `compliance/bulk-keyed.test.ts › writes a page once when its first answer was never read and it is sent again`.

### `items/bulk-keyed-reused`

If a credential sends a `POST /items/bulk` page under an `Idempotency-Key` it used with another page, then the server MUST answer `422 idempotency_key_reused`.

**Tests:** `compliance/bulk-keyed.test.ts › refuses a key sent again with another page, writing nothing`.

### `items/bulk-keyed-reused-writes-nothing`

If the server answers `422 idempotency_key_reused` to a `POST /items/bulk` page, then the server MUST NOT write an entry of it.

**Tests:** `compliance/bulk-keyed.test.ts › refuses a key sent again with another page, writing nothing`.

### `items/bulk-keyed-refused-entry`

When the server replays a `POST /items/bulk` page holding an entry it first refused, the server MUST NOT hold the credential to a grant that only the refused entry asked for.

**Reason:** the first answer was `200` and reported the refusal on its entry, so a replay asking for that grant would refuse the whole page and hide what the other entries did.

**Tests:** `compliance/bulk-keyed.test.ts › replays a page whose refused entry asked for a grant the key never held`.

### `items/bulk-keyed-unknown`

If the server answers a keyed `POST /items/bulk` page with `write_outcome: "unknown"` and stored nothing of the page, then the server MUST write the page when it is sent again under the same key.

**Reason:** an answer that cannot say what was stored is not kept, so a repeat learns it: the kept answer where the page landed, and the write itself where it did not.

**Tests:** `compliance/write-faults.test.ts › writes a keyed page that never committed when it is sent again under its key`.

### `items/bulk-reason`

When the server reports a bulk entry `skipped`, the server MUST give its `reason` as `duplicate_source`, `duplicate_id`, `trashed` or `unchanged` on `POST /items/bulk`, and as `duplicate_edge` on `POST /edges/bulk`.

**Reason:** `reason` is a closed list, so a generated client branches on it with every case known.

**Tests:** `compliance/bulk.test.ts › create_only skips a repeated (source, source_id) as duplicate_source`, `› create_only skips an entry naming a held id as duplicate_id, live or in the bin, and writes nothing`, `› reads a natural key over trashed items, as the single create does`, `› reports an upsert entry whose item would not change skipped as unchanged, and counts and writes only the entries that change`, `compliance/edges-bulk.test.ts › create_only surfaces duplicates as skipped with reason duplicate_edge`.

### `items/bulk-unchanged`

When an upsert entry of `POST /items/bulk` would leave the item it matches as it stands, the server MUST report it `skipped` with `reason` `unchanged`, counted under `skipped` alone.

**Reason:** an entry that changes nothing is the same as one the page did not carry, and a client that replays a page after a lost answer is told so.

**Tests:** `compliance/bulk.test.ts › reports an upsert entry whose item would not change skipped as unchanged, and counts and writes only the entries that change`.

### `items/bulk-unchanged-silent`

When `POST /items/bulk` reports an entry `skipped` with `reason` `unchanged`, the server MUST NOT announce an event for it.

**Tests:** `sync/acknowledged.test.ts › answers an update, an upsert and a bulk entry that change nothing without announcing an event, and announces the same writes once they change something`.

### `items/bulk-reason-none`

The server MUST NOT give a `reason` on a bulk entry it reports `created`, `updated` or `errored`.

**Reason:** a reason says why a write did not happen.

**Tests:** `compliance/bulk.test.ts › create_only skips an entry naming a held id as duplicate_id, live or in the bin, and writes nothing`, `compliance/edges-bulk.test.ts › create_only surfaces duplicates as skipped with reason duplicate_edge`.

### `items/bulk-event-log`

When a bulk operation writes an item or an edge, the server MUST write its event to the event log, whatever `enable_fanout` says.

**Reason:** a client rebuilding its state replays the log, and a write missing from it is one that client never learns of.

**Tests:** `sync/replay.test.ts › carries a bulk write, so a catch-up after an import is complete`.

### `items/bulk-fanout`

When `POST /items/bulk`, `POST /edges/bulk` or `POST /items/bulk-actions` names no `enable_fanout: true`, or `POST /types/{id}/move` gives an item the type `to`, the server MUST NOT deliver those writes to outbound webhooks.

**Reason:** one call writes thousands of items, and a delivery for each to each subscriber is not what the caller asked for. A type move takes no `enable_fanout`, so the items it moves reach a stream (`types/move-announced`) and no webhook.

**Tests:** `compliance/webhooks.test.ts › calls out for a bulk write only when the call asks for fan-out`, `› calls out for a bulk edge write only when the call asks for fan-out`, `› calls out for a bulk action only when the call asks for fan-out`, `compliance/type-move.test.ts › announces each moved item to a stream and delivers it to no webhook, while the same webhook delivers a later write`.

### `items/single-write-fanout`

When a single-item operation writes an item, the server MUST deliver the write to the outbound webhooks it matches.

**Tests:** `compliance/webhooks.test.ts › delivers a matching event to the URL with a verifiable signature`.

### `items/restore-no-fanout`

The server MUST NOT deliver the writes of `POST /restore` to outbound webhooks.

**Tests:** `compliance/webhooks.test.ts › never calls out for an archive restore`.

## Bulk actions

`POST /items/bulk-actions` applies one action to every item a filter matches, as a job.

### `items/bulk-action`

When a key sends `POST /items/bulk-actions` naming an action and a filter and no `dry_run`, the server MUST answer `202` with a job in `queued` and its `matched` count.

**Tests:** `compliance/bulk.test.ts › POST returns 202 with a queued envelope; status terminates completed`.

### `items/bulk-action-applies`

When a bulk-action job runs, the server MUST apply its `transition`, `purge`, `update_tags`, `update_tier`, `update_properties` or `update_occurred_at` to each item the filter matched when the job was queued.

**Tests:** `compliance/bulk.test.ts › transition archives every match (async job path)`, `› purge deletes matching items (with confirm)`, `› update_tags adds and removes`, `› update_tier and update_properties both land`, `› update_occurred_at overrides the item's own time`.

### `items/bulk-action-caller-gone`

When a bulk-action job is saved and the connection that asked for it closes before the server answers, the server MUST run the job as it would have for an answered request.

**Tests:** `compliance/caller-gone.test.ts › runs a bulk action`.

### `items/bulk-action-relative-date`

When the filter of a `POST /items/bulk-actions` request holds a relative date, the server MUST count it from today, in the filter's `time_zone` or in UTC, when it takes the request.

**Reason:** a job that waits past midnight then changes the items its `matched` counted.

**Tests:** `compliance/filter-relative-dates.test.ts › settles the date of a bulk action when it is asked for, not when its job runs`.

### `items/bulk-action-dry-run`

When `POST /items/bulk-actions` names `dry_run: true`, the server MUST answer `200` with `matched` and the matched `ids`.

**Tests:** `compliance/bulk.test.ts › dry_run stays synchronous and returns matched ids without mutating`, `compliance/bulk-limits.test.ts › lists a live item in a purge dry run, which the purge then leaves`.

### `items/bulk-action-dry-run-inert`

When `POST /items/bulk-actions` names `dry_run: true`, the server MUST NOT change any item.

**Tests:** `compliance/bulk.test.ts › dry_run stays synchronous and returns matched ids without mutating`.

### `items/bulk-action-cap`

If a bulk action's filter matches more items than its `max_items`, which is 10,000 when the request names none and counts as 50,000 when it names more, then the server MUST answer `400 bulk_cap_exceeded` with `details.cap`.

**Tests:** `compliance/bulk-limits.test.ts › refuses a bulk action matching more than 10,000 items when it names no max_items`, `› counts a max_items above 50,000 as 50,000`, `compliance/purge-preconditions.test.ts › caps the items the purge takes, not the filter's whole match`.

### `items/bulk-action-undeclared`

If a `POST /items/bulk-actions` body, or its filter, carries a key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`, a key of the filter as `filter.<key>`.

**Reason:** a dropped filter field is not a narrower match set but every item the credential may write, so the operation refuses the field rather than strips it.

**Tests:** `compliance/bulk-limits.test.ts › refuses a body key the bulk-action operation does not declare, naming it`, `compliance/bulk.test.ts › refuses a filter field it does not declare, naming it`, `sync/time-filters.test.ts › refuses an undeclared bound inside a bulk-action filter, where a dropped bound is every item`.

### `items/bulk-action-own-time`

When a bulk action's filter names `occurred_after` or `occurred_before`, the server MUST match items whose own time is strictly after or strictly before it.

**Tests:** `compliance/bulk.test.ts › narrows a match set by the item's own time`, `compliance/bulk-limits.test.ts › matches own time strictly after occurred_after and strictly before occurred_before`.

### `items/bulk-purge-permission`

If a key without `items.purge` sends a bulk `purge`, a dry run included, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/bulk.test.ts › purge is refused to a key holding no permissions`, `compliance/bulk-limits.test.ts › asks a purge dry run for items.purge and confirm, as it asks a purge`.

### `items/bulk-purge-confirm`

If a bulk `purge`, a dry run included, does not name `confirm: "PURGE"`, then the server MUST answer `400 bulk_confirmation_required`.

**Tests:** `compliance/bulk.test.ts › purge without confirm returns 400 bulk_confirmation_required`, `compliance/bulk-limits.test.ts › asks a purge dry run for items.purge and confirm, as it asks a purge`.

### `items/bulk-purge-bin-only`

When a bulk `purge` reaches an item that is not in the bin when the job runs, the server MUST leave it and report it in the job's `errors` with `invalid_transition`.

**Tests:** `compliance/bulk.test.ts › purge leaves a match that is not in the trash, and reports it invalid_transition`, `compliance/bulk-limits.test.ts › lists a live item in a purge dry run, which the purge then leaves`.

### `items/bulk-purge-expected-ids`

When a bulk `purge` or its dry run names `expected_ids`, the server MUST match only the items both listed and matched by the filter when the request is made.

**Reason:** a purge confirmed against a dry run takes no item the dry run did not show.

**Tests:** `compliance/purge-preconditions.test.ts › does not purge an item trashed after the dry run`, `› does not purge a listed id the filter no longer matches`.

### `items/bulk-purge-expected-ids-cap`

When a bulk `purge` names `expected_ids`, the server MUST hold its `max_items` to the items it matches, not to the filter's whole match.

**Tests:** `compliance/purge-preconditions.test.ts › caps the items the purge takes, not the filter's whole match`.

### `items/bulk-purge-expected-ids-refused`

If `expected_ids` is empty, or named on an action other than `purge`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/purge-preconditions.test.ts › refuses an empty expected_ids, and purges nothing`, `› refuses expected_ids on an action other than purge`.

### `items/bulk-action-item-atomic`

When a bulk action reports an item in the job's `errors`, the server MUST have left that item, its edges and what its cascade reached as they were.

**Tests:** `compliance/bulk.test.ts › purge leaves a match that is not in the trash, and reports it invalid_transition`, `correctness/edges/edges-cascade.test.ts › a block edge refuses a transition into the bin as it refuses a delete`.

### `items/bulk-action-item-rules`

When a bulk action writes an item, the server MUST hold the write to the rules the single-item operation holds it to, reporting a refused item in the job's `errors` with the code that operation answers.

**Tests:** `compliance/links.test.ts › reports a link another item holds per item of a bulk update_properties`, `correctness/edges/edges-cascade.test.ts › a block edge refuses a transition into the bin as it refuses a delete`, `compliance/odd-input.test.ts › refuses a tag or property name the item doors refuse`.

### `items/bulk-action-selection-moved`

If the credential's source filter changes, or hides a matched item, while the server selects a bulk action's items, then the server MUST answer `403 forbidden` without a count or ids.

**Tests:** `compliance/bulk-job-holds.test.ts › is answered 403 forbidden, without a count or ids, when the key's source filter %s while it selects`.

### `items/job-read`

When the credential that queued a bulk-action job, a caller with `instance.read`, or local authority sends `GET /items/bulk-actions/jobs/{id}`, the server MUST answer the job's `status`, `matched`, `processed`, `succeeded` and `errored`.

**Tests:** `compliance/bulk.test.ts › POST returns 202 with a queued envelope; status terminates completed`, `compliance/bulk-limits.test.ts › lets instance.read and instance.maintain read and cancel any job`.

### `items/job-result`

When a job ends `completed` or `failed`, the server MUST answer its `result`, naming the action and, for a purge, `blob_hashes_referenced`.

**Tests:** `compliance/bulk.test.ts › POST returns 202 with a queued envelope; status terminates completed`, `› purge deletes matching items (with confirm)`.

### `items/job-not-found`

If `GET /items/bulk-actions/jobs/{id}` or its cancel names a job that does not exist, then the server MUST answer `404 bulk_job_not_found`.

**Tests:** `compliance/bulk.test.ts › GET on an unknown id returns 404 bulk_job_not_found`, `› cancel on an unknown id returns 404 bulk_job_not_found`.

### `items/job-other-credential`

If a credential other than the one that queued a job reads it without `instance.read` or cancels it without `instance.maintain`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/bulk.test.ts › refuses another credential reading or canceling the job, 403 forbidden`.

### `items/job-signed-in`

When a signed-in app refreshes its access token, the server MUST let the new token read and cancel the jobs an earlier token of the same app and person queued.

**Tests:** `compliance/idempotency-signed-in.test.ts › lets a refreshed token read and cancel the jobs an earlier token queued`.

### `items/job-cancel-terminal`

When `POST /items/bulk-actions/jobs/{id}/cancel` names a job that has ended, the server MUST answer `200` with the job as it ended.

**Tests:** `compliance/bulk.test.ts › cancel on a terminal job answers 200 with its final state unchanged`.

### `items/job-cancel`

When `POST /items/bulk-actions/jobs/{id}/cancel` names a job that has not ended, the server MUST end it `canceled`.

**Tests:** `compliance/bulk-job-holds.test.ts › ends a job that is queued canceled, and the worker passes it by`, `› ends a job the worker has taken and not yet written canceled, and it stays so when the worker goes on`, `› ends a running job canceled, keeps what it wrote, and stays canceled whatever its next chunk would do`, `compliance/bulk-job-restart.test.ts › fails a job whose stored request does not read, ends one that is canceled, and runs the next job`.

### `items/job-cancel-keeps`

When the server cancels a job, the server MUST keep every item the job already wrote.

**Tests:** `compliance/bulk-job-holds.test.ts › ends a running job canceled, keeps what it wrote, and stays canceled whatever its next chunk would do`.

### `items/job-canceled-final`

While a job is `canceled`, the server MUST answer it `canceled`, whatever the work it had in hand when canceled does.

**Tests:** `compliance/bulk-job-holds.test.ts › ends a job the worker has taken and not yet written canceled, and it stays so when the worker goes on`, `› ends a running job canceled, keeps what it wrote, and stays canceled whatever its next chunk would do`.

### `items/job-credential-lost`

If the credential that queued a job stops authenticating, or a purge's credential loses `items.purge`, while the job runs, then the server MUST write nothing more and end the job `failed` with an `error` saying so.

**Tests:** `compliance/bulk-job-holds.test.ts › fails the job, writes nothing more and says the credential no longer authenticates, once the key is revoked`, `› fails a purge, writes nothing more and says the key no longer holds items.purge, once the permission is taken`.

### `items/job-failed-result`

When the server ends a job `failed`, the server MUST answer the `result` the job had gathered, its `ids`, `errors` and counts.

**Tests:** `compliance/bulk-job-holds.test.ts › ends a failed job with the result it had gathered: the ids it changed, the errors it reported and its counts`.

### `items/job-token-expiry`

While the grant behind a signed-in app stands, the server MUST go on running the app's job after the access token that queued it expires.

**Reason:** the app refreshes to a new token while the grant stands.

**Tests:** `compliance/bulk-job-token.test.ts › goes on running after the access token that queued it expires, while the grant stands`.

### `items/job-token-scopes`

While the server runs a job that an app's access token queued, the server MUST judge what the job writes, the digests it proves (`blobs/proof-item`) and what its `errors` name by the scopes of that access token, within the app's grant.

**Reason:** an access token can hold fewer scopes than its app's grant, and its job reaches no more than its own requests could. A refresh that asks for fewer scopes takes none from a token already issued, so it takes none from that token's jobs.

**Tests:** `compliance/app-standing-scopes.test.ts › proves through a job only a file the token that queued it could read`, `› names in a job's errors no blocking edge the token that queued it could not read`, `› refuses what is left of a job once its app's grant is narrowed`, `› goes on running a job a write token queued after a later token of the grant is read only`, `› finishes a job a refresh of its chain to fewer scopes met half done`, `› completes a job a live token queues after a refresh of its chain to fewer scopes`, `› completes a live token's purges, queued before and after a refresh of its chain without items.purge`.

### `items/job-source-hidden`

If the credential's source filter comes to hide a matched item while its job runs, then the server MUST report that item in the job's `errors` as `item_not_found`, naming no type.

**Tests:** `compliance/bulk-job-holds.test.ts › reports a hidden item as item_not_found, naming no type, and goes on (%s lever)`.

### `items/job-type-lost`

If the credential that queued a job loses write on a matched item's type while the job runs, then the server MUST report that item in the job's `errors`, `type_not_permitted` where it may still read the type and `item_not_found` where it may not.

**Tests:** `compliance/bulk-job-holds.test.ts › reports an item of a type it may still read, and no longer write, as type_not_permitted, and goes on`, `› reports an item of a type it may no longer read as item_not_found, naming no type, and goes on`.

### `items/job-item-continues`

When a job reports an item in its `errors`, the server MUST go on to the job's next item.

**Tests:** `compliance/bulk.test.ts › reports a refused item in a job's errors and goes on to the next`.

### `items/job-chunk-fault`

If a fault ends a job's write partway through a chunk of items, then the server MUST report the chunk's unwritten items in the job's `errors` with the fault's own cause.

**Tests:** `compliance/job-chunk-faults.test.ts › reports the chunk's unwritten items in the job's errors with the fault's own cause, and goes on to the next chunk`.

### `items/job-chunk-continues`

When a fault ends a job's write partway through a chunk of items, the server MUST go on to the job's next chunk.

**Tests:** `compliance/job-chunk-faults.test.ts › reports the chunk's unwritten items in the job's errors with the fault's own cause, and goes on to the next chunk`.

### `items/job-selected-version`

When a bulk-action job writes an item, the server MUST hold the write to the version the item had when the job was queued, as the single-item operation holds a write naming that version, and report a refused item in the job's `errors` with the code that operation answers.

**Reason:** a job carries what the person asked for when they queued it, and must not undo an edit made since.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › leaves an item updated after it was selected and reports it with the code its own update answers (update_properties)`, `› leaves an item edited after it was selected and reports it with the code its own tag change answers (update_tags)`, `› leaves an item edited after it was selected and reports it with the code its own purge answers (purge)`, `› leaves an item moved to a third type after it was selected, and reports it with the code its own move answers (type move)`.

### `items/job-selected-state`

If a `transition` job reaches an item that has left the state it was in when the job was queued, then the server MUST leave the item and report it in the job's `errors` with `invalid_transition`.

**Reason:** a change of state writes no new version, and a job queued to bring archived items back must not take an item out of the bin.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › leaves an item moved out of its state after it was selected, and reports it invalid_transition (transition)`.

### `items/job-retried`

If a fault stops a job before it ends, then the server MUST try the job again from its last checkpoint without waiting for another request.

**Reason:** a job left waiting for the next request may wait for good, and holds every job queued behind it.

**Tests:** `compliance/job-chunk-faults.test.ts › tries the write again from the job's checkpoint, unasked, and the job ends completed`, `› waits out its pause before each try, so jobs queued and canceled meanwhile spend none of its tries`, `› reads its jobs again, unasked, once a read fault that outlasted its tries clears`.

### `items/job-fault-persists`

If a job meets a fault on each of a bounded number of tries, then the server MUST end the job `failed` with an `error` naming the fault.

**Tests:** `compliance/job-chunk-faults.test.ts › ends the job failed, with an error and the result it gathered, when the write fails every time it is tried`.

### `items/job-request-unread`

If the stored request of a job that has not ended does not read, then the server MUST end the job `failed` with an `error` saying so.

**Reason:** an upgrade can leave a job queued by an earlier release whose request this one does not read. Left open, it would hold every job queued behind it.

**Tests:** `compliance/bulk-job-restart.test.ts › fails a job whose stored request does not read, ends one that is canceled, and runs the next job`.

### `items/job-resumes`

If the server stops while a job runs, then the server MUST finish the job on its return without writing or announcing an item twice.

**Tests:** `compliance/bulk-job-restart.test.ts › is finished on the server's return without writing or announcing an item twice, killed %s`.

## Tags, metadata and extensions

### `items/tags-set`

The server MUST hold an item's tags as a set, keeping each tag once, in the order it was first written.

**Tests:** `compliance/metadata-routes.test.ts › keeps each tag once, whichever operation writes it`.

### `items/tags-add`

When a key sends tags on `POST /items/{id}/tags`, the server MUST add them to the item's tags.

**Tests:** `correctness/tags.test.ts › adds tags as a set union with POST /items/{id}/tags`, `compliance/metadata-routes.test.ts › adds tags, reads them back, and replaces them wholesale`.

### `items/tags-replace`

When a key sends `PUT /items/{id}/tags`, the server MUST make the tags it names the item's whole tag list.

**Tests:** `compliance/metadata-routes.test.ts › adds tags, reads them back, and replaces them wholesale`, `› replaces tags only when the tags named as read are the item's, in any order, and as the item stands when none are named`.

### `items/tags-replace-answer`

When a key sends `PUT /items/{id}/tags`, the server MUST answer `200` with `tags` as the item's whole tag list.

**Tests:** `compliance/metadata-routes.test.ts › adds tags, reads them back, and replaces them wholesale`, `› keeps each tag once, whichever operation writes it`.

### `items/tags-write-answer`

When `POST /items/{id}/tags` or `DELETE /items/{id}/tags/{tag}` commits, the server MUST answer `200` with `tags` as the item's whole tag list and no other key.

**Tests:** `correctness/tags.test.ts › adds tags as a set union with POST /items/{id}/tags`, `› favorite can be removed via DELETE /items/:id/tags/favorite`, `compliance/metadata-routes.test.ts › adds tags, reads them back, and replaces them wholesale`.

### `items/tags-remove`

When a key sends `DELETE /items/{id}/tags/{tag}`, the server MUST remove that tag and keep the item's other tags.

**Tests:** `correctness/tags.test.ts › favorite can be removed via DELETE /items/:id/tags/favorite`.

### `items/tags-version-stale`

If `POST /items/{id}/tags` or `DELETE /items/{id}/tags/{tag}` names a `version` query parameter other than the item's current version, then the server MUST answer `409 version_conflict` with the item now in `current`, and change no tag.

**Reason:** a tag write leaves the item's version as it is, so without this an agent that read the item could tag it after a change it has not seen.

**Tests:** `compliance/metadata-routes.test.ts › changes tags only when the version named is the item's`.

### `items/tags-version-current`

When `POST /items/{id}/tags` or `DELETE /items/{id}/tags/{tag}` names the item's current version in its `version` query parameter, the server MUST apply the tag write.

**Tests:** `compliance/metadata-routes.test.ts › changes tags only when the version named is the item's`.

### `items/tags-replace-read-stale`

If `PUT /items/{id}/tags` names `read_tags` that are not the same set of tags as the item now holds, then the server MUST answer `409 version_conflict` with the item now in `current`, and change no tag.

**Reason:** a tag write leaves the item's version as it is (`versions/metadata-keeps-version`), so a replace that named a version could not tell that another writer had changed the tags since the reader read them. Naming the tags read lets the server see that, and a change to the item's content alone does not stop the replace, since it does not touch the tags.

**Tests:** `compliance/metadata-routes.test.ts › replaces tags only when the tags named as read are the item's, in any order, and as the item stands when none are named`.

### `items/tags-replace-read-current`

When `PUT /items/{id}/tags` names `read_tags` that are the same set of tags as the item now holds, whatever their order and however often one is named, the server MUST apply the replace.

**Tests:** `compliance/metadata-routes.test.ts › replaces tags only when the tags named as read are the item's, in any order, and as the item stands when none are named`, `› replaces tags on an item whose content changed since the read when the tags did not`.

### `items/tags-replace-read-malformed`

If `PUT /items/{id}/tags` names `read_tags` that is not a list of strings, then the server MUST answer `400 validation_error` naming `read_tags`, and change no tag.

**Tests:** `compliance/metadata-routes.test.ts › refuses a tags replace whose read tags are not a list of strings`.

### `items/tags-read`

The server MUST answer an item's tags in its `metadata` on `GET /items/{id}`, which also names the `item_id`.

**Tests:** `correctness/tags.test.ts › creates an item with tags and returns them correctly`, `compliance/metadata-routes.test.ts › adds tags, reads them back, and replaces them wholesale`.

### `items/tags-not-list`

If a tag write names `tags` that is not a list, then the server MUST answer `400 validation_error`.

**Tests:** `correctness/tags.test.ts › refuses a tags add whose tags are not an array, and answers 404 for an unknown item`, `compliance/metadata-routes.test.ts › refuses a tags body that is not an array`.

### `items/tags-undeclared-key`

If `PUT /items/{id}/tags` or `POST /items/{id}/tags` carries a top-level body key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a misspelled `tags` would otherwise be dropped, and the write answered as the success of a different request.

**Tests:** `compliance/undeclared-body-keys.test.ts › refuses %j as undeclared, naming each key, and writes nothing`.

### `items/metadata-missing`

If a metadata, tag or extension operation names an item that does not exist, then the server MUST answer `404 item_not_found`.

**Tests:** `correctness/tags.test.ts › refuses a tags add whose tags are not an array, and answers 404 for an unknown item`, `compliance/metadata-routes.test.ts › answers 404 for an unknown item on every metadata door`, `compliance/extensions.test.ts › answers 404 for an unknown item and 400 for a malformed id on every door`.

### `items/metadata-write-grant`

If a key that may read an item's type but not write it writes the item's tags or extensions, then the server MUST answer `403 type_not_permitted` with `details.grant` naming the type and the level it lacks (`errors/grant-type`).

**Tests:** `compliance/write-refusal-details.test.ts › names the type, edge type or extension namespace and the level the key lacks`, `compliance/extensions.test.ts › refuses a replace and a delete to a key that may read the item's type and not write it`.

### `items/favorite-tag`

The server MUST hold `favorite` as an ordinary tag, with no field of its own.

**Tests:** `correctness/tags.test.ts › favorite is not a separate metadata field; it lives in tags`, `› favorite persists when added with POST /items/{id}/tags`.

### `items/tag-counts`

When a key sends `GET /tags`, the server MUST answer each tag on an active item of a type that is not hidden (`items/hidden-types`) and that the key may read with the number of such items carrying it, by count descending and then by tag ascending.

**Tests:** `compliance/metadata-routes.test.ts › counts distinct tags across the dataset`, `› keeps each tag once, whichever operation writes it`, `compliance/hidden-types.test.ts › counts only visible items in the tag counts and the overview, and lists no tag only hidden items carry`.

### `items/tag-updated-at`

When a tag operation writes an item's tags, the server MUST move the item's `updated_at`.

**Tests:** `sync/catchup.test.ts › moves when a tag is written, not only when a property is`, `› moves updated_at on every tag operation`.

### `items/extension-updated-at`

When a key writes or deletes an extension namespace on an item and the write commits, the server MUST move the item's `updated_at` and leave its `version` as it stood.

**Reason:** a client that catches up by listing items changed since the latest `updated_at` it holds (`search-and-filters/updated-after`) learns of an extension change only from this move, and the write is announced and moves the time whether or not the data changes, as a tag write does (`items/tag-updated-at`). A refused write leaves `updated_at` as it was.

**Tests:** `sync/catchup.test.ts › moves updated_at and keeps version and last_activity_at on a set and on a delete`, `› leaves updated_at where it was when the write is refused`, `› sees an extension written or deleted after the boundary`.

### `items/extension-last-activity`

When a key writes or deletes an extension namespace on an item, the server MUST leave the item's `last_activity_at` as it stood.

**Reason:** an app's background extension writes must not reorder a list sorted by recent activity, and a tag write moves it (`tables/last-activity`) where an extension write does not.

**Tests:** `sync/catchup.test.ts › moves updated_at and keeps version and last_activity_at on a set and on a delete`.

### `items/tag-announced`

When `POST /items/{id}/tags`, `DELETE /items/{id}/tags/{tag}`, `PUT /items/{id}/tags` or a bulk `update_tags` action commits for an item, the server MUST announce `metadata.changed`, whether or not the item's tags change.

**Reason:** such a write still moves the item's `updated_at` (`items/tag-updated-at`), and a client learns the new time from the frame.

**Tests:** `compliance/events-contract.test.ts › announces metadata.changed on a tag write`, `› announces metadata.changed for each tag write that changes nothing`.

### `items/extension-replace`

When a key sends `PUT /items/{id}/extensions/{namespace}`, the server MUST replace that namespace's data whole and leave every other namespace as it stands.

**Tests:** `compliance/extensions.test.ts › writes extension data to a namespace`, `› overwrites extension on second PUT`, `› writes multiple namespaces independently`, `› replaces and deletes a namespace as it stands when no revision is named`.

### `items/extension-revision`

When the server answers an extension namespace an item holds, the server MUST answer its `revision` as the same text for the same document, on any item, and as other text for another document.

**Tests:** `compliance/extensions.test.ts › answers one revision for a namespace on every read and on the write answer, another once its document changes, and one fixed revision for an absent namespace`.

### `items/extension-revision-absent`

When a key reads an extension namespace an item does not hold, the server MUST answer one `revision` that is the same for every item and every namespace and that it answers for no document.

**Reason:** a client that read a namespace absent names that revision to create the namespace only if no other writer created it first, and needs no value of its own for the case.

**Tests:** `compliance/extensions.test.ts › answers one revision for a namespace on every read and on the write answer, another once its document changes, and one fixed revision for an absent namespace`, `› guards a create with the revision of the absent namespace, refused once another writer created it`.

### `items/extension-read-revision-stale`

If `PUT` or `DELETE /items/{id}/extensions/{namespace}` names a `read_revision` query parameter other than the namespace's revision now, then the server MUST answer `409 version_conflict` with the namespace now, as `namespace`, `document` and `revision`, in `current`, and change no extension.

**Reason:** an extension write leaves the item's version as it is (`versions/metadata-keeps-version`), so only the namespace's own revision tells that another writer changed it since the client read it.

**Tests:** `compliance/extensions.test.ts › refuses a replace naming a revision the namespace has moved on from with 409 version_conflict and the namespace as it stands, changing nothing`, `› guards a create with the revision of the absent namespace, refused once another writer created it`, `› refuses a delete naming a revision the namespace has moved on from, and deletes on the current one`.

### `items/extension-read-revision-current`

When `PUT` or `DELETE /items/{id}/extensions/{namespace}` names a `read_revision` query parameter that is the namespace's revision now, the server MUST apply the write, whatever changed in the item's other namespaces, tags or properties.

**Tests:** `compliance/extensions.test.ts › replaces a namespace whose revision is the one named`, `› guards a create with the revision of the absent namespace, refused once another writer created it`, `› refuses a delete naming a revision the namespace has moved on from, and deletes on the current one`.

### `items/extension-read-revision-malformed`

If `PUT` or `DELETE /items/{id}/extensions/{namespace}` names the `read_revision` query parameter more than once, or names a value in a form the server answers no revision in, then the server MUST answer `400 validation_error` naming `read_revision`, and change no extension.

**Tests:** `compliance/extensions.test.ts › refuses a read revision that is not one Marfa answers with 400 validation_error naming read_revision, changing nothing`.

### `items/extension-limit`

If the data of `PUT /items/{id}/extensions/{namespace}`, written as compact JSON, is longer than 102400 Unicode characters, then the server MUST answer `400 validation_error`.

**Reason:** a client counts the characters of the text it sends, not bytes, so a character outside ASCII counts once.

**Tests:** `compliance/extensions.test.ts › takes extension data of 102400 Unicode characters of compact JSON and refuses one more with 400 validation_error, leaving the namespace as it stood`.

### `items/extension-limit-kept`

If `PUT /items/{id}/extensions/{namespace}` is refused under `items/extension-limit`, then the server MUST leave the namespace's data as it stood.

**Tests:** `compliance/extensions.test.ts › takes extension data of 102400 Unicode characters of compact JSON and refuses one more with 400 validation_error, leaving the namespace as it stood`.

### `items/extensions-limit`

If `PUT /items/{id}/extensions/{namespace}` would make the item's extensions longer than they are and longer than 16777216 bytes, as `GET /items/{id}/extensions` answers them all, then the server MUST answer `400 validation_error` with `limit_bytes` 16777216 in `details`.

**Reason:** an item is answered with every namespace the reader may read, and an item can hold any number of them, so they are bounded together as well as each by `items/extension-limit`.

**Tests:** `compliance/extensions.test.ts › take a write that brings them to 16 MiB, and refuse a byte more with 400 validation_error, leaving them as they stood`.

### `items/extensions-limit-kept`

If `PUT /items/{id}/extensions/{namespace}` is refused under `items/extensions-limit`, then the server MUST leave the item's extensions as they stood.

**Tests:** `compliance/extensions.test.ts › take a write that brings them to 16 MiB, and refuse a byte more with 400 validation_error, leaving them as they stood`.

### `items/extensions-limit-shorter`

While an item's extensions are longer than `items/extensions-limit` allows, the server MUST take a `PUT /items/{id}/extensions/{namespace}` that makes them shorter.

**Reason:** a restore keeps what an archive holds (`items/extensions-limit-restored`), and an app must be able to bring such an item back within the limit a namespace at a time.

**Tests:** `compliance/extensions.test.ts › are all kept by a restore, whatever they come to, and then take a write that shortens them`.

### `items/extensions-limit-restored`

When an item line of an archive carries extensions that come to more than `items/extensions-limit` allows, and none that `items/extension-archive-rules` refuses, the server MUST restore the item with all of them.

**Reason:** an archive is a person's own data, and a restore that refused it would leave them without all of it.

**Tests:** `compliance/extensions.test.ts › are all kept by a restore, whatever they come to, and then take a write that shortens them`.

### `items/extension-answer`

When the server answers a write or delete of an extension namespace, the server MUST answer under `data` every namespace on the item the key may read, each as `namespace`, `document` and `revision`, in order of namespace, and no other.

**Tests:** `compliance/extensions.test.ts › answers a key only the namespaces its extension map reads, on the replace and delete doors as on the reads`, `› answers one revision for a namespace on every read and on the write answer, another once its document changes, and one fixed revision for an absent namespace`.

### `items/extension-read`

When a key reads an item's extensions, the server MUST answer every namespace it may read (`keys-and-oauth/extension-map-only`) under `data` as `namespace`, `document` and `revision` on `GET /items/{id}/extensions`, as a map of documents by namespace in the item's metadata, and `{ namespace, document, revision }` on `GET /items/{id}/extensions/{namespace}`.

**Tests:** `compliance/extensions.test.ts › reads all extensions`, `› reads a specific namespace`, `› extensions persist on the item's metadata read`, `› answers one revision for a namespace on every read and on the write answer, another once its document changes, and one fixed revision for an absent namespace`.

### `items/extension-absent`

When a key reads an extension namespace an item does not hold, the server MUST answer `200` with `document: null`.

**Tests:** `compliance/extensions.test.ts › deletes a namespace, after which its read answers 200 with null data`.

### `items/extension-archive`

When an archive round trip restores an item, the server MUST restore its extensions.

**Tests:** `compliance/export-roundtrip.test.ts › reconstructs items with their ids, tags, and extensions`.

### `items/extension-archive-rules`

If an item line of an archive carries an extension in `core`, `marfa` or `system`, or an extension whose data is over 102400 characters of JSON, then the server MUST answer `POST /restore` with `400 validation_error` naming the item in `details.item_id` and the namespace in `details.namespace`, and restore nothing.

**Reason:** a restore holds each extension to the rules a write holds it to (`PUT /items/{id}/extensions/{namespace}`), so an archive is not a way to put in a namespace what no write could.

**Tests:** `compliance/restore-says.test.ts › names an archived item whose extension sits in a reserved namespace or is over 100 KB, and restores nothing of the archive`.

### `items/extension-announced`

When a key writes or deletes an extension namespace, the server MUST announce `metadata.changed`.

**Tests:** `compliance/events-contract.test.ts › announces metadata.changed on an extension write under any namespace`.

## The folder operations

A folder's settings are a `system.folder` item, written only through `/folders`. What a folder does with them is in the `folder-` chapters.

### `items/folder-create`

When a key sends `POST /folders` with a `title` and settings, the server MUST answer `201` with an `item` of type `system.folder` at `version` 1, `active`, whose properties are the settings as sent.

**Tests:** `compliance/folders.test.ts › creates a folder as a system.folder, read back through the item doors`.

### `items/folder-announced`

When a key creates, changes or revokes a folder, the server MUST announce `item.created`, `item.updated` or `item.state_changed` for it.

**Tests:** `compliance/folders.test.ts › publishes a folder's create, change and revoke as item events`.

### `items/folder-settings`

The server MUST take as a folder's settings `title`, `query` with `types`, `tier`, `state`, `filter` and `beneath`, `defaults` with `type`, `tier`, `properties`, `tags` and `edges`, `include`, `ignore`, `first_placement`, `removal_threshold` with `files`, `fraction` and `ceiling`, `addition_threshold` with `files` and `fraction`, `outside_query` and `full_pass_interval_seconds`, and no other key.

**Tests:** `compliance/folders.test.ts › creates a folder as a system.folder, read back through the item doors`, `› refuses a malformed setting %j with %s naming %s, on a create and on a change`.

### `items/folder-query-tier`

When `POST /folders` or `PATCH /folders/{id}` names `query.tier` as `library`, `feed` or `all`, the server MUST store that tier in the folder's query.

**Tests:** `compliance/folders.test.ts › accepts query tier %s through both folder writes`.

### `items/folder-read`

The server MUST answer a folder through `GET /items/{id}` and a listing naming `system.folder` to a key with read on `system.folder`.

**Tests:** `compliance/folders.test.ts › creates a folder as a system.folder, read back through the item doors`, `› reads a folder through the item doors only with read on system.folder`.

### `items/folder-read-hidden`

If a key without read on `system.folder` sends `GET /items/{id}` for a folder, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/folders.test.ts › reads a folder through the item doors only with read on system.folder`.

### `items/folder-grant`

If a key whose type map does not grant write on `system.folder` creates, changes or revokes a folder, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/folders.test.ts › admits a key minted with write on system.folder alone, and refuses one whose map does not grant it`.

### `items/folder-change`

When `PATCH /folders/{id}` names the `version` the folder holds and one or more settings, the server MUST replace each setting named whole and advance the version.

**Tests:** `compliance/folders.test.ts › changes a folder at its version, merges a stale change to another setting, and refuses one to the same, and refuses a conflict parameter as undeclared`.

### `items/folder-change-omitted`

When `PATCH /folders/{id}` accepts a settings change, the server MUST preserve each omitted setting the current `system.folder` type declares.

**Tests:** `compliance/folders.test.ts › changes a folder at its version, merges a stale change to another setting, and refuses one to the same, and refuses a conflict parameter as undeclared`.

### `items/folder-change-filter-kept`

When a change leaves a folder's `query.filter` as it was, the server MUST take the change whether or not `items/folder-setting-invalid` would refuse that filter now.

**Reason:** a release can refuse a filter that an earlier one saved, and a person can still rename the folder that holds it.

**Tests:** `compliance/stored-filter-refused.test.ts › changes a view and a folder that keep a stored filter it refuses, and refuses that filter when it is sent`, `compliance/stored-filter-refused.test.ts › rewrites every setting a type move names beside a stored filter it refuses, and leaves that filter`.

### `items/folder-change-stale`

When `PATCH /folders/{id}` names a version the folder no longer holds and changes only settings nobody changed since, the server MUST apply it.

**Tests:** `compliance/folders.test.ts › changes a folder at its version, merges a stale change to another setting, and refuses one to the same, and refuses a conflict parameter as undeclared`.

### `items/folder-change-conflict`

If `PATCH /folders/{id}` names a version the folder no longer holds and changes a setting changed since, then the server MUST answer `409 version_conflict` with `conflicting_fields` naming each such setting.

**Tests:** `compliance/folders.test.ts › changes a folder at its version, merges a stale change to another setting, and refuses one to the same, and refuses a conflict parameter as undeclared`.

### `items/folder-change-refused`

If `PATCH /folders/{id}` names no `version`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/folders.test.ts › refuses a change naming no version or no setting, and one to an id that is not a folder`.

### `items/folder-change-empty`

If `PATCH /folders/{id}` names no setting, or names a `conflict` parameter, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/folders.test.ts › refuses a change naming no version or no setting, and one to an id that is not a folder`, `› changes a folder at its version, merges a stale change to another setting, and refuses one to the same, and refuses a conflict parameter as undeclared`.

### `items/folder-not-found`

If `PATCH /folders/{id}` or `POST /folders/{id}/revoke` names an id that holds no `system.folder`, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/folders.test.ts › refuses a change naming no version or no setting, and one to an id that is not a folder`.

### `items/folder-revoke`

When `POST /folders/{id}/revoke` names an active folder, the server MUST move it to `revoked` with its `revoked_at` set.

**Tests:** `compliance/folders.test.ts › revokes a folder once, and a revoked folder does not change`.

### `items/folder-revoked`

If a change or a revoke names a revoked folder, then the server MUST answer `400 invalid_transition`.

**Tests:** `compliance/folders.test.ts › revokes a folder once, and a revoked folder does not change`.

### `items/folder-setting-checked`

If a folder setting is malformed, other than by a key it does not declare, then the server MUST answer `400`, naming the setting in `details.errors[0].path`, before it writes anything.

**Tests:** `compliance/folders.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`, `› caps defaults.edges at 100 edge types and 100 to items for each`.

### `items/folder-setting-unknown-type`

If `query.types`, `defaults.type` or a `first_placement` key names a well-formed type identifier nothing registered, then the server MUST answer `400 unknown_type`.

**Tests:** `compliance/folders.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`.

### `items/folder-setting-invalid`

If a folder setting names a malformed or hidden type identifier (`items/hidden-types`), a `filter` the listing grammar refuses, a `query.beneath` that is neither an item id nor the path of a file inside the folder (`items/folder-query-beneath-file`), an ID an edge points to that is not an item id, an edge type in `defaults.edges` nothing registered or `in-folder`, more than 100 edge types or 100 to items for one, an empty or non-string `include` or `ignore` pattern, a `first_placement` directory that is absolute or drive-absolute or carries a backslash or NUL, a `removal_threshold` or `addition_threshold` with `files` other than a whole number from 0 to 9007199254740991 or a `fraction` outside 0 to 1, a `removal_threshold.ceiling` other than a whole number from 0 to 9007199254740991, a `full_pass_interval_seconds` that is not a whole number from 60 to 86400, a `query.state` other than `active` or `archived`, or a `query.tier` other than `library`, `feed` or `all`, or an `outside_query` other than `send` or `hold`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/folders.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`, `› caps defaults.edges at 100 edge types and 100 to items for each`.

### `items/folder-setting-undeclared`

If a request to `POST /folders` or `PATCH /folders/{id}` carries a key that its body or one of its settings does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields` by its path from the body, such as `owner`, `search` or `query.tags`.

**Reason:** a setting key that was dropped would leave the folder selecting and placing files by a rule its author did not write.

**Tests:** `compliance/folders.test.ts › refuses a key a folder setting does not declare, naming its path from the body, on a create and on a change`, `› refuses search as an unknown folder setting`.

### `items/folder-setting-followable`

If a `first_placement` directory holds a `..` name, wherever it climbs back, or a folder's `query.filter` holds a `backref` condition or a relative date (`search-and-filters/relative-form`), then the server MUST answer `400 validation_error`, naming the setting in `details.errors[0].path`, before it writes anything.

**Reason:** a device treats a placement with a `..` name as outside the folder and writes no file there (`folder-files/placement-outside`), and a folder on disk cannot follow a `backref` condition (`folder-setup/search-refuse-unsupported`), so a folder made with either would be stuck on every device. With a relative date, files would leave the disk by time passing alone, and two computers in two time zones would hold different files.

**Tests:** `compliance/folders.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`, `› takes the settings a device can follow, on a create and on a change`.

### `items/folder-setting-default-type`

If the settings a `POST /folders` or `PATCH /folders/{id}` would leave hold a `defaults.type` that the types in `query.types` do not hold, then the server MUST answer `400 validation_error`, naming `/defaults/type` in `details.errors[0].path`, before it writes anything.

**Reason:** a file made at that type would fall outside the query of its own folder, and a device refuses to follow such a folder. A query naming no type, or `*`, holds every type but the hidden ones, and a change is judged on the complete settings it leaves, not on the settings it names.

**Tests:** `compliance/folders.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`, `› refuses a change that leaves a default type outside the query, whichever setting it changes`.

### `items/folder-setting-default-tier`

If the settings a `POST /folders` or `PATCH /folders/{id}` would leave hold a `defaults.tier` that `query.tier` does not hold, then the server MUST answer `400 validation_error`, naming `/defaults/tier` in `details.errors[0].path`, before it writes anything.

**Reason:** a file made at that tier would fall outside the query of its own folder, and a device refuses to follow such a folder (`device/folder-write-defaults`). A query naming no tier holds `library`, and one naming `all` holds both.

**Tests:** `compliance/folders.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`, `› takes a default tier the query holds, and the feed beside a query of both tiers`.

### `items/folder-setting-pattern`

If an `include` or `ignore` line is not a gitignore pattern a device reads, such as one that opens a `{` alternation it never closes or holds a character range written backwards, then the server MUST answer `400 validation_error`, naming `/include` or `/ignore` in `details.errors[0].path`, before it writes anything.

**Reason:** a device refuses to follow a folder whose list it cannot read, so a folder made with such a line would be stuck on every device.

**Tests:** `compliance/folders.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`.

### `items/folder-setting-pattern-text`

If the `include` and `ignore` lines of the settings a `POST /folders` or `PATCH /folders/{id}` would leave hold more than 6144 characters together, then the server MUST answer `400 validation_error`, naming `/include` or `/ignore` in `details.errors[0].path`, before it writes anything.

**Reason:** a device compiles both lists each time it starts, and a bound on their text keeps that work small on the smallest machine that follows a folder. A change is judged on the complete lists it leaves, not on the list it names.

**Tests:** `compliance/folders.test.ts › refuses include and ignore lines that hold more than 6144 characters together, on a create and on a change`.

### `items/folder-setting-pattern-size`

If an `include` or an `ignore` list compiles to more than 1 MiB for a device to match with, then the server MUST answer `400 validation_error`, naming `/include` or `/ignore` in `details.errors[0].path`, before it writes anything.

**Reason:** a few hundred lines of wildcards can need far more memory and time to compile than their text suggests, and a folder whose list a device cannot afford to compile would be stuck on every device. The server judges the lists before it queues the write, so a slow or refused list holds up no other write.

**Tests:** `compliance/folders.test.ts › refuses a list that compiles past the bound with its list named, on a create and on a change`.

### `items/folder-query-beneath-file`

When `POST /folders` or `PATCH /folders/{id}` names `query.beneath` as the path of a file inside the folder, relative to its root, with `/` between names, no empty, `.` or `..` name, no control character and no first name `.marfa`, ending in a file name with an extension, the server MUST store the path as sent.

**Reason:** a folder can hold what lies beneath a project whose file it holds before that file has an item: the device sends the file and then replaces the path with the item's id (`folder-setup/beneath-file-one-pass`). Whether the folder's lists and types take the file is for the device, which has the file. A `beneath` that is neither an item id nor such a path is refused (`items/folder-setting-invalid`).

**Tests:** `compliance/folders.test.ts › takes the path of a file in query.beneath and reads it back`, `› refuses a malformed setting %j with %s naming %s, on a create and on a change`.

### `items/folder-query-every-type`

When `POST /folders` or `PATCH /folders/{id}` names `*` in `query.types`, the server MUST store the query as sent.

**Reason:** `*` is every type but the hidden ones (`folder-setup/search-default-types`), which a device follows, though a view's `query.types` lists no `*`.

**Tests:** `compliance/folders.test.ts › takes the star in a folder's query types and reads it back`.

## Links and tombstones

A type that names a `link_field` (`types/link-field`) makes that field each item's link: a value one item of the type holds.

### `items/link-taken`

If a write would give an item a non-empty value in its type's `link_field` that another item of the type holds, in any state, then the server MUST refuse it `409 link_taken` with `details.field`, `details.value` and, only where the credential may read the item that holds the link, `details.existing_id` naming it.

**Reason:** a link is one item's within its type, so the refusal says that the value is taken. A connector's key can write a type and read only its own items of it (`plugins/reach-target-other-source`), and learns nothing else of the item that holds the link.

**Tests:** `compliance/links.test.ts › refuses a second item a link another holds, on a create and a natural-key upsert`, `› holds a trashed item's link against every other item`, `compliance/connector-reach.test.ts › refuses it a link an item it cannot read holds, on every door that writes one, without naming that item`.

### `items/link-every-write`

The server MUST hold every write to an item's link to `items/link-taken`, on `POST /items` and its natural-key upsert, `PATCH /items/{id}` under `merge` or `replace` at any version, a move into the type, each `POST /items/bulk` entry and each item a bulk `update_properties` writes.

**Tests:** `compliance/links.test.ts › refuses a link on an update, in either mode and at a stale version`, `› holds a retype to the type's links and frees the link an item takes away`, `› holds a retype from a type naming no link, and frees the link of an item retyped into one`, `› refuses a bulk entry a link another item holds, on both halves`, `› reports a link another item holds per item of a bulk update_properties`.

### `items/link-empty`

The server MUST NOT hold an empty string, or no value, as a link.

**Tests:** `compliance/links.test.ts › refuses a second item a link another holds, on a create and a natural-key upsert`.

### `items/link-freed`

When an item's link is cleared or changed, or the item moves out of the type, the server MUST free the old value for another item of the type.

**Tests:** `compliance/links.test.ts › frees a link its item clears or changes`, `› holds a retype to the type's links and frees the link an item takes away`.

### `items/link-keep-both`

When the server writes a keep-both copy of an item (`versions/copy-written`), the server MUST give the copy neither the item's natural key nor its link.

**Tests:** `compliance/links.test.ts › leaves the link off a keep-both copy of an item`.

### `items/link-keep-both-required`

If a write under `?conflict=auto` would resolve into a keep-both copy of an item whose type requires its `link_field`, then the server MUST answer `409 version_conflict`.

**Tests:** `compliance/links.test.ts › does not resolve into a copy where the type requires its link`.

### `items/link-keep-both-collision`

If a stale write under `?conflict=auto` changes or clears its type's `link_field` from the value at the version it names, another writer has since given that field a different value from both, and the field resolves under `keep_both_copies`, then the server MUST answer `409 version_conflict` and write neither the change nor a copy. "Value" here includes no value, for a link the other writer cleared.

**Reason:** a keep-both copy holds no link (`items/link-keep-both`), so a resolution would lose the link the writer sent and answer that it was kept. Refused, the writer still has it and can decide.

**Tests:** `compliance/links.test.ts › refuses a stale write whose link collides where the type keeps both links, and changes nothing`, `› resolves a stale write that sets the link another writer set, or repeats the link it read, where the type keeps both links`, `device/link-conflict-live.test.ts › lands a queued edit's other fields where both writers set the same link`, `› keeps a queued edit of a link another writer changed, until a person withdraws it or sets the link again on the item as it now stands`.

### `items/conflicted-copy-references`

When the server writes a keep-both copy of an item (`versions/copy-written`), the server MUST have written, by the time it answers the write, a `references` edge from the copy to each item that a link (`items/conflicted-copy-link-names`) or an embed (`items/conflicted-copy-embed-names`) in the copy's body names, once each, where the writer may write that edge.

**Reason:** a device writes the edges of a body it sends to the item, and takes them out of the queue when the write lands in a copy (`device/body-edge-followed-copy`), so nothing else links the copy to what its body names.

**Tests:** `compliance/conflicted-copy-references.test.ts › links a conflicted copy to each item its body names, once each, by title, id, alias or heading`, `› links a conflicted copy to each file its body embeds, by name or path, and to no note`, `› does not link a conflicted copy to an item in the bin, or to one its writer may not read`.

### `items/conflicted-copy-link-names`

When the server reads a link in the body of a keep-both copy, the server MUST read `[[name]]`, `[[name|shown]]` and `[[name#part]]` as naming only the item whose ID is `name`, outside the bin, that the writer may read, or, where `name` is not an ID, the one item that answers to `name` (`items/conflicted-copy-name-answers`), and as naming no item where the link is in code or a comment, or has no `name`, where more than one item answers to `name`, where `name` is the ID of the item the copy was written from or of the copy, or a name either answers to, or where the whole text between the brackets, holding a `#` or a `|`, is a name that another item, more than one, or the item the copy was written from answers to.

**Reason:** a device reads the same body on the item it is written to by the same rules (`device/body-link`, `device/body-link-forms`, `device/body-link-text` and `device/body-link-self`), so the copy gets the edges the device would have queued.

**Tests:** `compliance/conflicted-copy-references.test.ts › links a conflicted copy to each item its body names, once each, by title, id, alias or heading`, `› does not link a conflicted copy to a link in code or a comment, a heading alone, or a title no item holds`, `› does not link a conflicted copy to a title more than one item holds, whole or before its heading`, `› does not link a conflicted copy to its original, by id or by the title they share`, `› does not link a conflicted copy by a title it holds that has a heading or an alias mark`, `› links a conflicted copy by id to an item of a hidden type, which no title names`, `› does not link a conflicted copy to an item in the bin, or to one its writer may not read`.

### `items/conflicted-copy-name-answers`

When the server looks up a name for a link in the body of a keep-both copy, the server MUST count as answering to it, ignoring case and Unicode form, each item outside the bin that holds it as a title and that the writer may list, outside the hidden types (`items/hidden-types`), and each item outside the bin that the writer may read and that an `in-folder` edge the writer may read places at a path whose whole text or file name, with or without its extension, is that name.

**Reason:** a device resolves a link against each placed file's path and name as well as against titles, so `[[Projects/Plan]]`, which Obsidian writes where two titles collide, names one file, and a title that a placed file's name also answers is ambiguous.

**Tests:** `compliance/conflicted-copy-references.test.ts › links a conflicted copy by the path or file name of a placed file, with or without its extension`, `› does not link a conflicted copy to a title a placed file's name also answers, or to a name two placed files answer`, `› reads a placed name as the placement stands, through a move, the bin, a restore and its removal`, `› reads no placed name for a writer that may not read in-folder edges`.

### `items/conflicted-copy-referenced-first`

If an item that the original of a keep-both copy has a `references` edge to answers to a name in a body, by its ID, its title or a path it is placed at, then the server MUST read a link of that name among the items the original references alone.

**Reason:** a device reads a link among the items its item already references before it asks about any other (`device/body-link-by-title`), so a link it made stays the same item's when another item takes the name.

**Tests:** `compliance/conflicted-copy-references.test.ts › reads a link among the items its original references before any other`.

### `items/conflicted-copy-embed-names`

When the server reads an `![[name]]` or `![](path)` embed in the body of a keep-both copy, the server MUST read it as naming only the one file item with bytes, outside the bin, that the writer may read and that holds the embed's file name as its title or is placed at a file of that name, ignoring case and Unicode form, and as naming no item where more than one does, or where the embed is of a `.md`, `.markdown` or `.txt` file, a web address or a Markdown path holding a space.

**Reason:** a device makes a `references` edge of an embed of a file (`device/body-embed`) and reads an embed of a note as text (`device/body-embed-note`). The server ends and reads a path as a device does (`device/destination-end`, `device/embed-path-markdown-escape`).

**Tests:** `compliance/conflicted-copy-references.test.ts › links a conflicted copy to each file its body embeds, by name or path, and to no note`.

### `items/conflicted-copy-embed-path`

If the path of an `![](path)`, `![[./path]]` or `![[../path]]` embed in the body of a keep-both copy, read from the folder of a path the original is placed at, is the path a file is placed at, then the server MUST read the embed among the files placed there alone.

**Reason:** a device reads such a path from where the document is, so two files of one name in different folders each have an embed that names them.

**Tests:** `compliance/conflicted-copy-references.test.ts › links a conflicted copy to each file its body embeds, by name or path, and to no note`.

### `items/conflicted-copy-embed-own-files`

If a file attached to the original of a keep-both copy, or else a file the original references, answers to an embed in the copy's body, then the server MUST read the embed among those files alone.

**Reason:** a device reads an embed against its item's attachments first, then the files it references (`device/embed-attached-first`).

**Tests:** `compliance/conflicted-copy-references.test.ts › links a conflicted copy to each file its body embeds, by name or path, and to no note`, `› gives a conflicted copy no references edge to a file its body no longer embeds`.

### `items/tombstone`

When the server purges an item through `POST /items/{id}/purge` or a bulk `purge`, the server MUST record under its type a tombstone of its link and of its natural key, each it held, with `purged_at` and `settled_at` both the purge time.

**Reason:** a connector must hold a purge against a vendor that still has the item, for as long as the vendor keeps it.

**Tests:** `compliance/links.test.ts › leaves a tombstone for a purged item's link and natural key`, `› leaves tombstones from the bulk purge action`.

### `items/tombstone-trash-purge`

When the `trash-purge` housekeeping job purges an item, the server MUST record its tombstones as `items/tombstone` states.

**Tests:** `compliance/tombstone-housekeeping.test.ts › is recorded, for the link and the natural key, when the trash-purge job purges an item`.

### `items/tombstone-kept`

The server MUST NOT remove a tombstone in a housekeeping job.

**Reason:** a vendor can keep a purged item for as long as it likes, and each tombstone is one small record.

**Tests:** `compliance/tombstone-housekeeping.test.ts › is not removed by any housekeeping job, however far the clock moves`.

### `items/tombstone-own-type`

The server MUST answer and move a tombstone only under the type it was recorded under.

**Tests:** `compliance/links.test.ts › keeps each tombstone to its type, read and moved`.

### `items/tombstone-cleared`

When an item comes to hold a link a tombstone records in its type, or a natural key a tombstone records in any type, the server MUST remove that tombstone.

**Tests:** `compliance/links.test.ts › removes a tombstone when an item holds its key again`, `› removes a natural key's tombstone when an update gives an item the key`.

### `items/tombstone-link-change`

When a type changes or withdraws its `link_field` (`types/link-gained` and `types/link-withdrawn`), the server MUST drop its link tombstones.

**Tests:** `compliance/links.test.ts › forgets the old link's tombstones when a type changes its link`.

### `items/tombstone-link-kept`

When a type changes and keeps its `link_field`, the server MUST keep its link tombstones.

**Tests:** `compliance/links.test.ts › keeps the link's tombstones through a type change that keeps the link`.

### `items/tombstone-type-registered`

When a type is registered, the server MUST hold no tombstone under its identifier.

**Tests:** `compliance/links.test.ts › starts a type deleted and registered again with none of its tombstones`, `› starts a type registered again with no tombstones, even those its orphaned items left`.

### `items/tombstone-settle`

When a key sends `POST /items/tombstones` naming a `type`, either `links` or `source` with `source_ids`, and a `settled_at`, the server MUST move each named tombstone's `settled_at` to that time where it is later, and keep it otherwise.

**Reason:** a connector whose own carrying of a purge changed the vendor's copy, closing an issue it cannot delete, moves the time to that change, so its own close does not bring the item back.

**Tests:** `compliance/links.test.ts › moves settled_at later, never earlier`.

### `items/tombstone-settle-answer`

When the server answers `POST /items/tombstones`, the server MUST answer under `data` each named tombstone as it then stands, in the order named, in UTC, leaving out a key with none.

**Tests:** `compliance/links.test.ts › answers tombstones in the order named`, `› moves settled_at later, never earlier`.

### `items/tombstone-settle-grant`

If a key that may not write the `type` sends `POST /items/tombstones`, other than as `plugins/reach-tombstones-own` lets it, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/links.test.ts › refuses to move a tombstone to a key that may only read the type`, `compliance/connector-reach.test.ts › settles the tombstones of its own purged items of the mapped type by source and natural key, and none by link or under another source`, `› looks up the tombstones of its own purged items of the former target type while a rewrite is open, never another source's, and settles none`.

### `items/tombstone-settle-source`

If `POST /items/tombstones` names a `source` that is neither the key's own nor one it claims, then the server MUST answer `403 forbidden` with `details.source` naming it.

**Reason:** an import source is neither, so a writer that may land items under one may not move their tombstones.

**Tests:** `compliance/links.test.ts › refuses to move a natural key's tombstone under a source the key does not claim`, `compliance/import-sources.test.ts › refuses to move a natural key or settle a tombstone under an import source, which no credential owns`.

### `items/tombstone-settle-refused`

If `POST /items/tombstones` names no `type` or no `settled_at`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/links.test.ts › refuses a malformed tombstone request`.

### `items/tombstone-settle-invalid`

If `POST /items/tombstones` names both `links` and `source` or neither, `source` without `source_ids`, an empty `source`, more than 500 values, `links` for a type with no `link_field`, a `settled_at` that is not a timestamp, or a key it does not declare, `ids` among them, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/links.test.ts › refuses a malformed tombstone request`.

### `items/tombstone-settle-unknown-type`

If `POST /items/tombstones` names a `type` nothing registered, then the server MUST answer `400 unknown_type`.

**Tests:** `compliance/links.test.ts › refuses a malformed tombstone request`.

## Odd input

### `items/json-depth`

If the body of a `POST`, `PUT` or `PATCH` request that carries a credential its operation accepts, or is sent to an operation that requires none, other than a body sent to `POST /blobs`, `POST /restore`, `PUT /profile/avatar` or an inbound endpoint, nests more than 64 levels, counting each array or object inside another and no bracket inside a string, whatever its `Content-Type` states, then the server MUST answer `400 validation_error`.

**Reason:** SQLite's JSON functions stop at 1,000 levels, so a deeper body would fail inside the database as `500`.

**Tests:** `compliance/odd-input.test.ts › accepts 64 levels and refuses deeper item, extension and bulk bodies`, `compliance/well-formed-text.test.ts › is refused when it nests too deep, from a key or on a door that takes none`.

### `items/json-text-well-formed`

If the body of a `POST`, `PUT` or `PATCH` request that carries a credential its operation accepts, or is sent to an operation that requires none, other than a body sent to `POST /blobs`, `POST /restore`, `PUT /profile/avatar` or an inbound endpoint, is JSON that holds a string or an object key with a surrogate escape that has no partner, whatever its `Content-Type` states, then the server MUST answer `400 validation_error` with `details.errors[].path` naming one of them by its JSON pointer.

**Reason:** RFC 8259 section 8.2 lets a JSON string carry a surrogate code unit with no partner, which no UTF-8 text can carry. The server holds only text that UTF-8 can represent, so every client can decode what it holds.

**Tests:** `compliance/well-formed-text.test.ts › refuses $name, naming where, and takes a surrogate pair there`, `› writes nothing when it refuses a create`, `› refuses a lone low surrogate and a reversed pair, in either letter case of the escape`, `› refuses it on every published operation that takes a JSON body, from a key the instance holds`, `› is refused for a surrogate escape with no partner, from a key or on a door that takes none`, `device/well-formed-text-live.test.ts › refuses a surrogate escape with no partner and leaves a device able to hydrate and catch up over the item that is`.

### `items/json-text-pointer`

When the server names a surrogate escape with no partner in a refusal, the server MUST write its JSON pointer with `~0` for each `~` and `~1` for each `/`, as RFC 6901 does.

**Tests:** `compliance/well-formed-text.test.ts › escapes a slash and a tilde in the pointer it names`.

### `items/json-text-pointer-key`

When the server names a surrogate escape with no partner in a refusal and the pointer passes through an object key that holds a lone surrogate, the server MUST write U+FFFD in the pointer in place of each lone surrogate.

**Reason:** the pointer is itself text in the answer, so it follows the same rule.

**Tests:** `compliance/well-formed-text.test.ts › writes U+FFFD in the pointer for each lone surrogate in a key`, `› refuses $name, naming where, and takes a surrogate pair there`.

### `items/json-text-after-depth`

If a request body nests more than 64 levels and holds a surrogate escape with no partner, then the server MUST answer as `items/json-depth` says.

**Tests:** `compliance/well-formed-text.test.ts › names the nesting before the text when a body is both too deep and not well-formed`.

### `items/search-nul`

If a `GET /search` query contains a NUL character, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/odd-input.test.ts › refuses a search query holding a NUL, and answers one without`.

## Owner trash management

### `items/owner-trash-summary`

When a caller holding `items.purge` calls `GET /trash`, the server MUST return a page of summaries containing `id`, `type`, `version`, `name`, `source`, `created_at`, `web_url`, `app_url`, `trashed_at`, `trashed_by` and `eligible_for_deletion_at`, with `retention_days` beside the page.

**Tests:** `compliance/owner-trash.test.ts › lists a trashed item as a summary with its fields and retention_days beside the page`, `compliance/item-summaries.test.ts › names a part after a host only for a credential that reads the host's type, in the summaries, the bin and a q match`.

### `items/owner-trash-selection`

When a caller holding `items.purge` calls `GET /trash`, the server MUST list only items in the bin.

**Tests:** `compliance/owner-trash.test.ts › lists only the items in the bin`.

### `items/owner-trash-source-filter`

If the instance's source filter does not admit an item, then the server MUST NOT list it on `GET /trash`.

**Tests:** `compliance/owner-trash.test.ts › leaves out of the bin the items whose source the instance's source filter does not admit`.

### `items/owner-trash-type`

When `GET /trash` names `type`, the server MUST list only items whose type is exactly that identifier.

**Tests:** `compliance/owner-trash.test.ts › lists the items of the type it names and no other, matching the identifier exactly`.

### `items/owner-trash-ids`

When `GET /trash` names `ids`, a comma-separated list of item IDs, the server MUST list, of the items it lists without `ids`, only the ones the list names.

**Reason:** an app that draws the bin from its own copy asks for the deletion dates of the rows on screen without reading the whole bin.

**Tests:** `compliance/owner-trash.test.ts › lists the items ids names and no other, each once and with its eligible_for_deletion_at`, `› narrows by ids together with type and q`, `› pages more named items than the limit, newest created first`.

### `items/owner-trash-ids-left-out`

If `ids` on `GET /trash` names an ID that `GET /trash` does not list without `ids`, then the server MUST answer `200` with a page that does not mention that ID.

**Reason:** a caller that names an item it may not write learns nothing about it, not even whether the ID is an item's.

**Tests:** `compliance/owner-trash.test.ts › leaves an ID it does not list out with no error, whether unknown, active, hidden by the source filter or of a type the key may not write`.

### `items/owner-trash-ids-bounds`

If `GET /trash` carries `ids` more than once, or names in it no ID or more than 50 distinct IDs, then the server MUST answer `400 validation_error` naming `ids`.

**Reason:** 50 is the most values an `in` condition takes (`search-and-filters/filter-in-values`), so a client splits its rows by one number. A blank entry, as a trailing comma leaves, and a repeat name nothing new, so neither counts.

**Tests:** `compliance/owner-trash.test.ts › takes 50 distinct IDs and refuses 51, none or a second ids, naming ids`.

### `items/owner-trash-ids-malformed`

If `ids` on `GET /trash` names an entry that is not an item ID, then the server MUST answer `400 validation_error` naming `ids`.

**Tests:** `compliance/owner-trash.test.ts › refuses an entry of ids that is not an item ID, naming ids`.

### `items/owner-trash-ids-cursor`

If `GET /trash` sends a `cursor` that a page issued under a different set of `ids`, then the server MUST answer `400 validation_error` naming `cursor`.

**Tests:** `compliance/owner-trash.test.ts › refuses a cursor issued under other ids or none, and continues one whose ids come in another order`.

### `items/owner-trash-search`

When `GET /trash` names `q`, the server MUST list only items whose name contains `q`, trimmed, without regard to case.

**Tests:** `compliance/owner-trash.test.ts › matches q as a case-insensitive substring of the name alone, with the query trimmed`, `compliance/item-summaries.test.ts › names a part after a host only for a credential that reads the host's type, in the summaries, the bin and a q match`.

### `items/owner-trash-search-page`

When `GET /trash` names `q` and `limit`, the server MUST fill the page with matching items for as long as that many remain.

**Reason:** a bin of many items must not hide a match behind newer items that do not match.

**Tests:** `compliance/owner-trash.test.ts › applies q before the page, so a match behind newer items still fills the page`.

### `items/owner-trash-order`

When `GET /trash` lists items, the server MUST list them newest `created_at` first, and by descending ID among items created at the same time.

**Tests:** `compliance/owner-trash.test.ts › lists the bin newest created first, with the id as the tie-break, whatever order the items went there`.

### `items/owner-trash-q-limit`

If `q` on `GET /trash` or `GET /items/summaries` is longer than 500 Unicode characters, then the server MUST answer `400 validation_error` naming `q`.

**Tests:** `compliance/owner-trash.test.ts › takes a q of 500 characters on GET %s and refuses one of 501, naming q`.

### `items/owner-trash-limit-default`

When `GET /trash` names no `limit`, the server MUST answer the page that a `limit` of 25 answers.

**Tests:** `compliance/page-limits.test.ts › $door answers its default page where it names no limit`.

### `items/owner-trash-limit-bounds`

If `GET /trash` names a `limit` that is not a whole number of 1 to 200, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`, `› $door takes its largest page and refuses a limit past it or a fraction`.

### `items/owner-trash-cursor`

If `GET /trash` names a `cursor` it did not issue, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/owner-trash.test.ts › refuses a cursor the bin did not issue with 400 validation_error`.

### `items/owner-trash-actions`

When the private local command sends `DELETE /items/{id}`, `POST /items/{id}/restore` or `POST /items/{id}/purge` with the item's current `version`, the server MUST answer `200` with the item's summary: `id`, `type`, `version`, `name`, `source`, `created_at`, `web_url` and `app_url`.

**Reason:** the private local command holds no type map, so it is told an item's name and nothing of its content (`items/local-authority-content`).

**Tests:** `compliance/owner-trash.test.ts › answers a move to the bin, a restore and a purge with the item's summary`, `compliance/local-authority-content.test.ts › admits trash, restore and purge of one item through the private socket and answers its summary alone, where the socket still cannot read it`.

### `items/owner-trash-version-required`

If the private local command sends `DELETE /items/{id}`, `POST /items/{id}/restore` or `POST /items/{id}/purge` without a `version`, then the server MUST answer `400 missing_required_field` naming `version` and leave the item.

**Reason:** the local command chooses an item by the name a summary shows, so the `version` it read is what makes sure it acts on the item it named.

**Tests:** `compliance/local-authority-content.test.ts › refuses trash, restore and purge through the private socket that name no version, and changes nothing`.

### `items/owner-trash-move`

When the private local command moves an item to the bin, the server MUST also move every item `items/trash-cascade` takes with it.

**Tests:** `compliance/owner-trash.test.ts › moves an item to the bin with the children it takes, and leaves a key unable to read either`.

### `items/owner-trash-restore`

When the private local command restores an item from the bin, the server MUST also restore every item that went to the bin with it (`items/restore-cascade`).

**Tests:** `compliance/owner-trash.test.ts › restores an item with the children that went to the bin with it`.

### `items/owner-trash-purge`

When the private local command purges an item in the bin, the server MUST delete it for good.

**Tests:** `compliance/owner-trash.test.ts › purges an item in the bin for good, and refuses to purge one that is not in the bin`.

### `items/owner-trash-purge-state`

If the private local command purges an item that is not in the bin, then the server MUST answer `400 invalid_transition` and leave the item.

**Tests:** `compliance/owner-trash.test.ts › purges an item in the bin for good, and refuses to purge one that is not in the bin`.

### `items/owner-trash-blocked`

If a move to the bin that the private local command asks for meets a `block` edge (`items/trash-blocked`), then the server MUST answer `400 edge_constraint_violation` with the message `Another item prevents this item from moving to the trash.` and leave the item.

**Tests:** `compliance/owner-trash.test.ts › refuses a move to the bin of an item that a block edge points to, with 400 and a fixed message, and leaves the item`.

### `items/owner-trash-id`

If an owner trash action names an ID that is not well formed, then the server MUST answer `400 invalid_id`.

**Tests:** `compliance/owner-trash.test.ts › refuses an owner trash action that names a malformed id with 400 invalid_id`.

### `items/owner-trash-missing`

If an owner trash action names an item that no item holds, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/owner-trash.test.ts › refuses an owner trash action that names an item no item holds with 404 item_not_found`.

### `items/owner-trash-hidden`

If an owner trash action names a `system.*` item, or an item the instance's source filter does not admit, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/owner-trash.test.ts › answers an owner trash action on a system item, or one the source filter hides, with 404 item_not_found and leaves it`.

### `items/owner-trash-permission`

If a credential without `items.purge` calls `GET /trash` or `POST /trash/empty`, then the server MUST answer `403 forbidden` with `details.required_scope` `items.purge`.

**Tests:** `compliance/owner-trash.test.ts › refuses a key without items.purge every owner trash door, naming the permission`, `compliance/owner-tasks.test.ts › refuses each owner task to a key that lacks its permission, naming the permission`.

### `items/owner-trash-reach`

When a credential holding `items.purge` calls `GET /trash` or `POST /trash/empty`, the server MUST list or purge only items of the types the credential writes.

**Reason:** A purge needs write on the item's type (`items/purge-type-write`), so the bin shows a credential only what it may purge.

**Tests:** `compliance/owner-tasks.test.ts › lists and empties only the bin's items of the types a credential holding items.purge writes, leaving those it only reads`.

### `items/owner-trash-content-boundary`

When an owner trash operation succeeds or fails, the server MUST exclude item properties, metadata, history and edge content from its response, including any `current` value on a version conflict.

**Tests:** `compliance/owner-trash.test.ts › keeps item content out of every answer to an owner trash action, the current summary of a stale version included`.

### `items/owner-trash-version`

If an owner trash action's required `version` differs from the item's current version, then the server MUST answer `409 version_conflict` with the current item summary and leave the item unchanged.

**Tests:** `compliance/owner-trash.test.ts › answers a stale version with 409 version_conflict and the item's current summary, leaving it unchanged`.

### `items/trash-identity`

When an item enters the bin, the server MUST report the sign-in that moved it as `trashed_by`, with `kind`, `id` and `name`, and the time it moved as `trashed_at`.

**Tests:** `compliance/owner-trash.test.ts › gives an item's trashed_by the sign-in that last moved it to the bin, and trashed_at the time`, `› preserves deletion identity and time through an archive and clears them on restoration`.

### `items/trash-archive-identity`

When an archive exports and restores a trashed item, the server MUST preserve its recorded `trashed_at` and `trashed_by`.

**Reason:** they say when and by whom the item was deleted, which a restore does not change. How long the item then stays counts from the restore (`items/trash-archive-retention`).

**Tests:** `compliance/owner-trash.test.ts › preserves deletion identity and time through an archive and clears them on restoration`.

### `items/trash-archive-retention`

When an archive restores an item to the bin, the server MUST NOT purge the item by age until the trash retention has passed since the restore.

**Reason:** an owner restores a backup to get back what the bin purged, and in every backup that holds it the item can already be past its retention, so an age counted from `trashed_at` would have the next `trash-purge` run delete it again.

**Tests:** `compliance/restore-bin-retention.test.ts › keeps an item an archive restored to the bin for the whole retention after the restore, where one trashed as long ago is purged`.

### `items/trash-archive-unrecorded`

When an archive restores an item in the bin whose line records no `trashed_at` and no `trashed_by`, the server MUST restore the item to the bin with `trashed_at` and `trashed_by` null.

**Tests:** `compliance/owner-trash.test.ts › restores an archived item in the bin that records no time or sign-in with both null, and a deletion deadline counted from the restore`.

### `items/owner-empty-trash`

When a caller holding `items.purge` posts to `/trash/empty`, the server MUST attempt at most 200 items of the bin, the first 200 that `GET /trash` lists.

**Tests:** `compliance/owner-trash.test.ts › attempts at most 200 items of the bin in a batch, those a listing of the bin gives first`.

### `items/owner-empty-trash-cursor`

When a caller holding `items.purge` posts to `/trash/empty`, the server MUST return `next_cursor` as the cursor that continues the bin after the last item of the batch, or null at the end of the bin.

**Tests:** `compliance/owner-trash.test.ts › returns the cursor that continues a batch at the item after it, and null at the end of the bin`.

### `items/owner-empty-trash-changed`

If an item the batch selected has left the bin by the time the batch reaches it, then the server MUST keep the item and list it in `failures` with `invalid_transition`.

**Tests:** `compliance/owner-trash.test.ts › keeps an item that left the bin after the batch selected it, and lists it in failures as invalid_transition`.

### `items/owner-empty-trash-version`

If an item the batch selected has changed version by the time the batch reaches it, then the server MUST keep the item and list it in `failures` with `version_conflict`.

**Tests:** `compliance/owner-trash.test.ts › keeps an item whose version changed after the batch selected it, and lists it in failures as version_conflict`.

### `items/owner-empty-trash-count`

When a caller holding `items.purge` posts to `/trash/empty`, the server MUST count in `purged` every item the batch removed, each part that went with its host (`edges/parts-purge`) as well as each item it selected.

**Tests:** `compliance/owner-trash.test.ts › counts every item emptying the bin removes, parts included, and reports no failure for a part that went with its host`.

### `items/owner-empty-trash-gone`

If an item the batch selected was already removed, whether with its host earlier in the same batch or by another request, then the server MUST NOT list it in `failures`.

**Reason:** the bin is listed newest first, so a part older than its host is selected after the host that purges it. A removal that has happened is what emptying the bin wants.

**Tests:** `compliance/owner-trash.test.ts › counts every item emptying the bin removes, parts included, and reports no failure for a part that went with its host`.

### `items/owner-trash-eligibility`

When retention is positive, the server MUST return a trash summary's `eligible_for_deletion_at` as `trashed_at` plus that many days, or, for an item an archive restored to the bin, as a time no earlier than that many days after the restore.

**Reason:** this is eligibility for a later sweep, not an exact deletion promise, and it is the time the sweep itself counts from (`items/trash-archive-retention`).

**Tests:** `compliance/owner-trash.test.ts › gives eligible_for_deletion_at as the deletion time plus the retention days`, `› restores an archived item in the bin that records no time or sign-in with both null, and a deletion deadline counted from the restore`, `compliance/restore-bin-retention.test.ts › keeps an item an archive restored to the bin for the whole retention after the restore, where one trashed as long ago is purged`.

### `items/owner-trash-eligibility-off`

While the trash retention is 0 days, the server MUST return `eligible_for_deletion_at` as null.

**Tests:** `compliance/owner-trash.test.ts › gives eligible_for_deletion_at as null while the retention is 0 days`.

### `items/owner-trash-unknown-outcome`

If the commit of an owner trash, restore or purge cannot be confirmed and the volume is not out of room, then the server MUST answer `500 internal_error` with `details.write_outcome` set to `unknown`.

**Reason:** an unavailable commit witness cannot prove rollback, so the caller reads current state before a manual retry.

**Tests:** `compliance/owner-trash.test.ts › answers an owner trash, restore or purge whose commit cannot be confirmed with 500 and write_outcome unknown`.

### `items/owner-trash-storage-full`

If a volume with no room turns away the commit of an owner trash, restore or purge, then the server MUST answer `507 insufficient_storage` with `details.write_outcome` set to `unknown`.

**Reason:** the commit may have landed before the volume turned it away (`errors/storage-full-unknown`).

**Tests:** `compliance/owner-trash.test.ts › answers an owner trash, restore or purge that a full volume turns away with 507 and write_outcome unknown`.

### `items/owner-trash-unknown-message`

When the server answers an owner trash, restore or purge with `details.write_outcome` set to `unknown`, the server MUST NOT say in the message whether the item was kept or deleted.

**Tests:** `compliance/owner-trash.test.ts › answers an owner trash, restore or purge whose commit cannot be confirmed with 500 and write_outcome unknown`.

### `items/owner-empty-trash-unknown`

If the commit of a purge in an emptying batch cannot be confirmed, then the server MUST list the item in `failures` with `details.write_outcome` set to `unknown`.

**Tests:** `compliance/owner-trash.test.ts › lists the item whose purge could not be confirmed in failures, with write_outcome unknown`.

### `items/owner-empty-trash-storage-full`

If a volume with no room turns away the commit of a purge in an emptying batch, then the server MUST list the item in `failures` with `insufficient_storage` and `details.write_outcome` set to `unknown`.

**Tests:** `compliance/owner-trash.test.ts › stops a batch at a purge that a full volume turns away, listing it as insufficient_storage with write_outcome unknown`.

### `items/owner-empty-trash-stop`

If the commit of a purge in an emptying batch cannot be confirmed, or a full volume turns the purge away, then the server MUST attempt no further item of that batch.

**Tests:** `compliance/owner-trash.test.ts › attempts no further item of a batch after one whose purge could not be confirmed`, `› stops a batch at a purge that a full volume turns away, listing it as insufficient_storage with write_outcome unknown`.

### `items/owner-empty-trash-no-cursor`

If the commit of a purge in an emptying batch cannot be confirmed, or a full volume turns the purge away, then the server MUST return a null `next_cursor`.

**Reason:** the caller reads current state before it empties the bin again.

**Tests:** `compliance/owner-trash.test.ts › returns no cursor after a batch that stopped for a purge it could not confirm`, `› stops a batch at a purge that a full volume turns away, listing it as insufficient_storage with write_outcome unknown`.

## Private local authority

### `items/local-authority-content`

When a request carries only private local authority, with a body the operation takes, to an item, edge, tag, metadata, extension, tombstone, search or occurrence operation, or to `GET /events`, other than `GET /items/summaries`, trashing, restoring or purging one item, an owner trash operation, or reading or cancelling a bulk-action job, the server MUST answer `401 unauthorized`.

**Reason:** private local authority is the instance's own authority: setup, recovery, keys, sign-ins, restore, items by name through their summaries and the owner trash, and blob bytes (`blobs/read-blobs-manage-or-local`). It holds no type map, and every content operation, the event stream included, answers within one, so the server account reaches content through a key it mints through the socket, whose map bounds what it reaches and whose ID names it in the audit log. Counts and exports are held closed to it by `search-and-filters/owner-read-boundary`.

**Tests:** `compliance/local-authority-content.test.ts › refuses every item, edge, tag, search and occurrence door through the private socket with 401, where the working key is admitted`, `› refuses item and edge writes through the private socket with 401 and changes nothing, where the working key writes`, `› refuses every bulk action through the private socket with 401, purge included, where the working key is admitted`, `› queues no bulk action through the private socket, where the working key's job tags the item`, `› refuses the event stream through the private socket with 401, where the working key opens it`, `› refuses every edge door through the private socket with 401 and changes nothing, where the working key reads and writes`, `› refuses metadata and extension writes through the private socket with 401 and changes nothing, where the working key writes`, `› refuses settling a tombstone through the private socket with 401 and changes nothing, where the working key moves it`, `cli/instance.test.ts › explains a 401 through the private socket as an operation that needs a key, for streamed and plain commands`.
