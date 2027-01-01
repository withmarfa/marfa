# Edges

An edge is a typed, directed relationship from a from item to a to item, with its own id, properties and version. An edge type says how edges of that type behave: how many an item holds, which item types they join and what a delete does to the other end. Eleven edge types ship, and a key registers more. Every edge type names both ends: its `label` names the from end and its `reverse_label` the to end.

## Shipped edge types

Every instance ships these edge types, each a row of the table below, which is written from the shipped edge type definitions and so cannot differ from them. The from item and to item columns are the type constraints each edge type declares.

<!-- edge-types-table:start -->

| Edge type       | Label         | Reverse label   | Reverse name     | Cardinality  | On delete  | From item types | To item types                      |
| --------------- | ------------- | --------------- | ---------------- | ------------ | ---------- | --------------- | ---------------------------------- |
| `about`         | About         | Subject Of      | None             | many-to-many | orphan     | Any type        | Any type                           |
| `attached-to`   | Attached To   | Attachments     | `has-attachment` | many-to-many | with-hosts | Any type        | Any type                           |
| `comments-on`   | Comment On    | Comments        | None             | many-to-one  | with-hosts | Any type        | Any type                           |
| `derived-from`  | Derived From  | Basis For       | None             | many-to-many | orphan     | Any type        | Any type                           |
| `excerpt-of`    | Excerpt From  | Excerpts        | None             | many-to-one  | with-hosts | Any type        | Any type                           |
| `in-collection` | In Collection | Contents        | None             | many-to-many | orphan     | Any type        | Any type with the role `container` |
| `in-folder`     | In Folder     | Folder Contents | None             | many-to-many | orphan     | Any type        | `system.folder`                    |
| `in-thread`     | In Thread     | Messages        | None             | many-to-one  | orphan     | Any type        | Any type                           |
| `parent-of`     | Children      | Parent          | `child-of`       | one-to-many  | cascade    | Any type        | Any type                           |
| `references`    | References    | Referenced By   | None             | many-to-many | orphan     | Any type        | Any type                           |
| `supersedes`    | Supersedes    | Superseded By   | None             | one-to-one   | orphan     | Any type        | Any type                           |

<!-- edge-types-table:end -->

## Creating an edge

Where one request meets more than one refusal below, `edges/create-order` says which answer it gets.

### `edges/create-order`

When `POST /edges` meets more than one of the answers this chapter gives it, the server MUST give the first in this order: a missing field; a key the operation does not declare; a malformed id; a from item no item holds, in the bin or that the key may not read; no write on the from item's type; no write on the edge type; a stale `from_version`; an `id` that an edge the key may read holds, acknowledged under `edges/id-repeat` or refused under `edges/id-reused`; an edge type nothing registered; a self-loop; invalid `properties`; a to item no item holds, in the bin or that the key may not read; no write on the to item's type, for an edge type that cascades on delete; an endpoint type, a revoked folder or nesting, the from item's type before the to item's; a duplicate triple; cardinality; a cycle; an `id` that an edge the key may not read holds; `properties` past `edges/properties-limit`.

**Tests:** `compliance/edge-check-order.test.ts › refuses an undeclared key after a missing field and before a malformed id`, `› refuses a malformed id before it looks for the from item`, `› answers a from item in the bin as missing before it asks for write on the from item's type`, `› refuses write on the from item's type before write on the edge type`, `› refuses write on the edge type before it recognizes a repeated edge id`, `› refuses a reused edge id before it looks up the edge type`, `› answers an unknown edge type before it judges a self-loop`, `› refuses a self-loop before it checks properties`, `› refuses bad properties before it looks for the to item`, `› refuses bad properties before it checks the endpoint types`, `› answers a missing to item before it checks the endpoint types`, `› answers a missing to item as forbidden when the key lacks write on the edge type`, `› checks the from item's type before the to item's type`, `› refuses an endpoint type before it names a duplicate`, `› names a duplicate before cardinality`, `› refuses cardinality before a cycle`, `› answers a missing edge type as missing_required_field before it judges a malformed id`, `compliance/edge-cascade-to.test.ts › refuses write on a cascading to item's type after it finds the to item of a create and before it checks the endpoint types`, `compliance/edge-check-order.test.ts › acknowledges a repeated edge id and triple after the to item went to the bin`, `› acknowledges a repeated edge id and triple after its edge type was force deleted`, `› answers an unknown edge type before it refuses an id an unreadable edge holds`, `› answers a self-loop before it refuses an id an unreadable edge holds`, `› answers a duplicate triple before it refuses an id an unreadable edge holds`, `compliance/properties-limit.test.ts › are refused past the limit by POST /edges, after a duplicate triple, and no edge is made`.

### `edges/inline-order`

When `POST /items`, `PATCH /items/{id}` or an entry of `POST /items/bulk` names `edges` that meet more than one of the answers `POST /edges` gives, the server MUST give the first in the order of `edges/create-order` that applies to the edges an item write names, with the item's `version` and the edges named under `read_edges` asked after the checks on an edge type, a self-loop, `properties`, a to item and an endpoint type, and before those on a duplicate triple, cardinality and a cycle.

**Reason:** the first group reads only the edge and its two ends, so it holds whatever version the item is at, and an app that sends an edge inside an item write gets the same answer as one that sends it to `POST /edges`. The second reads the edges the item holds, which a stale write merges over, so it waits for the version.

**Tests:** `compliance/edge-check-order.test.ts › refuses a malformed to item id in an item write before it asks for write on the edge type`, `› answers an unregistered edge type in an item write before it looks for the to item`, `› answers a self-loop in an item write that names a stale version as a self-loop, and one that names no stale version the same`, `› answers a missing to item of an edge type with a required property as invalid properties in an item write that names a stale version`, `› answers an endpoint type the edge type refuses in an item write that names a stale version, and a duplicate or cycle only after the version`, `› answers a cardinality an item write breaks only after it asks the version`, `compliance/edge-inline-read.test.ts › answers a self-loop before a stale edge set named as read`, `› answers a stale edge set named as read before a cardinality the write breaks`.

### `edges/create`

When a key sends `POST /edges` naming a `from_id`, a `to_id` and an `edge_type`, and no rule of this chapter refuses the edge, the server MUST answer `201` with an `edge` carrying its `id`, `from_id`, `to_id`, `edge_type`, `properties`, `created_at`, `updated_at` and `version`.

**Tests:** `compliance/edge-types.test.ts › registered edge type is usable in POST /edges`, `sync/identity.test.ts › keeps the id a client mints for an edge`, `sync/acknowledged.test.ts › answers an edge repeat naming other properties with the stored edge, unchanged and unannounced`.

### `edges/create-version`

When `POST /edges` creates an edge, the server MUST give it `version` 1.

**Tests:** `correctness/edges/edges-list.test.ts › reads an edge by id with its version`, `sync/acknowledged.test.ts › answers an edge repeat naming other properties with the stored edge, unchanged and unannounced`.

### `edges/create-announced`

When `POST /edges` creates an edge, the server MUST announce `edge.created`.

**Tests:** `compliance/edge-events.test.ts › SSE delivers edge.created and edge.deleted`, `sync/identity.test.ts › keeps the id a client mints for an edge`.

### `edges/create-missing-field`

If `POST /edges` names no `from_id`, no `to_id` or no `edge_type`, then the server MUST answer `400 missing_required_field`.

**Tests:** `correctness/edges/edges-crud.test.ts › rejects POST /edges missing required fields`, `compliance/edge-gaps.test.ts › refuses a request with no edge type as missing_required_field`.

### `edges/create-undeclared-key`

If `POST /edges` carries a top-level body key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a dropped key is a request half performed and answered as success. Keys inside `properties` are the edge type's, not the operation's.

**Tests:** `compliance/edge-refusals.test.ts › refuses a body key the operation does not declare, naming each one, and creates nothing`, `› refuses an edge's ends named source_id and target_id, and source_version, as keys the operations do not declare`.

### `edges/update-undeclared-key`

If `PATCH /edges/{id}` carries a top-level body key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a dropped key is a request half performed and answered `200`. Keys inside `properties` are the edge type's, not the operation's.

**Tests:** `compliance/edge-refusals.test.ts › refuses an update body key the operation does not declare, naming each one, and writes nothing`, `› refuses an edge's ends named source_id and target_id, and source_version, as keys the operations do not declare`.

### `edges/create-invalid-id`

If `POST /edges` names a `from_id`, a `to_id` or an `id` that is not a lowercase UUIDv7, then the server MUST answer `400 invalid_id`.

**Tests:** `compliance/edge-refusals.test.ts › refuses a malformed from_id, to_id or edge id with invalid_id`.

### `edges/create-type-unknown`

If `POST /edges` names an `edge_type` nothing registered, and the key's edge map grants write on that name, then the server MUST answer `404 edge_type_not_found`.

**Reason:** a key whose edge map does not grant write on the name is refused `edges/write-edge-type` first, so the answer never says whether a name is registered to a key that may not write it.

**Tests:** `compliance/edge-refusals.test.ts › answers an edge type nothing registered with edge_type_not_found`.

### `edges/create-duplicate`

If `POST /edges` names a triple of `from_id`, `to_id` and `edge_type` that an edge already holds, and names no `id` that edge holds, then the server MUST answer `400 edge_constraint_violation` with `details.constraint` `duplicate` and the `edge_type`, `from_id` and `to_id`.

**Reason:** one triple is one edge, so a second edge naming it is a mistake. A caller that minted the id of the edge it repeats is answered by `edges/id-repeat` instead.

**Tests:** `compliance/edge-refusals.test.ts › refuses a second edge naming a triple one already holds as a duplicate`, `device/fidelity.test.ts › matches the refusal of a second placement of one item in one folder`.

### `edges/create-refused-log-head`

When the server refuses `POST /edges` with `edge_constraint_violation` or `edge_cycle`, the server MUST name in `details.log_head`, as a string, the ID of the newest event in its event log as the transaction that judged the edge read it.

**Reason:** a client following the copy stream can then tell an edge event made after the refusal from one made before it, so it can stop showing a refusal that a later edge met (`folder-sync/refused-edge-line-met`). The number is the head a copy stream's `stream_cursor` already names.

**Tests:** `compliance/edge-refusals.test.ts › names the log head it judged a refused create at, below every event made after the refusal`, `correctness/edges/edges-cardinality.test.ts › refuses a second edge at a one-to-one or one-to-many end on POST /edges, and a many-to-many type takes it`, `correctness/edges/edges-parts.test.ts › is refused across attached-to and comments-on`.

### `edges/create-end-missing`

If `POST /edges` names a `from_id` or a `to_id` that no item holds, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/edge-permissions.test.ts › $name answers an unreadable to item as a missing one, whatever its type`, `compliance/unreadable-items.test.ts › $name`.

### `edges/create-end-in-bin`

If `POST /edges` names a `from_id` whose item is in the bin, or a `to_id` whose item is in the bin for an edge type whose `cascade_on_delete` is not `with-hosts`, then the server MUST answer `404 item_not_found`.

**Reason:** an edge of a `with-hosts` type to a host in the bin is a part that arrives late, such as an offline write that syncs after the host's trash (`edges/parts-late-accepted`).

**Tests:** `correctness/edges/edges-parts.test.ts › is refused from a from item in the bin`, `compliance/edge-move.test.ts › refuses a move of an edge whose end that stays is in the bin, as its create is refused`, `compliance/edge-gaps.test.ts › answers a to item in the bin as item_not_found`.

## Client-minted edge ids

### `edges/id-client`

When `POST /edges` names an `id` that is a lowercase UUIDv7 and that no edge holds, the server MUST create the edge under that `id`, on the answer and on its `edge.created` event.

**Reason:** a client that works offline names its edges before the server sees them.

**Tests:** `sync/identity.test.ts › keeps the id a client mints for an edge`.

### `edges/id-repeat`

When a key that may write the from item's type and the edge type sends `POST /edges` whose from item exists outside the bin and whose `from_version` is absent or matches the from item's current version, naming an `id` that an edge the key may read holds and the triple of that edge, the server MUST answer `200` with the stored `edge` and `acknowledged: true`.

**Reason:** a client that lost the answer to its create sends it again, and gets the edge it made.

**Tests:** `sync/acknowledged.test.ts › answers an edge repeat with the stored edge and announces nothing`, `› answers an edge repeat naming other properties with the stored edge, unchanged and unannounced`, `compliance/version-exact.test.ts › conditions lifecycle and edge writes on the from item's version without replacing other edges`.

### `edges/id-repeat-unchanged`

When `POST /edges` answers `acknowledged: true`, the server MUST leave the edge as it was, whatever `properties` the repeat names.

**Tests:** `sync/acknowledged.test.ts › answers an edge repeat naming other properties with the stored edge, unchanged and unannounced`.

### `edges/id-repeat-silent`

When `POST /edges` answers `acknowledged: true`, the server MUST NOT announce an event for it.

**Tests:** `sync/acknowledged.test.ts › answers an edge repeat with the stored edge and announces nothing`, `› answers an edge repeat naming other properties with the stored edge, unchanged and unannounced`.

### `edges/id-repeat-from-in-bin`

If `POST /edges` repeats the `id` and triple of an edge whose from item is now in the bin, then the server MUST answer `404 item_not_found`.

**Reason:** the from item is looked up before the `id`, and a from item in the bin is answered as missing (`edges/create-end-in-bin`).

**Tests:** `compliance/edge-check-order.test.ts › answers a repeated edge id as missing when its from item is now in the bin`.

### `edges/id-reused`

If a key that may write the from item's type and the edge type sends `POST /edges` whose from item exists outside the bin and whose `from_version` is absent or matches the from item's current version, naming an `id` that an edge the key may read holds and another triple, then the server MUST answer `409 id_reused`.

**Reason:** the same code `POST /items` answers for a reused item id, because it is the same mistake: a caller minted an id that names an item it is not describing (`items/create-id-other-type`).

**Tests:** `sync/acknowledged.test.ts › refuses an edge id that names a different triple`.

### `edges/id-reused-differs`

When the server refuses an edge id with `id_reused` for an edge the key may read, the server MUST name in `details.differs` each of `from_id`, `to_id` and `edge_type` in which the two triples differ.

**Tests:** `sync/acknowledged.test.ts › refuses an edge id that names a different triple`, `compliance/edges-bulk.test.ts › refuses a reused edge id here as the single door does, and says what differs`.

### `edges/id-reused-bulk`

If an entry of `POST /edges/bulk` names an `id` that an edge the key may read holds and names another triple, then the server MUST refuse the entry `id_reused`, as `error` on the entry under `atomic: false` and as `details.code` of a `409` rollback under `atomic: true`.

**Tests:** `compliance/edges-bulk.test.ts › refuses a reused edge id here as the single door does, and says what differs`.

### `edges/id-reused-unreadable`

If `POST /edges`, or an entry of `POST /edges/bulk` under `atomic: false`, names an `id` that an edge holds that the key may not read, then the server MUST refuse it `id_reused`, with `409` on `POST /edges`, and carry `existing_id` alone in its `details`.

**Reason:** the key learns the id is taken, which it must to choose another, and nothing else about an edge it may not read (`keys-and-oauth/unreadable-as-missing`).

**Tests:** `compliance/unreadable-items.test.ts › POST /edges and POST /edges/bulk naming the id of an edge it cannot read learn the id is taken, and nothing of the edge`.

## Reading an edge

### `edges/read`

When `GET /edges/{id}` names an edge the key may read, the server MUST answer `200` with the `edge`.

**Tests:** `correctness/edges/edges-list.test.ts › reads an edge by id with its version`.

### `edges/read-missing`

If `GET /edges/{id}`, `DELETE /edges/{id}`, or `PATCH /edges/{id}` naming a `version`, names an id no edge holds, whether or not it is a lowercase UUIDv7, then the server MUST answer `404 edge_not_found`.

**Tests:** `compliance/edge-refusals.test.ts › answers edge_not_found on read, update and delete, and touches no edge`, `correctness/edges/edges-list.test.ts › refuses an unknown query key and an unknown edge id`.

## Listing edges

### `edges/list-type-filter`

When `GET /edges`, `GET /items/{id}/edges` or `GET /items/{id}/backrefs` names `edge_type` as a comma-separated list of at most 10 edge types, the server MUST list only edges of those types.

**Tests:** `correctness/edges/edges-list.test.ts › lists edges by type, excluding other types`, `correctness/edges/edges-backrefs.test.ts › ?edge_type filter narrows to one type`, `compliance/edge-listings.test.ts › takes an edge_type filter of 10 types and refuses one of 11, on both listings`.

### `edges/list-type-filter-cap`

If `GET /edges`, `GET /items/{id}/edges` or `GET /items/{id}/backrefs` names `edge_type` as a list of more than 10 edge types, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/edge-listings.test.ts › takes an edge_type filter of 10 types and refuses one of 11, on both listings`, `compliance/edge-gaps.test.ts › takes 10 edge types and refuses 11`.

### `edges/list-updated-after`

When `GET /edges` names `updated_after`, the server MUST list only edges whose `updated_at` is at or after it.

**Reason:** the bound is inclusive because `updated_at` ties across a bulk write, and a strict bound would drop every edge sharing the instant of a catch-up cursor.

**Tests:** `correctness/edges/edges-list.test.ts › bounds a listing by updated_after with an excluded control`, `sync/time-filters.test.ts › narrows an edge listing by modification time`.

### `edges/list-updated-before`

When `GET /edges` names `updated_before`, the server MUST list only edges whose `updated_at` is before it.

**Tests:** `sync/time-filters.test.ts › bounds an edge listing by updated_before, exclusively`.

### `edges/list-order`

When `GET /items/{id}/edges` answers, or `GET /edges` names no `updated_after`, the server MUST list edges newest created first, whether or not an edge has been updated since.

**Tests:** `compliance/edge-listings.test.ts › lists edges newest created first, and an update does not move one`.

### `edges/list-order-changed`

When `GET /edges` names `updated_after`, the server MUST list edges oldest change first, by `updated_at` ascending.

**Reason:** a client that catches up from a time reads what changed in the order it changed, and an update moves an edge to the end.

**Tests:** `compliance/edge-listings.test.ts › lists edges oldest change first by updated_at, so an update moves an edge to the end, and pages in that order`.

### `edges/list-order-changed-ties`

When `GET /edges` names `updated_after` and edges share an `updated_at`, the server MUST list them by `id` ascending.

**Tests:** `compliance/edge-listings.test.ts › lists edges that changed at the same time by ascending id`.

### `edges/list-paginate`

When a key pages `GET /edges`, `GET /items/{id}/edges` or `GET /items/{id}/backrefs` by `next_cursor`, the server MUST deliver every edge once.

**Tests:** `correctness/edges/edges-list.test.ts › paginates with a cursor and delivers every edge once`, `correctness/edges/edges-backrefs.test.ts › paginates via cursor across many inbound edges`, `correctness/edges/edges-response.test.ts › per-type hydration caps a block and carries a next_cursor when over the limit`.

### `edges/list-limit-default`

When `GET /edges`, `GET /items/{id}/edges` or `GET /items/{id}/backrefs` names no `limit`, the server MUST answer the page that a `limit` of 50 answers.

**Tests:** `compliance/page-limits.test.ts › $door answers its default page where it names no limit`.

### `edges/list-limit`

When `GET /edges`, `GET /items/{id}/edges` or `GET /items/{id}/backrefs` names a `limit` from 1 to 500, the server MUST answer a page of at most that many edges.

**Tests:** `compliance/edge-listings.test.ts › takes a limit of 500, reads 501 as 500 and refuses 0, on every edge listing`, `compliance/edge-gaps.test.ts › takes a limit of 500 and of 501, and refuses 0`.

### `edges/list-limit-capped`

When `GET /edges`, `GET /items/{id}/edges` or `GET /items/{id}/backrefs` names a `limit` above 500, the server MUST answer a page of at most 500 edges.

**Reason:** a client built for a larger page keeps working against a server whose page is smaller, because a client walks a listing by `next_cursor`, not by the length of a page.

**Tests:** `compliance/edge-listings.test.ts › takes a limit of 500, reads 501 as 500 and refuses 0, on every edge listing`.

### `edges/list-limit-refused`

If `GET /edges`, `GET /items/{id}/edges` or `GET /items/{id}/backrefs` names a `limit` that is below 1 or is not a number, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/edge-listings.test.ts › takes a limit of 500, reads 501 as 500 and refuses 0, on every edge listing`, `compliance/edge-gaps.test.ts › takes a limit of 500 and of 501, and refuses 0`, `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`.

### `edges/list-unknown-key`

If `GET /edges` carries a query key the operation does not declare, then the server MUST answer `400 validation_error` naming the key in `details.unknown_parameters`.

**Tests:** `correctness/edges/edges-list.test.ts › refuses an unknown query key and an unknown edge id`.

### `edges/list-no-credential`

If `GET /edges` carries no credential, then the server MUST answer `401`.

**Tests:** `correctness/edges/edges-list.test.ts › refuses a listing with no credential`.

### `edges/list-no-type`

If a credential whose type map and mapping reach no type sends `GET /edges`, `GET /edges/{id}`, `GET /items/{id}/edges`, `GET /items/{id}/backrefs` or `POST /edges/bulk`, then the server MUST answer `403 type_not_permitted`, whether or not the id names an edge or an item, and on an empty page of `POST /edges/bulk` too.

**Reason:** a credential that reaches no type is not one with nothing to see, and an empty `200` would say the wrong one of the two (`keys-and-oauth/permissions-no-content`).

**Tests:** `compliance/key-management.test.ts › management permissions do not grant content access`, `compliance/unreadable-items.test.ts › a key reaching no type is refused a single item, whatever the id names`, `compliance/edge-type-counts.test.ts › lists and counts the edges of its own items with an empty type map`.

### `edges/list-bin`

While an item is in the bin, the server MUST go on answering the edges it holds on `GET /edges/{id}`, `GET /edges`, `GET /items/{id}/edges` and `GET /items/{id}/backrefs`, whichever end the item is.

**Reason:** an edge has no lifecycle of its own, and a client reconciling its copy must see the edges of an item in the bin.

**Tests:** `compliance/edge-listings.test.ts › stay readable by id and listed, whichever end is in the bin`.

### `edges/to-named`

When a key may read an edge's edge type and its from item's type, the server MUST answer the edge with its `to_id` whatever the to item's type, on `GET /edges/{id}`, `GET /edges`, `GET /items/{id}/edges`, the `edges` an item read carries and the `edge.created` event.

**Reason:** a limit accepted: an edge is a statement its from item makes about its to item, so it names the to item even where the key may not read the to item.

**Tests:** `compliance/edge-hidden-limits.test.ts › names a hidden to item's id on an edge the key may read`, `› names a hidden to item's id on every read of an edge the key may read`.

## An item's edges

### `edges/item-outbound`

When `GET /items/{id}/edges` names an item the key may read, the server MUST list the outbound edges of that item.

**Tests:** `correctness/edges/edges-response.test.ts › per-type hydration caps a block and carries a next_cursor when over the limit`, `compliance/edge-listings.test.ts › takes an edge_type filter of 10 types and refuses one of 11, on both listings`.

### `edges/item-inbound`

When `GET /items/{id}/backrefs` names an item the key may read, the server MUST list the inbound edges of that item.

**Tests:** `correctness/edges/edges-backrefs.test.ts › GET /items/:id/backrefs returns inbound edges`.

### `edges/item-unknown`

If `GET /items/{id}/edges` or `GET /items/{id}/backrefs` names a lowercase UUIDv7 that no item the key may read holds, then the server MUST answer `404 item_not_found`.

**Tests:** `correctness/edges/edges-response.test.ts › answers 404 for an unknown item and 400 for a malformed id`, `correctness/edges/edges-backrefs.test.ts › answers 404 for an unknown item and 400 for a malformed id`.

### `edges/item-malformed`

If `GET /items/{id}/edges` or `GET /items/{id}/backrefs` names an id that is not a lowercase UUIDv7, then the server MUST answer `400 invalid_id`.

**Tests:** `correctness/edges/edges-response.test.ts › answers 404 for an unknown item and 400 for a malformed id`, `correctness/edges/edges-backrefs.test.ts › answers 404 for an unknown item and 400 for a malformed id`.

## The edges an item read carries

### `edges/hydrate`

When `GET /items/{id}` answers an item that holds outbound edges the key may read, the server MUST carry them in `item.edges`, keyed by edge type, each block a page of `data` and `next_cursor`.

**Tests:** `correctness/edges/edges-response.test.ts › GET /items/:id returns hydrated edges keyed by edge_type, each block a page`.

### `edges/hydrate-cap`

When `GET /items/{id}` carries a block of `item.edges`, the server MUST put at most 50 edges in its `data`.

**Tests:** `correctness/edges/edges-response.test.ts › per-type hydration caps a block and carries a next_cursor when over the limit`.

### `edges/hydrate-cursor`

When an edge type holds more outbound edges than a block of `item.edges` carries, and the server carries the block, the server MUST give the block a `next_cursor` that `GET /items/{id}/edges` continues under that `edge_type`, so that the block and the listing deliver every edge once.

**Tests:** `correctness/edges/edges-response.test.ts › per-type hydration caps a block and carries a next_cursor when over the limit`.

### `edges/hydrate-ends-by-size`

When the edges in the blocks of `item.edges`, or in the blocks of `backrefs`, come to 4 MiB together, the server MUST put no further edge in a block of theirs that holds one.

**Reason:** a block is a page, which ends by its size too (`search-and-filters/page-ends-by-size`), and the blocks of one item are held together.

**Tests:** `compliance/page-bytes.test.ts › of edges ends before its limit on every edge listing, and so does a block an item read carries`, `› of edges is shared by the blocks of an item, and by the blocks of its backrefs`.

### `edges/hydrate-whole`

When a block of `item.edges` holds every edge of its type, the server MUST give it `next_cursor` `null`.

**Tests:** `correctness/edges/edges-response.test.ts › GET /items/:id returns hydrated edges keyed by edge_type, each block a page`.

### `edges/hydrate-backrefs`

When `GET /items/{id}` names `include=backrefs`, the server MUST carry the inbound edges of the item in `backrefs`, keyed by edge type, each block a page of `data` and `next_cursor`.

**Tests:** `correctness/edges/edges-response.test.ts › continues a hydrated inbound block at the backrefs listing`.

### `edges/hydrate-backrefs-cap`

When `GET /items/{id}` carries `backrefs`, the server MUST carry at most 50 edges in a block.

**Tests:** `correctness/edges/edges-response.test.ts › continues a hydrated inbound block at the backrefs listing`.

### `edges/hydrate-backrefs-cursor`

When an edge type holds more inbound edges than a block of `backrefs` carries, the server MUST give the block a `next_cursor` that `GET /items/{id}/backrefs` continues under that `edge_type`.

**Tests:** `correctness/edges/edges-response.test.ts › continues a hydrated inbound block at the backrefs listing`.

### `edges/neighbors`

When `GET /items/{id}` names `include=neighbors`, the server MUST carry in `neighbors`, as a list and not a page, each item at the far end of the edge blocks of the answer that the credential may read and that is not a hidden item (`items/hidden-types`), with its metadata.

**Tests:** `compliance/envelope.test.ts › hydrates the far ends as a list, flagging no truncation below the cap`, `› hydrates every far end at the cap, flagging no truncation`.

### `edges/neighbors-cap`

When the far ends of the edge blocks of `GET /items/{id}` pass 100 together across every edge type, and each of them is an item the credential may read and not a hidden item (`items/hidden-types`), the server MUST hydrate exactly 100 of them in `neighbors`.

**Reason:** no block's `next_cursor` can say that the combined count passed the cap, since each block can be whole.

**Tests:** `compliance/envelope.test.ts › flags neighbors_truncated one past the cap, hydrating exactly the cap`.

### `edges/neighbors-truncated`

When the far ends of the edge blocks of `GET /items/{id}` pass 100, the server MUST answer `neighbors_truncated` as `true`.

**Tests:** `compliance/envelope.test.ts › flags neighbors_truncated one past the cap, hydrating exactly the cap`.

### `edges/neighbors-not-truncated`

When the far ends of the edge blocks of `GET /items/{id}` number 100 or fewer, the server MUST answer `neighbors_truncated` as `false`.

**Tests:** `compliance/envelope.test.ts › hydrates the far ends as a list, flagging no truncation below the cap`, `› hydrates every far end at the cap, flagging no truncation`.

### `edges/neighbors-whole`

When the far ends of the edge blocks of `GET /items/{id}` number 100 or fewer, the server MUST hydrate in `neighbors` every far end that the credential may read and that is not a hidden item (`items/hidden-types`).

**Tests:** `compliance/envelope.test.ts › hydrates the far ends as a list, flagging no truncation below the cap`, `› hydrates every far end at the cap, flagging no truncation`.

### `edges/neighbors-blocks`

When `GET /items/{id}` leaves a far end out of `neighbors` for the cap, the server MUST still carry the edge to it in its edge block, as `edges/hydrate` pages the block.

**Tests:** `compliance/envelope.test.ts › flags neighbors_truncated one past the cap, hydrating exactly the cap`.

## Edge terms in a listing filter

### `edges/filter-edge`

When `GET /items` or `GET /items/stats` names `edge[<edge type>]=<id>`, the server MUST select only items that hold an outbound edge of that type to that id.

**Reason:** the query grammar every listing shares is `search-and-filters.md`.

**Tests:** `correctness/edges/edges-query.test.ts › edge[about]=<id> shorthand returns items with outbound about edge to id`, `compliance/filter-grammar.test.ts › selects by an edge key and a backref key as the full form does, on the listing and the stats`.

### `edges/filter-edge-full`

When a `filter` holds `edge[<edge type>] eq "<id>"`, the server MUST select exactly the items `edge[<edge type>]=<id>` selects.

**Reason:** the other operators on an edge term are `search-and-filters/filter-edge-neq`, `search-and-filters/filter-edge-exists` and `search-and-filters/filter-edge-not-exists`, and `search-and-filters/filter-backref-eq` states the inbound term.

**Tests:** `correctness/edges/edges-query.test.ts › answers the full edge filter with exactly the items the edges listing names, and not an item holding another edge type`, `› filter=edge[X] eq "Y" full form returns the same set`, `compliance/filter-grammar.test.ts › selects by an edge key and a backref key as the full form does, on the listing and the stats`, `› answers an edge term the same on the doors beyond the listing`, `› selects by an edge eq term and a backref eq term on every door as the listing does`.

### `edges/filter-backref-key`

When `GET /items` or `GET /items/stats` names `backref[<edge type>]=<id>`, the server MUST select exactly the items `backref[<edge type>] eq "<id>"` selects.

**Tests:** `compliance/filter-grammar.test.ts › selects by an edge key and a backref key as the full form does, on the listing and the stats`.

### `edges/filter-edge-type`

When `GET /items` names an edge term and a `type`, the server MUST list only items of that type that the edge term lists.

**Tests:** `correctness/edges/edges-query.test.ts › combines edge filter with type to narrow results`.

## Updating an edge

Where one request meets more than one rule of this section or the next, `edges/update-order` says which answer it gets.

### `edges/update-order`

When `PATCH /edges/{id}` meets more than one of the answers this chapter gives it, the server MUST give the first in this order: a missing `version`; a key the operation does not declare; an edge the key may not read; no write on the from item's type; no write on the edge type; a stale `version`; a malformed id; both ends moved; an edge type no longer registered; an end the edge type cannot move; a new from item no item holds or the key may not read; no write on the new from item's type; an end that stays no item holds, in the bin or that the key may not read; neither `properties` nor a moved end; then the order of `edges/create-order` from a self-loop on, which places the write on the to item's type of an edge type that cascades on delete.

**Tests:** `compliance/edge-check-order.test.ts › refuses an undeclared key after a missing version and before it looks for the edge`, `› answers an edge whose from item's type the key cannot read as missing before it asks for write on that type`, `› refuses write on the from item's type before write on the edge type`, `› refuses write on the edge type before it judges a stale version`, `› refuses a stale version before it judges a malformed id in a move`, `› refuses a stale version before it finds the update names nothing`, `› refuses a malformed id before it finds both ends moved`, `› refuses a move of both ends before it looks up the edge type`, `› refuses a move the edge type cannot make before it looks for the new from item`, `› answers a new from item the key cannot read as missing before it asks for write on it`, `› refuses a new from item the key cannot write before it looks for the end that stays`, `› refuses write on the new from item's type before it finds a from item moved onto its own to item`, `compliance/edge-cascade-to.test.ts › refuses write on a cascading to item's type after it finds the to item of a move and before it checks the endpoint types`, `compliance/edge-refusals.test.ts › names version in details.field where an update names none, and asks for it before it looks for the edge`.

### `edges/move-invalid-id`

If `PATCH /edges/{id}` moves an end to an id that is not a lowercase UUIDv7, then the server MUST answer `400 invalid_id`.

**Tests:** `compliance/edge-check-order.test.ts › refuses a malformed id in a move as invalid_id on either end`.

### `edges/update-merge`

When `PATCH /edges/{id}` names `properties` and the edge's current `version`, the server MUST store each property named over the edge's own and leave every property it names none for as it was.

**Tests:** `correctness/edges/edges-crud.test.ts › updateEdge patches properties only`, `› updateEdge merges over the properties it was not given`.

### `edges/update-version`

When `PATCH /edges/{id}` writes an edge, the server MUST advance its `version` by one.

**Tests:** `compliance/edge-refusals.test.ts › refuses a version other than the current one, lower or higher, and writes nothing`, `correctness/edges/edges-move.test.ts › moves a child to a new parent in one write, keeping the edge's id and properties`.

### `edges/update-announced`

When `PATCH /edges/{id}` writes an edge, the server MUST announce `edge.updated`.

**Tests:** `compliance/events-contract.test.ts › announces edge.updated when an edge's properties change`.

### `edges/update-version-required`

If `PATCH /edges/{id}` names no `version`, then the server MUST answer `400 missing_required_field`.

**Tests:** `sync/edge-version.test.ts › refuses an update naming no version`.

### `edges/update-version-required-unchanged`

If `PATCH /edges/{id}` is refused for naming no `version`, then the server MUST leave the edge as it was.

**Tests:** `sync/edge-version.test.ts › refuses an update naming no version`.

### `edges/update-stale`

If `PATCH /edges/{id}` names a `version` other than the edge's current one, whether lower or higher, then the server MUST answer `409 version_conflict`.

**Tests:** `compliance/edge-refusals.test.ts › refuses a version other than the current one, lower or higher, and writes nothing`, `sync/edge-version.test.ts › refuses an update naming a stale version and accepts the current one`, `compliance/edge-move.test.ts › refuses a stale version before it judges the move`.

### `edges/update-stale-answer`

When `PATCH /edges/{id}` answers `409 version_conflict`, the server MUST carry the `error` and, beside it, `current` holding the edge as it stands.

**Reason:** the client re-applies its change over the edge returned, without a second read.

**Tests:** `correctness/edges/edges-crud.test.ts › refuses a stale edge update, under current and not under edge`, `compliance/edge-move.test.ts › refuses a stale version with the edge as it stands, and moves nothing`.

### `edges/update-stale-first`

When `PATCH /edges/{id}` names a stale `version`, the server MUST refuse it `409 version_conflict` before it judges any end or property the body names.

**Reason:** a move onto an item that does not exist, a malformed id or a cardinality the move would break is refused at the current version, and a stale write is told it is stale first.

**Tests:** `compliance/edge-move.test.ts › refuses a stale version before it judges the move`.

### `edges/update-stale-writes-nothing`

If `PATCH /edges/{id}` is refused `409 version_conflict`, then the server MUST leave the edge as it was.

**Tests:** `compliance/edge-refusals.test.ts › refuses a version other than the current one, lower or higher, and writes nothing`, `compliance/edge-move.test.ts › refuses a stale version with the edge as it stands, and moves nothing`.

### `edges/update-empty`

If `PATCH /edges/{id}` moves no end and names no `properties`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/edge-move.test.ts › refuses an update that moves no end and names no properties`.

## The size of an edge's properties

### `edges/properties-limit`

If a write would make an edge's properties longer than they are and longer, as JSON with no spaces, than the largest body the bulk write operations take, then the server MUST refuse the write with `request_too_large` and that number of bytes in `details.limit_bytes`.

**Reason:** an export, a backup and a restore take no edge with longer properties (`archive/restore-item-over-cap`), so an edge that outgrew them could not be kept. An item's properties have the same limit (`items/properties-limit`).

**Tests:** `compliance/properties-limit.test.ts › take a write that brings them to exactly the limit, and refuse a byte more with 413 request_too_large, leaving the edge as it stood`, `› are refused past the limit by %s, which leaves the edge as it stood`, `› are refused past the limit by POST /edges, after a duplicate triple, and no edge is made`.

### `edges/properties-limit-archived`

When an edge's properties come to exactly what `edges/properties-limit` allows, the server MUST take the edge in an export and restore it from that export.

**Tests:** `compliance/properties-limit.test.ts › that come to the limit are exported, and restored whole onto another instance`.

### `edges/properties-limit-shorter`

While an edge's properties are longer than `edges/properties-limit` allows, the server MUST take a write that makes them shorter or leaves them as they are.

**Reason:** an owner can lower `max_bulk_request_bytes` after an edge was written, and must be able to correct the edge.

**Tests:** `compliance/properties-limit.test.ts › already past the limit are read whole, and take a write that shortens them or leaves them as they are and none that adds to them`.

### `edges/properties-limit-read`

While an edge's properties are longer than `edges/properties-limit` allows, the server MUST answer the edge with all of them.

**Tests:** `compliance/properties-limit.test.ts › already past the limit are read whole, and take a write that shortens them or leaves them as they are and none that adds to them`.

## The fingerprint of an edge

An edge's fingerprint is computed as an item's is (`versions/fingerprint-form` to `versions/fingerprint-strings`). The server keeps no history of an edge, so a write names its base by the edge's current version and fingerprint. A write that names a `version` and no `fingerprint` is judged on its version alone.

### `edges/fingerprint`

When the server answers an edge's `version` to a credential that `versions/fingerprint-disclosure` lets it answer the edge's fingerprint to, the server MUST answer the edge's `fingerprint` beside it.

**Reason:** a server restored to an earlier point can hold another edge content under the number a reader holds. This covers a read, a listing, the answer to a write, a bulk entry's result, an event, a hydration, inline edges on an item, a replayed answer and the `current` of a `409`.

**Tests:** `compliance/version-fingerprints.test.ts › answers an edge's fingerprint, the digest of its edge_type, from_id, to_id and properties, on its create, read, inline read and move`, `› carries the fingerprint on an item, an edge and a rows event, and null for a row the stream's key may not read whole`, `› carries the fingerprint on each item line and each edge line of an NDJSON export`.

### `edges/fingerprint-fields`

The server MUST answer as an edge's `fingerprint` the fingerprint of the `edge_type`, `from_id`, `to_id` and `properties` it answers beside it, and of nothing else.

**Reason:** these are what a write changes when it moves the edge's version. A move of an end changes `from_id` or `to_id`, and an update of `properties` changes `properties`, so each gives another fingerprint.

**Tests:** `compliance/version-fingerprints.test.ts › answers an edge's fingerprint, the digest of its edge_type, from_id, to_id and properties, on its create, read, inline read and move`.

### `edges/update-fingerprint`

If `PATCH /edges/{id}` names the edge's current `version` and a `fingerprint` other than the edge's, then the server MUST answer `409 version_conflict`, as `edges/update-stale` answers a stale version.

**Reason:** an edge has no history to merge against (`versions/edge-stale-bare`), so a write whose base holds other content is refused, and the writer reapplies its change over the `current` the answer carries.

**Tests:** `compliance/edge-fingerprint-writes.test.ts › answers an edge update and delete naming the edge's version with another fingerprint version_conflict carrying current, and changes nothing`.

### `edges/delete-fingerprint`

If `DELETE /edges/{id}` names the edge's current `version` and a `fingerprint` query parameter other than the edge's, then the server MUST answer `409 version_conflict`, as `edges/delete-stale` answers a stale version.

**Tests:** `compliance/edge-fingerprint-writes.test.ts › answers an edge update and delete naming the edge's version with another fingerprint version_conflict carrying current, and changes nothing`.

### `edges/bulk-fingerprint`

If a `POST /edges/bulk` entry under `mode: upsert` names a triple an edge holds, that edge's current `version` and a `fingerprint` other than the edge's, then the server MUST refuse the entry `version_conflict`, as `edges/bulk-version-stale` refuses a stale version.

**Tests:** `compliance/edge-fingerprint-writes.test.ts › refuses a bulk upsert entry naming an edge's version with another fingerprint version_conflict, and writes the entry naming its own`.

### `edges/fingerprint-order`

When an edge write that names a `fingerprint` or `from_fingerprint` meets more than one of the answers this chapter gives it, the server MUST ask whether each is in its form where it asks whether the `version` or `from_version` beside it is well formed, and whether each is the one the server holds where it asks whether that `version` or `from_version` is stale.

**Reason:** a fingerprint is part of the base its version names, so `edges/create-order` and `edges/delete-order` keep their order.

**Tests:** `compliance/edge-fingerprint-writes.test.ts › asks an edge write's fingerprint form where it asks its version's, and its match where it asks whether that version is stale`.

## Moving an end of an edge

A move changes the `from_id` or the `to_id` of an edge in place, so a child changes parent, a message its thread and a successor its predecessor in one write.

### `edges/move-to`

When `PATCH /edges/{id}` names a `to_id` for an edge whose type is `one-to-one` or `many-to-one`, the server MUST move the edge's to item to it.

**Reason:** each from item holds one edge of such a type, so the end that stays is the one the move leaves whole.

**Tests:** `correctness/edges/edges-move.test.ts › moves a message to another thread, and a successor onto another predecessor`.

### `edges/move-from`

When `PATCH /edges/{id}` names a `from_id` for an edge whose type is `one-to-one` or `one-to-many`, the server MUST move the edge's from item to it.

**Reason:** each to item holds one edge of such a type, so a child changes parent by moving the edge.

**Tests:** `correctness/edges/edges-move.test.ts › moves a child to a new parent in one write, keeping the edge's id and properties`.

### `edges/move-keeps`

When `PATCH /edges/{id}` moves an end, the server MUST keep the edge's `id` and the properties it holds.

**Tests:** `correctness/edges/edges-move.test.ts › moves a child to a new parent in one write, keeping the edge's id and properties`.

### `edges/move-properties`

When `PATCH /edges/{id}` moves an end and names `properties`, the server MUST merge them over the edge's own, as it does where no end moves.

**Tests:** `correctness/edges/edges-move.test.ts › moves a child to a new parent in one write, keeping the edge's id and properties`.

### `edges/move-announced`

When `PATCH /edges/{id}` moves an end, the server MUST announce one `edge.updated` carrying the edge as it now stands.

**Tests:** `compliance/edge-move.test.ts › announces a move as one edge.updated, with nothing between`.

### `edges/move-announced-only`

When `PATCH /edges/{id}` moves an end, the server MUST NOT announce `edge.deleted` or `edge.created`.

**Tests:** `compliance/edge-move.test.ts › announces a move as one edge.updated, with nothing between`.

### `edges/move-announced-no-old-end`

When `PATCH /edges/{id}` moves an end, the server MUST NOT name the end the edge left in the `edge.updated` it announces.

**Reason:** a consumer holds the edge by its id, and an old from item named on the stream would be one a subscriber may not read.

**Tests:** `compliance/edge-move.test.ts › announces a move as one edge.updated, with nothing between`.

### `edges/move-no-gap`

While `PATCH /edges/{id}` moves an end, the server MUST NOT show a reader of a listing or of the stream the end that stays holding no edge of the type or two.

**Reason:** a delete and a create are two writes, between which the end holds none.

**Tests:** `correctness/edges/edges-move.test.ts › never shows a reader the end with no edge while the edge moves`, `compliance/edge-move.test.ts › announces a move as one edge.updated, with nothing between`.

### `edges/move-cardinality`

If `PATCH /edges/{id}` moves an end of a `one-to-one` edge onto an item that already holds an edge of the type at that end, then the server MUST answer `400 edge_constraint_violation` with `details.constraint` `cardinality`, the `edge_type` and that end's id.

**Tests:** `compliance/edge-move.test.ts › refuses a move onto an end that already holds its one edge, and moves nothing`, `correctness/edges/edges-cardinality.test.ts › refuses to move an end of a one-to-one edge onto one that already holds an edge of the type on PATCH /edges/{id}`.

### `edges/move-constraint`

If `PATCH /edges/{id}` moves the to item onto an item whose type the edge type's `to_type_constraints` do not admit, then the server MUST answer `400 edge_constraint_violation` naming the `to_type`.

**Tests:** `compliance/edge-move.test.ts › refuses a move onto a to item its type's constraint refuses, and answers one the key cannot read exactly as a missing one`.

### `edges/move-cycle`

If `PATCH /edges/{id}` moves an end of a `parent-of` or `supersedes` edge so that it closes a cycle through other edges of the type, then the server MUST answer `400 edge_cycle` naming the `edge_type`, `from_id` and `to_id` the move would give the edge.

**Tests:** `compliance/edge-move.test.ts › refuses a move that would close a cycle, and moves nothing`, `correctness/edges/edges-cycle.test.ts › refuses a PATCH /edges/{id} move that closes a cycle, and moves a free edge`.

### `edges/move-cycle-self`

If `PATCH /edges/{id}` moves an end that `edges/move-to` or `edges/move-from` lets it move onto the item at the edge's other end, then the server MUST answer `400 edge_cycle` with `details.edge_type`.

**Tests:** `compliance/edge-move.test.ts › refuses a move that would close a cycle, and moves nothing`.

### `edges/move-from-write`

If `PATCH /edges/{id}` moves the from item onto an item whose type the key may read and not write, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/edge-move.test.ts › refuses a new from item that does not exist, or whose type the key cannot write`.

### `edges/move-end-missing`

If `PATCH /edges/{id}` moves an end onto an item that does not exist, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/edge-move.test.ts › refuses a new from item that does not exist, or whose type the key cannot write`, `› refuses a move onto a to item its type's constraint refuses, and answers one the key cannot read exactly as a missing one`.

### `edges/move-end-in-bin`

If `PATCH /edges/{id}` moves an edge whose end that stays is in the bin, then the server MUST answer `404 item_not_found`, as a create of the edge is refused (`edges/create-end-in-bin`).

**Tests:** `compliance/edge-move.test.ts › refuses a move of an edge whose end that stays is in the bin, as its create is refused`.

### `edges/move-many`

If `PATCH /edges/{id}` moves an end of an edge whose type lets the end that stays hold more than one edge, then the server MUST answer `400 validation_error`.

**Reason:** there is no one edge to replace, and moving one of several would be a guess. `about` is such a type, and so is `parent-of` where its to item moves.

**Tests:** `compliance/edge-move.test.ts › refuses to move an end of a type that holds many at the end that stays, or both ends at once`.

### `edges/move-both-ends`

If `PATCH /edges/{id}` names both a `from_id` and a `to_id` that differ from the edge's, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/edge-move.test.ts › refuses to move an end of a type that holds many at the end that stays, or both ends at once`.

### `edges/move-refusal-field`

If `PATCH /edges/{id}` refuses a move with `400 validation_error`, then the server MUST name the moved field in `details.errors[0].path`.

**Tests:** `device/fidelity.test.ts › matches the refusal of a second parent, a parent moved in one step, and each refusal of a move`.

### `edges/move-refused-unchanged`

If `PATCH /edges/{id}` refuses a move, then the server MUST leave the edge as it was.

**Tests:** `compliance/edge-move.test.ts › refuses a move onto an end that already holds its one edge, and moves nothing`, `› refuses a move that would close a cycle, and moves nothing`, `› refuses a move of an edge whose end that stays is in the bin, as its create is refused`, `› refuses a stale version with the edge as it stands, and moves nothing`.

## Deleting an edge

### `edges/delete`

When `DELETE /edges/{id}` names an edge the key may write, with no `version` or `from_version` other than the current one, the server MUST answer `200` with `ok: true`.

**Tests:** `correctness/edges/edges-crud.test.ts › deleteEdge removes the edge; subsequent list excludes it`.

### `edges/delete-stale`

If `DELETE /edges/{id}` names a `version` other than the edge's current one, whether lower or higher, then the server MUST answer `409 version_conflict`.

**Reason:** a caller that decided to delete an edge from what it read does not delete what another writer has changed since.

**Tests:** `compliance/edge-refusals.test.ts › refuses a delete naming a version other than the current one, lower or higher, and keeps the edge, where the current one deletes it`.

### `edges/delete-stale-answer`

When `DELETE /edges/{id}` answers `409 version_conflict` for its `version`, the server MUST carry the `error` and, beside it, `current` holding the edge as it stands.

**Tests:** `compliance/edge-refusals.test.ts › refuses a delete naming a version other than the current one, lower or higher, and keeps the edge, where the current one deletes it`.

### `edges/delete-stale-keeps`

If `DELETE /edges/{id}` is refused `409 version_conflict`, then the server MUST leave the edge as it was.

**Tests:** `compliance/edge-refusals.test.ts › refuses a delete naming a version other than the current one, lower or higher, and keeps the edge, where the current one deletes it`, `compliance/edge-refusals.test.ts › asks for write on the edge type before it judges a stale version, and judges the edge's version before the from item's`.

### `edges/delete-version-current`

When `DELETE /edges/{id}` names an edge the key may write by its current `version`, with no `from_version` other than the current one, the server MUST delete the edge.

**Tests:** `compliance/edge-refusals.test.ts › refuses a delete naming a version other than the current one, lower or higher, and keeps the edge, where the current one deletes it`.

### `edges/delete-version-invalid`

If `DELETE /edges/{id}` names a `version` that is not a whole number of 0 or more, then the server MUST answer `400 validation_error` with `details.field` `version`.

**Tests:** `compliance/edge-refusals.test.ts › refuses a delete naming a version that is not a whole number of 0 or more, and keeps the edge`.

### `edges/delete-order`

When `DELETE /edges/{id}` meets more than one of the answers this chapter and `versions/edge-from-exact` give it, the server MUST give the first in this order: a query parameter the operation does not take, or a malformed `version` or `from_version`; an edge the key may not read; no write on the from item's type; no write on the edge type; a stale `version`; a stale `from_version`.

**Tests:** `compliance/edge-refusals.test.ts › asks for write on the edge type before it judges a stale version, and judges the edge's version before the from item's`.

### `edges/delete-gone`

When `DELETE /edges/{id}` answers `200`, the server MUST NOT list the edge on any later listing.

**Tests:** `correctness/edges/edges-crud.test.ts › deleteEdge removes the edge; subsequent list excludes it`.

### `edges/delete-announced`

When `DELETE /edges/{id}` removes an edge, the server MUST announce `edge.deleted`.

**Tests:** `compliance/edge-events.test.ts › SSE delivers edge.created and edge.deleted`.

### `edges/delete-missing`

When `DELETE /edges/{id}` finds no edge the credential may read, including one another request deleted first, the server MUST answer `404 edge_not_found`.

**Reason:** a second `200` for one edge would report a delete that did not happen.

**Tests:** `compliance/edge-events.test.ts › answers deletes of one edge after the first 404, and announces it once`.

### `edges/delete-missing-silent`

When `DELETE /edges/{id}` answers `404 edge_not_found`, the server MUST NOT announce an event for it.

**Reason:** a second `edge.deleted` for one edge would tell a subscriber of a delete that did not happen.

**Tests:** `compliance/edge-events.test.ts › answers deletes of one edge after the first 404, and announces it once`.

### `edges/delete-missing-no-audit`

When `DELETE /edges/{id}` answers `404 edge_not_found`, the server MUST NOT write an audit record for it.

**Tests:** `compliance/edge-events.test.ts › answers a delete of an edge the key cannot read 404 edge_not_found and writes no audit record, where a delete it can read writes one`.

## Bulk writes

### `edges/bulk-answer`

When the server accepts a `POST /edges/bulk` page, the server MUST answer `200` with `counts` of `created`, `updated`, `skipped` and `errored` entries and one `results` entry for each entry sent, in the order sent, each with its `index` and its `outcome`.

**Tests:** `compliance/edges-bulk.test.ts › creates edges in bulk and returns per-edge outcomes`.

### `edges/bulk-result-id`

When the server reports a `POST /edges/bulk` entry `created`, `updated` or `skipped`, the server MUST give the `id` of the edge the entry wrote or matched.

**Tests:** `compliance/edges-bulk.test.ts › creates edges in bulk and returns per-edge outcomes`, `› matches an entry to the edge an earlier entry of the same request wrote`.

### `edges/bulk-entry-cap`

If a `POST /edges/bulk` page holds more than 5,000 entries, then the server MUST answer `400 validation_error` with `details.cap` 5000 and `details.provided`.

**Tests:** `compliance/edges-bulk.test.ts › takes a page of 5,000 entries and refuses one of 5,001`.

### `edges/bulk-undeclared-key`

If a `POST /edges/bulk` body carries a top-level key the operation does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields`.

**Reason:** a misspelled `atomic` would otherwise be dropped and the page written under the default.

**Tests:** `compliance/edges-bulk.test.ts › refuses a page or an entry carrying a key the operation does not declare, naming each one`.

### `edges/bulk-entry-undeclared-key`

If a `POST /edges/bulk` entry carries a key the operation does not declare, then the server MUST refuse that entry as `validation_error` naming each such key in the entry's own `details.unknown_body_fields`.

**Reason:** the entry is a create or an update, refused as `POST /edges` refuses one, and refused as an entry so that `atomic` decides what happens to the rest of the page.

**Tests:** `compliance/edges-bulk.test.ts › refuses a page or an entry carrying a key the operation does not declare, naming each one`.

### `edges/bulk-empty`

When `POST /edges/bulk` names an empty `edges` list, the server MUST answer `200` with zero `counts` and no `results`.

**Tests:** `compliance/edges-bulk.test.ts › answers an empty edges list with 200 and no results`.

### `edges/bulk-atomic-default`

When `POST /edges/bulk` names no `atomic`, the server MUST judge the page as `atomic: true`.

**Tests:** `compliance/edges-bulk.test.ts › writes nothing from a page with one bad entry when atomic is left out`, `› refuses a reused edge id here as the single door does, and says what differs`.

### `edges/bulk-upsert`

When a `POST /edges/bulk` entry under `mode: upsert`, the default, names a triple an edge holds and no `version` or that edge's current one, the server MUST merge the entry's `properties` over that edge's.

**Tests:** `compliance/edges-bulk.test.ts › upsert mode merges properties in place on duplicate triples`, `› answers an entry repeating a held edge id and triple as updated, or skipped under create_only, and a skipped entry writes nothing`.

### `edges/bulk-upsert-updated`

When a `POST /edges/bulk` entry under `mode: upsert` merges into an edge, the server MUST report the entry `updated` with that edge's `id`.

**Tests:** `compliance/edges-bulk.test.ts › upsert mode merges properties in place on duplicate triples`, `› answers an entry repeating a held edge id and triple as updated, or skipped under create_only, and a skipped entry writes nothing`.

### `edges/bulk-version-stale`

If a `POST /edges/bulk` entry under `mode: upsert` names a triple an edge holds and a `version` other than that edge's current one, then the server MUST refuse the entry `version_conflict`, as `errored` on the entry under `atomic: false` and as `details.code` of a `409` rollback under `atomic: true`.

**Tests:** `compliance/edges-bulk-version.test.ts › reports a stale version as errored with version_conflict under atomic false`, `› rolls the page back with a 409 whose details.code is version_conflict under atomic true`, `› updates an entry that names the current version`.

### `edges/bulk-version-created`

When a `POST /edges/bulk` entry names a `version` and a triple that no edge holds, the server MUST create the edge at version 1 and report the entry `created`.

**Reason:** a `version` is the version of a held edge the entry is based on, so where no edge is held it asks nothing.

**Tests:** `compliance/edges-bulk-version.test.ts › creates an entry that names a version and a triple no edge holds, at version 1, under upsert and create_only`.

### `edges/bulk-match-unregistered`

When a `POST /edges/bulk` entry under `mode: upsert` names a triple that an edge of an edge type no longer registered holds, the server MUST report the entry `updated`.

**Tests:** `compliance/edges-bulk-version.test.ts › answers updated for an entry whose triple an edge of a force-deleted type holds`.

### `edges/bulk-upsert-merge`

When a `POST /edges/bulk` entry merges `properties` over an edge, the server MUST give each key the entry names its value whole, a nested object included, and leave each key it names none for as it was.

**Tests:** `compliance/edges-bulk.test.ts › upsert mode merges properties in place on duplicate triples`.

### `edges/bulk-create-only`

When a `POST /edges/bulk` entry under `mode: create_only` names a triple an edge holds, the server MUST report the entry `skipped` with `reason: "duplicate_edge"` and the `id` of the edge held.

**Reason:** the closed list of `reason` values is `items/bulk-reason`.

**Tests:** `compliance/edges-bulk.test.ts › create_only surfaces duplicates as skipped with reason duplicate_edge`, `› matches an entry to the edge an earlier entry of the same request wrote`, `compliance/edges-bulk-version.test.ts › skips an entry naming a held triple as duplicate_edge under create_only, whatever version it names`.

### `edges/bulk-skipped-writes-nothing`

When the server reports a `POST /edges/bulk` entry `skipped`, the server MUST NOT write it.

**Tests:** `compliance/edges-bulk.test.ts › answers an entry repeating a held edge id and triple as updated, or skipped under create_only, and a skipped entry writes nothing`.

### `edges/bulk-repeat-id`

When a `POST /edges/bulk` entry names an `id` that an edge the key may read holds, the triple of that edge, and no `version` or that edge's current one, the server MUST judge the entry as it judges any entry naming that triple, reporting it `updated` under `upsert` and `skipped` under `create_only`.

**Reason:** `POST /edges` answers the same repeat with `acknowledged: true` and writes nothing (`edges/id-repeat`), and a bulk entry does not, because it is matched by its triple.

**Tests:** `compliance/edges-bulk.test.ts › answers an entry repeating a held edge id and triple as updated, or skipped under create_only, and a skipped entry writes nothing`.

### `edges/bulk-match-earlier`

When a `POST /edges/bulk` entry names a triple that an earlier entry of the same page wrote, the server MUST judge the entry as one naming a triple an edge holds.

**Tests:** `compliance/edges-bulk.test.ts › matches an entry to the edge an earlier entry of the same request wrote`.

### `edges/bulk-match-race`

When a `POST /edges/bulk` entry names a triple that another request wrote after the page began, the server MUST judge the entry as one naming a triple an edge holds.

**Reason:** one triple is one edge, so the answer for a repeated triple does not depend on whether the edge was written before the request began.

**Tests:** `compliance/edge-races.test.ts › stores one edge when two bulk pages carry the same triple`.

### `edges/bulk-atomic`

If an entry of a `POST /edges/bulk` page under `atomic: true` is refused, then the server MUST answer `bulk_atomic_rollback`.

**Tests:** `compliance/edges-bulk.test.ts › atomic=true rolls back the whole batch on validation error`, `› atomic=true rolls back a batch naming an item that does not exist`, `› gates bulk edges per type and edge permission`.

### `edges/bulk-atomic-writes-nothing`

If an entry of a `POST /edges/bulk` page under `atomic: true` is refused, then the server MUST write no entry of the page.

**Tests:** `compliance/edges-bulk.test.ts › atomic=true rolls back the whole batch on validation error`, `› atomic=true rolls back a batch naming an item that does not exist`, `correctness/edges/edges-cycle.test.ts › refuses an atomic page that proposes an edge and its reverse together, and writes neither`.

### `edges/bulk-atomic-undeclared-first`

When a `POST /edges/bulk` page under `atomic: true` holds an entry with a key the operation does not declare, the server MUST answer the rollback for the first such entry before it judges any entry's ids, types or the edges it holds.

**Reason:** the same as `items/bulk-atomic-undeclared-first`: the shape of a request is judged before anything it names.

**Tests:** `compliance/edges-bulk.test.ts › judges an undeclared key under atomic before any other entry refusal, and each entry alone without it`.

### `edges/bulk-atomic-gates-first`

When a `POST /edges/bulk` page under `atomic: true` holds no entry with a key the operation does not declare, and holds an entry with a malformed id, or one whose from item type or edge type the key may not write, the server MUST answer the rollback for the first such entry before it judges any entry against the edges it holds.

**Reason:** the same as `items/bulk-atomic-gates-first`: a page the key may not write is refused whole, whatever else it holds.

**Tests:** `compliance/edges-bulk-version.test.ts › refuses an atomic page for an entry the key may not write before a stale entry ahead of it`.

### `edges/bulk-atomic-details`

When the server answers `bulk_atomic_rollback` to a `POST /edges/bulk` page, the server MUST name in `details.code` and `details.index` the code and the position of the entry it refused.

**Tests:** `correctness/edges/edges-cardinality.test.ts › refuses a second edge at a held end in a POST /edges/bulk entry, as an errored entry or a rollback`, `correctness/edges/edges-cycle.test.ts › refuses a POST /edges/bulk entry that closes a cycle, as an errored entry or a rollback`, `compliance/edge-types.test.ts › names the property an in-folder refusal rests on, on an edge update, a bulk entry and an inline edge`.

### `edges/bulk-atomic-status`

When the server answers `bulk_atomic_rollback` to a `POST /edges/bulk` page, the server MUST answer it with the status the refused entry's code carries on its own operation, such as `404` for an end that is not there and `409` for an id another edge holds.

**Reason:** the status tells the caller what to do next, as `items/bulk-atomic-status` states for items.

**Tests:** `compliance/edges-bulk.test.ts › atomic=true rolls back a batch naming an item that does not exist`, `› refuses a reused edge id here as the single door does, and says what differs`, `› gates bulk edges per type and edge permission`, `› atomic=true rolls back the whole batch on validation error`.

### `edges/bulk-answers-reads`

While a `POST /edges/bulk` page is being written, the server MUST answer a read that arrives without waiting for the page to end.

**Reason:** the same as `items/bulk-answers-reads`: a long page does not take the instance away from its other callers.

**Tests:** `compliance/bulk-page-answers-others.test.ts › answers a read while an atomic edges page is written`.

### `edges/bulk-best-effort`

If an entry of a `POST /edges/bulk` page under `atomic: false` is refused, then the server MUST report it `errored` with its `error.code` and `error.details`.

**Tests:** `compliance/edges-bulk.test.ts › atomic=false collects errors and continues`, `correctness/edges/edges-cardinality.test.ts › refuses a second edge at a held end in a POST /edges/bulk entry, as an errored entry or a rollback`, `correctness/edges/edges-type-constraints.test.ts › refuses an end of the wrong type in a POST /edges/bulk entry, on the entry's error or inside the rollback`.

### `edges/bulk-best-effort-others`

When the server refuses an entry of a `POST /edges/bulk` page under `atomic: false`, the server MUST still write the page's other entries.

**Tests:** `compliance/edges-bulk.test.ts › atomic=false collects errors and continues`, `correctness/edges/edges-type-constraints.test.ts › refuses an end of the wrong type in a POST /edges/bulk entry, on the entry's error or inside the rollback`.

### `edges/bulk-errored-writes-nothing`

When the server reports a `POST /edges/bulk` entry `errored` without `error.details.write_outcome: "unknown"`, the server MUST NOT have written its edge.

**Tests:** `correctness/edges/edges-cycle.test.ts › refuses a POST /edges/bulk entry that closes a cycle, as an errored entry or a rollback`.

### `edges/bulk-unknown-type`

If an entry of a `POST /edges/bulk` page under `atomic: false` names an edge type nothing registered and a triple no edge holds, and the key's edge map grants write on that name, then the server MUST report the entry `errored` with `edge_type_not_found`.

**Tests:** `compliance/edges-bulk.test.ts › unknown edge_type lands as errored in non-atomic mode`.

### `edges/bulk-outcome-unknown`

If the server cannot confirm whether a `POST /edges/bulk` page under `atomic: false` committed, then the server MUST report each entry the page wrote `errored` with `error.details.write_outcome: "unknown"`, counted under `errored` alone, in a `200` answer.

**Reason:** the caller cannot take any of those entries as written or not, and `POST /edges/bulk` honors no `Idempotency-Key`, so a page sent again is run again.

**Tests:** `compliance/write-faults.test.ts › reports each entry of an edge page the same way`.

## Edges written with an item

### `edges/inline-create`

When `POST /items` names `edges`, the server MUST create the item and, for each edge type named, an outbound edge from it to each to item listed.

**Tests:** `correctness/edges/edges-crud.test.ts › POST /items with edges creates item + edges atomically`.

### `edges/inline-create-answer`

When `POST /items` creates edges it names in `edges`, the server MUST answer the item with those edges in `item.edges`.

**Tests:** `correctness/edges/edges-crud.test.ts › POST /items with edges creates item + edges atomically`.

### `edges/inline-refused-no-item`

If `POST /items` names an inline edge the server refuses, then the server MUST NOT create the item.

**Tests:** `correctness/edges/edges-cardinality.test.ts › refuses an inline edge to an end a one-to-one or one-to-many type holds, and one set naming two ends of a one-to-one type, on POST /items`.

### `edges/inline-empty-list`

When `PATCH /items/{id}` names an empty list for an edge type under `edges`, the server MUST delete every outbound edge of that type from the item.

**Reason:** replacing the edges of a type is `items/update-inline-edges`, and an empty list replaces them with none.

**Tests:** `correctness/edges/edges-crud.test.ts › PATCH /items with an edge list replaces that type's edges, an empty list removes them, and a type not named stays`.

## The edges a write read

`PATCH /items/{id}` may name, under `read_edges`, the outbound edges of each edge type it replaces as the writer read them, each by its `id` and `version`, and by the `fingerprint` the writer read with that version where it holds one. So may `POST /items` and an entry of `POST /items/bulk`, which replace the edges of an item they resolve in the same way (`items/update-inline-edges`). An item's version does not count its edges (`versions/update-edges-only`), so this is how a writer that replaces a list of edges learns that another writer changed it.

### `edges/inline-read-stale`

If `PATCH /items/{id}` names a list under `read_edges` for an edge type, and the item's outbound edges of that type are not the same set, by `id` and `version`, as the edges listed, then the server MUST answer `409 version_conflict` with the item now in `current`, whatever `conflict` the request names and whether or not the write would change the item or its edges.

**Reason:** an edge another writer added, removed, moved or changed since the read would otherwise be replaced unseen. A write that would change nothing is refused too, so a writer is always told that the list it read is gone. An edge named at two versions is two entries of the set, and the item holds one of them at most.

**Tests:** `compliance/edge-inline-read.test.ts › refuses the write when another writer added an edge since the read, and changes nothing`, `› refuses the write when another writer removed an edge since the read, and changes nothing`, `› refuses the write when another writer moved an edge since the read, and changes nothing`, `› refuses the write when another writer changed an edge's properties since the read, and changes nothing`, `› lands an empty list named as read against an item with no edges of the type, and refuses it once the item holds one`, `› refuses a stale read where the write would otherwise change nothing`, `› refuses an edge named at two versions as read, and lands one named twice at its version`, `› answers a stale edge set named as read before a collision, and under conflict=auto`.

### `edges/inline-read-stale-keeps`

If the server refuses `PATCH /items/{id}` under `edges/inline-read-stale`, then the server MUST NOT change the item, its version or any of its edges.

**Tests:** `compliance/edge-inline-read.test.ts › refuses the write when another writer added an edge since the read, and changes nothing`, `› refuses the write when another writer removed an edge since the read, and changes nothing`, `› refuses the write when another writer moved an edge since the read, and changes nothing`, `› refuses the write when another writer changed an edge's properties since the read, and changes nothing`.

### `edges/inline-read-stale-silent`

If the server refuses `PATCH /items/{id}` under `edges/inline-read-stale`, then the server MUST NOT announce an event for the item or its edges.

**Tests:** `compliance/edge-inline-read.test.ts › announces nothing for the refused write, and announces the same write once its read is current`.

### `edges/inline-read-match`

When `PATCH /items/{id}` names under `read_edges`, for each edge type it lists there, the same set of edges as the item's outbound edges of that type, by `id` and `version`, whatever their order and however often one is named, the server MUST write the update as it writes one that names no `read_edges`.

**Tests:** `compliance/edge-inline-read.test.ts › replaces the edges when the edges named as read are the item's, in any order`, `› lands an empty list named as read against an item with no edges of the type, and refuses it once the item holds one`, `› refuses a stale read where the write would otherwise change nothing`, `› refuses an edge named at two versions as read, and lands one named twice at its version`.

### `edges/inline-read-unreplaced`

If `PATCH /items/{id}` or `POST /items` names under `read_edges` an edge type it does not name under `edges`, then the server MUST answer `400 validation_error` with `read_edges.<edge type>` in `details.field`.

**Reason:** the edges read guard only a list the write replaces, and a type the write leaves as it stands has nothing to guard.

**Tests:** `compliance/edge-inline-read.test.ts › refuses an edge type named as read that the write does not replace, with 400 validation_error naming it`, `compliance/edge-inline-read-upsert.test.ts › refuses read_edges on POST /items that is malformed or names an edge type it does not replace, with 400 validation_error`.

### `edges/inline-read-malformed`

If `PATCH /items/{id}` or `POST /items` names `read_edges` that is not an object whose every value is a list of objects, each holding only an `id` that is a string, a `version` that is a whole number of at least 1 and, where it holds one, a `fingerprint` in the form `versions/fingerprint-form` gives, then the server MUST answer `400 validation_error` with a `details.field` that starts with `read_edges`.

**Tests:** `compliance/edge-inline-read.test.ts › refuses read_edges that is not an object of lists of edges named by id and version, with 400 validation_error`, `compliance/edge-inline-read-upsert.test.ts › refuses read_edges on POST /items that is malformed or names an edge type it does not replace, with 400 validation_error`.

### `edges/inline-read-upsert-stale`

If `POST /items` without `mode: create_only` resolves an item out of the bin by its natural key and names a list under `read_edges` for an edge type, and the item's outbound edges of that type are not the same set, by `id` and `version`, as the edges listed, then the server MUST answer `409 version_conflict` with the item now in `current`, whether or not the write would change the item or its edges.

**Reason:** the write replaces the edges of each type it names, as `PATCH /items/{id}` does (`edges/inline-read-stale`). A write that resolves an item in the bin, or that resolves one under `mode: create_only`, writes nothing to it, so its edges are not compared (`edges/inline-read-upsert-unwritten`).

**Tests:** `compliance/edge-inline-read-upsert.test.ts › refuses an upsert by natural key whose read edges are stale, and lands it once they are current`, `› refuses a stale read where the upsert would otherwise change nothing`.

### `edges/inline-read-bulk-stale`

If an entry of `POST /items/bulk` under `mode: upsert` resolves an item out of the bin and names a list under `read_edges` for an edge type, and the item's outbound edges of that type are not the same set, by `id` and `version`, as the edges listed, then the server MUST refuse that entry `version_conflict`.

**Reason:** the server compares the edges in the transaction that writes the entry. Under `atomic: false` the refusal is that entry's error and the other entries are written, and under `atomic: true` it rolls the page back (`items/bulk-atomic`). An entry that resolves an item in the bin (`items/bulk-trashed`), or that resolves one under `mode: create_only` (`items/bulk-create-only`, `items/bulk-create-only-id`), writes nothing to it, so it is not compared (`edges/inline-read-bulk-unwritten`). An entry that would leave the item unchanged is compared.

**Tests:** `compliance/edge-inline-read-upsert.test.ts › refuses only the bulk entries whose read edges are stale, and writes the others`, `› rolls an atomic bulk page back for one entry whose read edges are stale`.

### `edges/inline-read-expired`

When `POST /items` creates an item under `items/natural-key-expired`, the server MUST do so whatever `read_edges` names.

**Reason:** `read_edges` names the edges the writer read of the item in the bin, which the new item does not hold.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › creates the item whatever version and edges the write read of the binned one`.

### `edges/inline-read-upsert-unwritten`

If `POST /items` names a list under `read_edges` that is not the item's edges, and it resolves an item by a natural key that resolves an item in the bin (`items/natural-key-trashed`), by `mode: create_only` and a natural key that resolves an item (`items/create-only-source`), or by an `id` that an item holds and no natural key that resolves an item (`items/create-repeat`, `items/create-only-id`), then the server MUST answer as it answers the same write without `read_edges`.

**Reason:** a write that changes nothing has no edges to replace unseen, so a stale read has nothing to protect.

**Tests:** `compliance/edge-inline-read-upsert.test.ts › acknowledges an upsert by natural key that resolves an item in the bin, whatever its read edges name`, `› answers an upsert naming create_only that resolves an item item_exists, whatever its read edges name`, `› acknowledges a create naming the id of an item, and answers one naming create_only item_exists, whatever its read edges name`.

### `edges/inline-read-bulk-unwritten`

If an entry of `POST /items/bulk` under `mode: upsert` resolves an item in the bin, or under `mode: create_only` resolves an item, and it names a list under `read_edges` that is not the item's edges, then the server MUST report that entry as it reports the same entry without `read_edges` (`items/bulk-trashed`, `items/bulk-create-only`, `items/bulk-create-only-id`).

**Tests:** `compliance/edge-inline-read-upsert.test.ts › skips a bulk entry that resolves an item in the bin as trashed, whatever its read edges name`, `› skips a bulk entry naming create_only that resolves an item as duplicate_source, whatever its read edges name`, `› skips a bulk entry naming create_only that names the id of an item as duplicate_id, whatever its read edges name`.

### `edges/inline-read-upsert-keeps`

If the server refuses `POST /items` under `edges/inline-read-upsert-stale`, or an entry of `POST /items/bulk` under `edges/inline-read-bulk-stale`, then the server MUST NOT change the item, its version or any of its edges.

**Tests:** `compliance/edge-inline-read-upsert.test.ts › refuses an upsert by natural key whose read edges are stale, and lands it once they are current`, `› refuses only the bulk entries whose read edges are stale, and writes the others`.

### `edges/inline-read-upsert-match`

When `POST /items` resolves an item by its natural key, or an entry of `POST /items/bulk` resolves an existing item, and it names under `read_edges`, for each edge type it lists there, the same set of edges as the item's outbound edges of that type, by `id` and `version`, whatever their order and however often one is named, the server MUST write it as it writes one that names no `read_edges`.

**Tests:** `compliance/edge-inline-read-upsert.test.ts › refuses an upsert by natural key whose read edges are stale, and lands it once they are current`, `› refuses only the bulk entries whose read edges are stale, and writes the others`.

### `edges/inline-read-create-stale`

If `POST /items` or an entry of `POST /items/bulk` would create an item and names a list under `read_edges` that holds an edge, then the server MUST refuse it `version_conflict` and create no item and no edge.

**Reason:** an item being created has no edges, so a writer that names edges as read read an item that is not this one. The tags a bulk entry reads are judged the same way (`items/bulk-read-tags-stale`).

**Tests:** `compliance/edge-inline-read-upsert.test.ts › refuses read edges on a write that creates the item, and creates it when each list is empty`, `› refuses read edges on a bulk entry that creates the item, and creates it when each list is empty`.

### `edges/inline-read-create-match`

When `POST /items` or an entry of `POST /items/bulk` creates an item and names under `read_edges` only empty lists, the server MUST create the item as it creates one that names no `read_edges`.

**Tests:** `compliance/edge-inline-read-upsert.test.ts › refuses read edges on a write that creates the item, and creates it when each list is empty`, `› refuses read edges on a bulk entry that creates the item, and creates it when each list is empty`.

### `edges/inline-read-bulk-invalid`

If an entry of `POST /items/bulk` names `read_edges` that is malformed (`edges/inline-read-malformed`) or names an edge type it does not name under `edges` (`edges/inline-read-unreplaced`), then the server MUST refuse that entry `validation_error` with `read_edges` at the start of `details.field`.

**Tests:** `compliance/edge-inline-read-upsert.test.ts › refuses a bulk entry whose read_edges is malformed or names an edge type it does not replace, and writes the others`.

### `edges/inline-read-fingerprint`

If a write that takes `read_edges` names there an edge by its `id`, the `version` the edge holds and a `fingerprint` other than the edge's, then the server MUST answer it as `edges/inline-read-stale` answers a set of edges that differs from the one named, with what that refusal keeps and announces.

**Reason:** a server restored to an earlier point can hold an edge under the same `id` and `version` with other properties or another end, and a set compared by `id` and `version` alone would replace it unseen. An entry that names no `fingerprint` is compared by `id` and `version`, as `edges/inline-read-stale` gives. The rule holds on every write that takes `read_edges`.

**Tests:** `compliance/edge-inline-read.test.ts › refuses a write naming an edge under read_edges at the version it holds with another fingerprint as a set that differs, and takes one naming each edge's own`.

## Endpoint types

An edge type's `from_type_constraints` and `to_type_constraints` each hold `*`, a type identifier or `role:<name>`.

### `edges/endpoint-from`

If `POST /edges` names a from item whose type the edge type's `from_type_constraints` do not admit, then the server MUST answer `400 edge_constraint_violation` with `details` naming the `edge_type`, the `from_type` and the types `allowed`.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › refuses an end of the wrong type on POST /edges, naming the type and the types allowed`, `› non-matching from item type rejected`.

### `edges/endpoint-to`

If `POST /edges` names a to item whose type the edge type's `to_type_constraints` do not admit, then the server MUST answer `400 edge_constraint_violation` with `details` naming the `edge_type`, the `to_type` and the types `allowed`.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › refuses an end of the wrong type on POST /edges, naming the type and the types allowed`, `› non-matching to item type rejected`.

### `edges/endpoint-unregistered`

If `POST /edges` names an end whose item type is not registered, and the edge type's constraint list for that end is not empty and does not hold `*`, then the server MUST answer `400 edge_constraint_violation`.

**Reason:** the type's parent and roles are not known, so the list cannot be judged and the write fails closed. A restore keeps such an edge as the archive holds it (`archive/restore-edges-end-unregistered`).

**Tests:** `compliance/restore-edges-constraint-types.test.ts › keeps an edge whose from constraint names the deleted type, and still refuses a registered end the constraint does not admit`.

### `edges/endpoint-bulk`

If an entry of `POST /edges/bulk` names an end of a type the edge type does not admit, then the server MUST refuse the entry `edge_constraint_violation` with the `details` `POST /edges` gives, as `error` on the entry under `atomic: false` and as `details.details` of the rollback under `atomic: true`.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › refuses an end of the wrong type in a POST /edges/bulk entry, on the entry's error or inside the rollback`.

### `edges/endpoint-inline`

If `POST /items` names an inline edge whose new item or to item is of a type the edge type does not admit, then the server MUST answer `400 edge_constraint_violation` with the `details` `POST /edges` gives.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › refuses an inline edge whose new item or to item is of the wrong type on POST /items`.

### `edges/endpoint-subtype`

When a constraint of an edge type names a type, the server MUST admit an item of any subtype of it.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › inheritance-aware: constraint accepts inheriting child type`, `› from / to type constraints: matching types accepted`.

## Cardinality

A cardinality says how many edges of one type an end holds: `one-to-one` lets each from item and each to item hold one, `one-to-many` each to item one, `many-to-one` each from item one, and `many-to-many` any number.

### `edges/card-to-held`

If `POST /edges` names a to item that already holds an inbound edge of the edge type, and the type is `one-to-many` or `one-to-one`, then the server MUST answer `400 edge_constraint_violation` with `details.constraint` `cardinality` and the `edge_type` and `to_id`.

**Reason:** a child has one parent at any depth, and a successor has one predecessor.

**Tests:** `correctness/edges/edges-cardinality.test.ts › parent-of is one-parent-per-child: second parent rejected`, `› parent-of deep nesting respects the one-parent-per-child rule at depth`, `› supersedes is one-to-one: rejects second inbound to same to item`, `› refuses a second edge at a one-to-one or one-to-many end on POST /edges, and a many-to-many type takes it`.

### `edges/card-from-held`

If `POST /edges` names a from item that already holds an outbound edge of the edge type, and the type is `many-to-one` or `one-to-one`, then the server MUST answer `400 edge_constraint_violation` with `details.constraint` `cardinality` and the `edge_type` and `from_id`.

**Tests:** `correctness/edges/edges-cardinality.test.ts › in-thread is many-to-one: a from item can only join one thread`, `› supersedes is one-to-one: rejects second outbound from same from item`, `› refuses a second edge at a one-to-one or one-to-many end on POST /edges, and a many-to-many type takes it`.

### `edges/card-excerpt-of`

If `POST /edges` names an `excerpt-of` edge from a from item that already holds one, then the server MUST answer `400 edge_constraint_violation` with `details.constraint` `cardinality`.

**Reason:** an excerpt is taken from one item, while an item may have many excerpts, so `excerpt-of` is `many-to-one` (`edges/card-from-held`).

**Tests:** `correctness/edges/edges-excerpt-of.test.ts › is many-to-one: an item has many excerpts and an excerpt is taken from one item`.

### `edges/card-many`

When `POST /edges` names an end that already holds edges of a `many-to-many` type, the server MUST take the edge.

**Tests:** `correctness/edges/edges-cardinality.test.ts › many-to-many edge types accept multiple edges`, `› refuses a second edge at a one-to-one or one-to-many end on POST /edges, and a many-to-many type takes it`.

### `edges/card-bulk`

If an entry of `POST /edges/bulk` names a triple no edge holds and an end that already holds an edge of a `one-to-one`, `one-to-many` or `many-to-one` type at that end, including one an earlier entry of the page wrote, then the server MUST refuse the entry `edge_constraint_violation` with `details.constraint` `cardinality`, as `error` on the entry under `atomic: false` and as `details.details` of the rollback under `atomic: true`.

**Tests:** `correctness/edges/edges-cardinality.test.ts › refuses a second edge at a held end in a POST /edges/bulk entry, as an errored entry or a rollback`.

### `edges/card-inline`

If `POST /items` names inline edges that give an end a second edge of a `one-to-one`, `one-to-many` or `many-to-one` type, then the server MUST answer `400 edge_constraint_violation` with `details.constraint` `cardinality`.

**Tests:** `correctness/edges/edges-cardinality.test.ts › refuses an inline edge to an end a one-to-one or one-to-many type holds, and one set naming two ends of a one-to-one type, on POST /items`.

### `edges/card-hidden`

If `POST /edges` names a to item of a `one-to-many` or `one-to-one` type that already holds an inbound edge from a from item the key may not read, then the server MUST refuse it `400 edge_constraint_violation` with `details` naming only the edge type, the to item the key named, the constraint and the `log_head` of `edges/create-refused-log-head`.

**Reason:** a limit accepted: every cardinality check counts the edges the key cannot see, so the one-parent rule stays whole. The refusal can reveal that something hidden exists, never its id or type; its log head is no more than the head the key's own copy stream names.

**Tests:** `compliance/edge-hidden-limits.test.ts › refuses a second parent the key cannot see, naming only the child`, `› refuses a successor the key cannot see on a one-to-one type, naming only the to item`.

## Cycles

### `edges/cycle`

If `POST /edges` names a `parent-of` or `supersedes` edge that would close a cycle, directly or through other edges of the type, then the server MUST answer `400 edge_cycle`.

**Tests:** `correctness/edges/edges-cycle.test.ts › parent-of direct cycle: A→B then B→A rejected`, `› parent-of deep cycle: A→B→C then C→A rejected`, `› supersedes direct cycle: A→B then B→A rejected`, `› supersedes deep cycle: A→B→C then C→A rejected`.

### `edges/cycle-self-loop`

If `POST /edges` names the same item as `from_id` and `to_id`, then the server MUST answer `400 edge_cycle`, on every edge type.

**Reason:** a self-loop is the shortest cycle, so one edge closes it and the type is not walked.

**Tests:** `correctness/edges/edges-cycle.test.ts › self-loop rejected: A→A on parent-of`, `› self-loop rejected: A→A on about`.

### `edges/cycle-bulk`

If an entry of `POST /edges/bulk` names a `parent-of` or `supersedes` edge that would close a cycle through other edges of the type, then the server MUST refuse the entry `edge_cycle` naming the `edge_type`, `from_id` and `to_id`, as `error` on the entry under `atomic: false` and as `details.details` of the rollback under `atomic: true`.

**Tests:** `correctness/edges/edges-cycle.test.ts › refuses a POST /edges/bulk entry that closes a cycle, as an errored entry or a rollback`.

### `edges/cycle-atomic-page`

If a `POST /edges/bulk` page under `atomic: true` proposes a `parent-of` or `supersedes` edge and its reverse together, then the server MUST answer `bulk_atomic_rollback` with `details.code` `edge_cycle`.

**Tests:** `correctness/edges/edges-cycle.test.ts › refuses an atomic page that proposes an edge and its reverse together, and writes neither`.

### `edges/cycle-hidden`

If `POST /edges` names a `parent-of` edge that closes a cycle only through an edge from a from item the key may not read, then the server MUST refuse it `400 edge_cycle` with `details` naming only the edge type, the two ends the key named and the `log_head` of `edges/create-refused-log-head`.

**Reason:** a limit accepted: the cycle check reads every edge, so an acyclic graph stays whole. The refusal can reveal that something hidden exists, never its id or type; its log head is no more than the head the key's own copy stream names.

**Tests:** `compliance/edge-hidden-limits.test.ts › refuses an edge that closes a cycle only through an edge the key cannot see, naming only its own ends`.

## The folder and collection edge types

### `edges/types-in-folder`

When a credential sends `GET /edge-types`, the server MUST list `in-folder` as `many-to-many`, from any type to `system.folder`, with `cascade_on_delete` `orphan`, `written_from` `none`, no `reverse_name`, and a `path` and a `form` of type `object` in its `property_schema`.

**Reason:** `in-folder` places an item in a folder, and its `path` is the file's path relative to the folder's root (`items/folder-create`, `folder-files/placement-path`). Its `form` says how the file writes its frontmatter, so a directory that never had the file writes it the same way (`folder-files/form-written`). No file writes the edge (`folder-files/placement-not-document`), so it names no end.

**Tests:** `compliance/edge-types.test.ts › ships in-folder from any item to a system.folder, carrying its path and its form`.

### `edges/folder-to`

If `POST /edges` names an `in-folder` edge to an item that is not a `system.folder`, then the server MUST answer `400 edge_constraint_violation`.

**Tests:** `compliance/edge-types.test.ts › writes an in-folder edge from a key holding the from item's type, the edge type and read on system.folder, and writing nothing of it`.

### `edges/folder-path`

If `POST /edges` names an `in-folder` edge with no `path`, or a `path` that is empty, over 1024 characters, absolute, drive-absolute, holds a backslash or a NUL, holds a `..` name or names its root, then the server MUST answer `400 invalid_properties` with `details.errors[0].path` `/properties/path`.

**Tests:** `compliance/edge-types.test.ts › refuses an in-folder path that is missing or leaves the folder, and any other property, on every door that writes one`.

### `edges/folder-other-property`

If `POST /edges` names an `in-folder` edge with a property other than `path` and `form`, then the server MUST answer `400 invalid_properties` with `details.errors[0].path` naming `/properties/` and that property.

**Tests:** `compliance/edge-types.test.ts › refuses an in-folder path that is missing or leaves the folder, and any other property, on every door that writes one`.

### `edges/folder-form`

If `POST /edges`, `PATCH /edges/{id}` or an entry of `POST /edges/bulk` would leave an `in-folder` edge with a `form` that is not a JSON object, then the server MUST refuse it `invalid_properties` with `details.errors[0].path` `/properties/form`.

**Reason:** a device reads the `form` as an object of keys and styles. The server checks only that it is an object: a device ignores a form it cannot read and writes the file as it would with no form.

**Tests:** `compliance/edge-types.test.ts › keeps an in-folder form beside its path, and refuses one that is not an object, on every door that writes one`.

### `edges/folder-form-kept`

When a credential writes an `in-folder` edge whose `form` is an object, the server MUST answer that `form`, as sent, on each read of the edge until a later write to the edge names another `form`.

**Tests:** `compliance/edge-types.test.ts › keeps an in-folder form beside its path, and refuses one that is not an object, on every door that writes one`.

### `edges/folder-update`

If `PATCH /edges/{id}` would leave an `in-folder` edge, judged on the properties as they would stand after the merge, with no valid `path` or with a property other than `path` and `form`, then the server MUST answer `400 invalid_properties` with `details.errors[0].path` naming the property.

**Tests:** `compliance/edge-types.test.ts › names the property an in-folder refusal rests on, on an edge update, a bulk entry and an inline edge`.

### `edges/folder-bulk`

If an entry of `POST /edges/bulk` would leave an `in-folder` edge, created or merged, with no valid `path` or with a property other than `path` and `form`, then the server MUST refuse the entry `invalid_properties` with `details.errors[0].path` naming the property, as `error` on the entry under `atomic: false` and as `details.details` of the rollback under `atomic: true`.

**Tests:** `compliance/edge-types.test.ts › names the property an in-folder refusal rests on, on an edge update, a bulk entry and an inline edge`.

### `edges/folder-inline`

If `POST /items` or `PATCH /items/{id}` names an inline `in-folder` edge to a to item the item has no `in-folder` edge to, then the server MUST answer `400 invalid_properties` with `details.errors[0].path` `/edges/in-folder` and its `message` starting `path: `.

**Reason:** an inline edge carries no properties, so the `path` an `in-folder` edge requires is what it lacks.

**Tests:** `compliance/edge-types.test.ts › names the property an in-folder refusal rests on, on an edge update, a bulk entry and an inline edge`, `correctness/edges/edges-crud.test.ts › PATCH /items keeps a held edge whose type requires properties, and still refuses a new to item without them`.

### `edges/folder-revoked`

If `POST /edges` names an `in-folder` edge to a revoked folder, then the server MUST answer `400 edge_constraint_violation` with `details.constraint` `revoked`.

**Tests:** `compliance/edge-types.test.ts › refuses a new placement in a revoked folder with edge_constraint_violation, and keeps the ones it held`.

### `edges/folder-revoked-keeps`

While a folder is revoked, the server MUST keep the `in-folder` edges it held when it was revoked.

**Tests:** `compliance/edge-types.test.ts › refuses a new placement in a revoked folder with edge_constraint_violation, and keeps the ones it held`.

### `edges/folder-place`

When a key holding write on an item's type, write on `in-folder` and read on `system.folder` sends `POST /edges` for the item and a folder, the server MUST create the edge.

**Reason:** the folder item stays refused to every operation that would write it (`items/system-types`, `items/folder-grant`).

**Tests:** `compliance/edge-types.test.ts › writes an in-folder edge from a key holding the from item's type, the edge type and read on system.folder, and writing nothing of it`.

### `edges/folder-blind`

If a key without read on `system.folder` sends `POST /edges` for an `in-folder` edge, then the server MUST answer `404 item_not_found` for the folder.

**Tests:** `compliance/edge-types.test.ts › writes an in-folder edge from a key holding the from item's type, the edge type and read on system.folder, and writing nothing of it`.

### `edges/collection-to`

If `POST /edges` names an `in-collection` edge to a to item whose type does not play the `container` role, declared or inherited, then the server MUST answer `400 edge_constraint_violation`.

**Reason:** `in-collection` constrains its to item by role rather than by type, so a publisher's registered type that plays `container`, as declared or inherited, is a to item too; the shipped `core.collection`, `core.media.album` and `core.media.series` declare it.

**Tests:** `compliance/edge-permissions.test.ts › $name answers an unreadable to item as a missing one, whatever its type`.

### `edges/collection-no-nesting`

If `POST /edges` names an `in-collection` edge from a from item whose type plays the `container` role, declared or inherited, then the server MUST answer `400 edge_constraint_violation` with `details.constraint` `nesting`, naming the `from_id` and `from_type`.

**Reason:** a container holds items, never other containers, and `parent-of` is for hierarchy.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › in-collection refuses a from item that is itself a container, as nesting`.

### `edges/collection-no-nesting-others`

If an entry of `POST /edges/bulk`, or `POST /items` with an inline edge, names an `in-collection` edge from a from item whose type plays the `container` role, declared or inherited, then the server MUST refuse it `edge_constraint_violation` with `details.constraint` `nesting`.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › in-collection refuses a from item that is itself a container, as nesting`.

## Moving an item that holds edges

A move to another type keeps every edge at the item, so the server holds each one to the type the item enters, as it would hold a new edge. A move is any write that changes an item's type: `PATCH /items/{id}` with `retype`, a `POST /items/bulk` entry with `retype` whether it names the item by `id` or by `source` and `source_id`, and each item a `POST /types/{id}/move` job moves.

### `edges/retype-endpoint`

If a move names a type that the constraint of an edge at the item does not admit on the item's side, then the server MUST refuse that item's move `edge_constraint_violation` with `details` naming the `edge_type`, the `from_type` or `to_type` the item would take, and the types `allowed`, and leave the item as it was.

**Reason:** an edge the server would refuse to write must not come to stand by a move, whichever door makes it. The refusal names the item's own side alone, since the writer may not be able to read the other end. A move job reports the refused item among its `errors` and goes on with the others, as it does for any item it cannot move.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › refuses a move into a type an edge at the item does not admit, on either side`, `› refuses a natural-key upsert and a type move job that would move an item out of what its edges admit`.

### `edges/retype-nesting`

If a move names a type that the `to_type_constraints` of a `flat` edge type admit, and the item is the from item of an edge of that type, then the server MUST refuse that item's move `edge_constraint_violation` with `details.constraint` `nesting`, naming the `from_id` and `from_type`, and leave the item as it was.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › refuses a move that makes a collection member a container, as nesting`, `› refuses a natural-key upsert and a type move job that would move an item out of what its edges admit`.

### `edges/retype-replaced-edges`

When a move also sends inline `edges` that replace the item's outbound edges of an edge type, the server MUST hold to the type the item enters only the outbound edges of that type the write keeps, and not those it removes (`edges/retype-endpoint` and `edges/retype-nesting`).

**Reason:** an owner can move an item out of what its edges admit by removing those edges in the same write, with no moment where the item holds an edge its type does not admit. Inbound edges are written at the other end and stay held.

**Tests:** `correctness/edges/edges-type-constraints.test.ts › moves an item whose edges the same write removes, on PATCH and on a bulk entry`.

## Deleting an item that holds edges

### `edges/cascade-parent-of`

When `DELETE /items/{id}` names an item that holds outbound `parent-of` edges, the server MUST move into the bin the to items of those edges.

**Reason:** the cascade across every depth and operation is `items/trash-cascade`, and what a restore brings back is `items/restore-cascade`.

**Tests:** `correctness/edges/edges-cascade.test.ts › deleting a parent-of parent cascades to children`.

### `edges/cascade-custom`

When `DELETE /items/{id}` names an item that holds outbound edges of a registered type whose `cascade_on_delete` is `cascade`, the server MUST move into the bin the to items of those edges.

**Tests:** `correctness/edges/edges-cascade.test.ts › custom edge-type with cascade_on_delete=cascade cascades on from item delete`.

### `edges/orphan-shipped`

When `DELETE /items/{id}` names an item that holds an edge of a shipped type whose `cascade_on_delete` is `orphan`, the server MUST leave the other end of the edge active.

**Reason:** the edge stays while its item is in the bin. What a `with-hosts` edge takes is `edges/parts-trash`, and it takes nothing from the host when its part is deleted.

**Tests:** `correctness/edges/edges-cascade.test.ts › supersedes defaults to orphan: deleting head leaves predecessor intact`, `› about defaults to orphan: deleting the from item leaves the to item intact`, `› references defaults to orphan: deleting the referenced to item leaves the from item intact`, `› attached-to takes nothing from the attachment's side: deleting the attachment leaves the host intact`.

### `edges/orphan-delete`

While an edge's type is not registered, when `DELETE /items/{id}` names an item at one end of the edge, the server MUST leave the other end of the edge active.

**Reason:** the cascade of an edge is the `cascade_on_delete` of its registration (`edges/cascade-custom`), and an edge with no registration has none. The edge stays while its item is in the bin, as an edge of an `orphan` type does (`edges/orphan-shipped`).

**Tests:** `compliance/restore-edges-unregistered.test.ts › keeps the edge as the archive holds it, reads it as the origin does, and restores its own export again`.

### `edges/orphan-delete-unblocked`

While an edge's type is not registered, the server MUST NOT refuse `DELETE /items/{id}` for an item at either end because of the edge.

**Reason:** an edge blocks a delete by the `cascade_on_delete` of its registration (`edges/block-named`), and an edge with no registration has none.

**Tests:** `compliance/restore-edges-unregistered.test.ts › keeps the edge as the archive holds it, reads it as the origin does, and restores its own export again`.

### `edges/block-named`

If `DELETE /items/{id}`, a transition into the bin or `POST /items/trash-named` is refused `400 edge_constraint_violation` for `block` edges whose edge type and both ends the key may read, then the server MUST name each of them in `details.blocking_edges`, wherever it stands among what the request would move.

**Reason:** which edge types block is the registration's `cascade_on_delete`, and the refusal itself is `items/trash-blocked`.

**Tests:** `correctness/edges/edges-cascade.test.ts › custom edge-type with cascade_on_delete=block refuses from item delete while edges exist`, `› names every blocking edge in the cascade, not only the first it meets`, `› names every blocking edge in the cascade on a transition into the bin, as a delete does`, `compliance/edge-hidden-limits.test.ts › counts the edge without naming it, where a key that reads the type is told which`, `compliance/trash-named.test.ts › refuses the whole request for a block edge on either end, and between two named items`.

### `edges/block-hidden-left-out`

If a delete is refused by a `block` edge whose edge type or whose either end the key may not read, then the server MUST leave that edge out of `details.blocking_edges` and out of the count its message gives.

**Reason:** the refusal can reveal that something hidden holds the item, never its id or type. Which edges a refusal names is `items/trash-blocked-names`.

**Tests:** `compliance/edge-hidden-limits.test.ts › refuses a delete held by a blocking edge it cannot see, naming no hidden id`, `› counts the edge without naming it, where a key that reads the type is told which`.

### `edges/block-hidden-refuses`

If a `block` edge that the key may not read holds an item, then the server MUST still refuse the delete `400 edge_constraint_violation`.

**Tests:** `compliance/edge-hidden-limits.test.ts › refuses a delete held by a blocking edge it cannot see, naming no hidden id`, `› counts the edge without naming it, where a key that reads the type is told which`.

### `edges/block-no-count`

If a delete is refused by `block` edges the key may not read and by none it may, then the server MUST give a message that states no count.

**Tests:** `compliance/edge-hidden-limits.test.ts › refuses a delete held by a blocking edge it cannot see, naming no hidden id`, `› counts the edge without naming it, where a key that reads the type is told which`.

### `edges/purge-not-blocked`

The server MUST NOT refuse `POST /items/{id}/purge` for an item that a `block` edge holds.

**Reason:** a purge deletes the edges on both ends of the item, and a cascade does not reach it (`items/purge-edges`).

**Tests:** `correctness/edges/edges-cascade.test.ts › purges an item held by a block edge, taking its edges on both ends`.

### `edges/cascade-hidden-children`

When a key deletes an item it may write, the server MUST move into the bin the `parent-of` children of the item whose types the key may not read.

**Reason:** a limit accepted: a delete takes the children whatever their types. A key adds a child of an item only when it may write the item's type (`edges/write-cascade-to`).

**Tests:** `compliance/edge-hidden-limits.test.ts › trashes a hidden child with the parent the key deletes`.

### `edges/cascade-hidden-unnamed`

When a key deletes an item whose `parent-of` children include children whose types it may not read, the server MUST NOT name those children in its answer.

**Tests:** `compliance/edge-hidden-limits.test.ts › trashes a hidden child with the parent the key deletes`.

## A recording's transcript

A transcript, what is said in a recording, is an item of its own: a `core.file` holding a WebVTT file, with `mime_type` `text/vtt`, so the times of its lines are kept. A `derived-from` edge runs from the transcript to its recording, a `core.file.audio`. No type holds a field for it.

### `edges/transcript-alone`

The server MUST take a `core.file` item with `mime_type` `text/vtt` that has no `derived-from` edge.

**Reason:** an import may bring transcripts without their recordings.

**Tests:** `compliance/transcripts.test.ts › takes a transcript with no recording, and one linked to its recording`.

### `edges/transcript-kept`

When the recording at the other end of a transcript's `derived-from` edge is deleted or purged, the server MUST leave the transcript active.

**Reason:** the words stand without the sound, and a person who deletes a recording has not asked to lose them. `derived-from` orphans the other end (`edges/orphan-shipped`), and a purge takes the edge with the recording (`items/purge-edges`).

**Tests:** `compliance/transcripts.test.ts › keeps a transcript active when its recording is deleted and purged`.

### `edges/transcript-guidance`

The server MUST ship `core.file` and `core.file.audio` with guidance that names `text/vtt` and `derived-from` as how a transcript is kept.

**Reason:** an agent saving a transcript reads the type's guidance, so every app and agent keeps it the same way.

**Tests:** `compliance/transcripts.test.ts › ships core.file and core.file.audio with guidance for a transcript`.

## Parts and their hosts

An edge type whose `cascade_on_delete` is `with-hosts`, shipped or registered, makes its from item a part and its to item that part's host. A part goes to the bin when its last host does, unless `POST /items/trash-named` moved that host there (`items/trash-named`), and comes back with any of them. A part whose hosts are all in the bin stays a part in the bin only while it went there with them.

### `edges/parts-trash`

When `DELETE /items/{id}`, a transition into the bin or a bulk transition into the bin moves items into the bin, the server MUST also move into the bin each item out of the bin that is the from item of a `with-hosts` edge and whose `with-hosts` to items are then all in the bin, at every depth, together with what the `cascade` edges of each such item take.

**Reason:** a comment, a reply to it, an attached file and an excerpt are kept with the item they belong to, and a person who bins the item does not want them left behind in lists.

**Tests:** `correctness/edges/edges-parts.test.ts › stays out while one host is out, goes with the last, and comes back with any`, `› takes a reply with the comment it answers, at every depth, and the part's own children`, `› takes the parts a transition into the bin takes, and brings them back on a transition out`, `› takes a part on a bulk transition into the bin and brings it back on one out`, `› takes a part two hosts share on a bulk transition into the bin that matches both`, `› treats a registered edge type that declares with-hosts as a shipped one`, `correctness/edges/edges-excerpt-of.test.ts › goes to the bin with its source at every depth, comes back with it and is purged with it`.

### `edges/parts-trash-together`

When `POST /items/trash` names several items, the server MUST judge each part's `with-hosts` to items against every named item and what each takes, so that a part whose to items are all named, taken or in the bin goes to the bin with them.

**Reason:** a file attached to two items that are trashed together belongs with them, and trashing the named items one at a time in a plan judged per item would leave it out of the preview and its digest while the trash took it.

**Tests:** `correctness/edges/edges-parts.test.ts › plans a part two named hosts share in the preview, its digest and the trash alike`.

### `edges/parts-trash-named`

When `POST /items/trash` names a part whose `with-hosts` to items that trash all moves into the bin or finds there, with at least one it moves, the server MUST move the part into the bin with its hosts, as if the part were not named, and mark it as `edges/parts-trash-marked` says.

**Reason:** a person who selects a note and its comments together means to bin the note with them, and a restore of the note must bring them back as it would had only the note been selected.

**Tests:** `correctness/edges/edges-parts.test.ts › sends a part named with all its hosts to the bin with them, and one with a host left out on its own`, `› sends a reply named with the comment it answers to the bin with that comment`.

### `edges/parts-trash-named-alone`

When `POST /items/trash` names a part with a `with-hosts` to item that the trash leaves out of the bin, the server MUST move the part into the bin on its own.

**Tests:** `correctness/edges/edges-parts.test.ts › sends a part named with all its hosts to the bin with them, and one with a host left out on its own`.

### `edges/parts-trash-binned-left`

When a trash, a late part or a restore reaches an item that is already where it would move it, the server MUST NOT announce `item.trashed` or `item.restored` for that item or change its trash record.

**Reason:** a child put in the bin on its own before its parent became a part keeps the record of its own trash, so a restore of the host leaves it where the person put it.

**Tests:** `compliance/cascade-marks.test.ts › announces item.trashed and item.restored for a late part and its child, and nothing for a child already in the bin, on the late edge, the restore or a delete, whose mark stays its own`.

### `edges/parts-trash-kept`

While an item is the from item of a `with-hosts` edge whose to item is out of the bin, the server MUST NOT move the item into the bin because another of its hosts goes to the bin.

**Tests:** `correctness/edges/edges-parts.test.ts › stays out while one host is out, goes with the last, and comes back with any`, `› names the parts a trash would take in its preview`.

### `edges/parts-trash-marked`

When the server moves a part into the bin with its hosts, the server MUST mark the part with `trashed_by_cascade` `true` and with `trashed_with` naming the host whose trash took it, on the item and on its `item.trashed` frame.

**Tests:** `correctness/edges/edges-parts.test.ts › stays out while one host is out, goes with the last, and comes back with any`, `› takes a reply with the comment it answers, at every depth, and the part's own children`, `compliance/cascade-marks.test.ts › marks a part's item.trashed, item.restored and item.purged with its host, and the edge the host's purge took`.

### `edges/parts-restore`

When `POST /items/{id}/restore`, a transition out of the bin or a bulk transition out of the bin brings an item back, the server MUST also bring back each item in the bin, at every depth, that went to the bin with its hosts and has a `with-hosts` to item out of the bin again.

**Reason:** a comment restored on its own brings back the replies its host's trash took, because the replies went with their hosts, not with the item restored. The state each part comes back to is `items/restore-state`.

**Tests:** `correctness/edges/edges-parts.test.ts › stays out while one host is out, goes with the last, and comes back with any`, `› brings back with a comment restored on its own the replies its host's trash took`, `› takes the parts a transition into the bin takes, and brings them back on a transition out`, `› takes a part on a bulk transition into the bin and brings it back on one out`, `correctness/edges/edges-excerpt-of.test.ts › goes to the bin with its source at every depth, comes back with it and is purged with it`.

### `edges/parts-restore-marked`

When the server brings a part back with a host, the server MUST name that host in `restored_with` on the part's `item.restored` frame.

**Tests:** `compliance/cascade-marks.test.ts › marks a part's item.trashed, item.restored and item.purged with its host, and the edge the host's purge took`.

### `edges/parts-restore-own`

The server MUST NOT bring an item back from the bin because one of its hosts comes back, while the item went to the bin on its own or with a `cascade` edge.

**Tests:** `correctness/edges/edges-parts.test.ts › does not bring back with its host a part trashed on its own`, `correctness/edges/edges-excerpt-of.test.ts › stays in the bin when it went there before its source, through the source's restore and purge`.

### `edges/parts-unlink`

When `DELETE /edges/{id}` deletes an edge of a `with-hosts` type, the server MUST NOT move either end of the edge into the bin, even when the from item is left with only hosts in the bin.

**Reason:** removing an attachment's edge keeps the file as an item of its own, which must never bin it.

**Tests:** `correctness/edges/edges-parts.test.ts › bins nothing when an edge is removed, even the last to a host out of the bin`.

### `edges/parts-archive`

When a transition archives a host, the server MUST NOT change the state of the host's parts.

**Tests:** `correctness/edges/edges-parts.test.ts › changes nothing when a host is archived`.

### `edges/write-archived`

When `POST /edges`, an entry of `POST /edges/bulk`, `PATCH /edges/{id}`, `DELETE /edges/{id}` or the `edges` of `POST /items` or `PATCH /items/{id}` names an archived item at either end of the edge, the server MUST apply the write as it applies it with an active item there.

**Reason:** an app can keep linking and unlinking an item a person archived.

**Tests:** `correctness/archived-writes.test.ts › take POST /edges, PATCH /edges/{id} and DELETE /edges/{id} with the archived item at either end, as they do with an active item`, `› take an entry of POST /edges/bulk that creates, changes or replays an edge under create_only with the archived item at either end, as they do with an active item`, `› take the edges of POST /items and of PATCH /items/{id}, with the archived item the one that is written or the one the edge names, as they do with an active item`.

### `edges/parts-late-accepted`

When `POST /edges`, an entry of `POST /edges/bulk`, `PATCH /edges/{id}` or the `edges` of `POST /items` or `PATCH /items/{id}` names an edge of a `with-hosts` type whose from item is out of the bin and whose to item is in the bin, the server MUST write the edge.

**Reason:** a comment or a file written offline can sync after its host went to the bin, and refusing it would drop what the person made.

**Tests:** `correctness/edges/edges-parts.test.ts › is accepted to a host in the bin and goes to the bin in the same write`, `› arriving later, as an offline write syncs, behaves the same at every door`, `correctness/edges/edges-excerpt-of.test.ts › goes to the bin when it is linked to a source already there`.

### `edges/parts-late-binned`

When the server writes an edge of a `with-hosts` type whose to item is in the bin and the from item then has no `with-hosts` to item out of the bin, the server MUST move the from item into the bin, with its hosts, in the same write, marked `trashed_with` that to item.

**Tests:** `correctness/edges/edges-parts.test.ts › is accepted to a host in the bin and goes to the bin in the same write`, `› arriving later, as an offline write syncs, behaves the same at every door`, `› stays out of the bin while it has a host out of the bin`, `correctness/edges/edges-excerpt-of.test.ts › goes to the bin when it is linked to a source already there`.

### `edges/parts-purge`

When `POST /items/{id}/purge`, a bulk purge or the `trash-purge` job purges an item, the server MUST also purge each item in the bin that went there with its hosts and has no `with-hosts` edge left, at every depth, whatever its own time in the bin.

**Tests:** `correctness/edges/edges-parts.test.ts › purges a part it leaves with no host, at every depth`, `› counts a part a bulk purge took with its host, and is not refused for it`, `compliance/housekeeping-retention.test.ts › purges a part with the host that took it, however recently, and leaves one trashed on its own`, `correctness/edges/edges-excerpt-of.test.ts › goes to the bin with its source at every depth, comes back with it and is purged with it`.

### `edges/parts-purge-hidden`

When a key purges an item, the server MUST also purge each part of it that `edges/parts-purge` names, whatever types the key may read or write.

**Reason:** a limit accepted, as a delete takes children whatever their types (`edges/cascade-hidden-children`), so a purge never leaves in the bin a part with no host.

**Tests:** `compliance/edge-hidden-limits.test.ts › purges a part of a type the key cannot write with the host it purges, naming it nowhere`.

### `edges/parts-purge-kept`

When the server purges a host, the server MUST NOT purge a part that still holds a `with-hosts` edge, or a part that went to the bin on its own.

**Reason:** a part trashed on its own waits for its own purge or the bin's expiry; a part with another host in the bin comes back with that host's restore.

**Tests:** `correctness/edges/edges-parts.test.ts › keeps a part whose other host is in the bin, which a restore of that host brings back`, `› leaves in the bin a part trashed on its own`, `compliance/housekeeping-retention.test.ts › purges a part with the host that took it, however recently, and leaves one trashed on its own`, `correctness/edges/edges-excerpt-of.test.ts › stays in the bin when it went there before its source, through the source's restore and purge`.

### `edges/parts-purge-marked`

When the server purges a part with its host, the server MUST name the host in `purged_with` on the `edge.deleted` frame of each edge the host's purge took, and in `trashed_with` on the part's `item.purged` frame.

**Tests:** `compliance/cascade-marks.test.ts › marks a part's item.trashed, item.restored and item.purged with its host, and the edge the host's purge took`.

### `edges/parts-cycle`

If `POST /edges` names an edge of a `with-hosts` type that would close a cycle through `with-hosts` edges of any type, then the server MUST answer `400 edge_cycle`.

**Reason:** a part that is its own host, through any chain, could never go to the bin with its hosts or come back with them.

**Tests:** `correctness/edges/edges-parts.test.ts › is refused across attached-to and comments-on`.

### `edges/parts-preview`

When `POST /items/trash-preview` names items, the server MUST list in the `takes` of each named item each part beneath it that trashing the named items together would take with its hosts.

**Tests:** `correctness/edges/edges-parts.test.ts › names the parts a trash would take in its preview`, `› plans a part two named hosts share in the preview, its digest and the trash alike`.

### `edges/parts-hidden`

When a key moves into the bin or brings back an item, the server MUST apply the parts rules over every host and part, whatever types the key may read.

**Reason:** a limit accepted, as a delete takes children whatever their types (`edges/cascade-hidden-children`).

**Tests:** `compliance/edge-hidden-limits.test.ts › takes and brings back a part whose other host is hidden and in the bin, naming no hidden item`, `› keeps a part whose hidden host is out of the bin, naming it nowhere`, `› takes and brings back a hidden part with the host the key trashes, naming it nowhere`.

### `edges/parts-hidden-unnamed`

When a key moves into the bin, brings back or previews an item, the server MUST NOT name in its answer a part or a host whose type the key may not read.

**Tests:** `compliance/edge-hidden-limits.test.ts › takes and brings back a part whose other host is hidden and in the bin, naming no hidden item`, `› keeps a part whose hidden host is out of the bin, naming it nowhere`, `› takes and brings back a hidden part with the host the key trashes, naming it nowhere`.

## Edge types

Where one registration meets more than one rule of this section, `edges/types-register-order` says which answer it gets.

### `edges/types-register-order`

When `POST /edge-types` meets more than one of the answers this chapter gives it, the server MUST give the first in this order: a key without `metadata.edge_types:write`; a missing field; a shipped `id`; an `id` that is not an edge type identifier; an `id` or `reverse_name` the key's edge map does not grant; `extends`; a key the edge type does not define; an `id` a registered edge type holds; write on the items that `edges/types-register-cascade-to` or `edges/types-register-hosts-from` asks for.

**Tests:** `compliance/edge-types.test.ts › refuses a key without metadata.edge_types:write before it answers a shipped id`, `› answers a shipped id as a conflict before it refuses extends`, `› answers a shipped id as a conflict before it asks the key's edge map`, `› refuses an id that is not an edge type identifier before it asks the key's edge map`, `› refuses an id the key's edge map does not grant before it refuses extends`, `› refuses extends before a key the edge type does not define`, `› refuses a key the edge type does not define before it answers an id a registered edge type holds`, `compliance/edge-cascade-to.test.ts › answers an id a registered edge type holds as a conflict before it asks for write on the stored to items`.

### `edges/types-register-cascade-to`

If a key sends `POST /edge-types` for an edge type whose `cascade_on_delete` is `cascade`, and a stored edge of that `id` has a to item whose type the key may not write, then the server MUST answer `403 type_not_permitted` and register nothing.

**Reason:** the registration makes every one of those edges a cascading edge, which `edges/write-cascade-to` asks write on the to item's type for.

**Tests:** `compliance/edge-cascade-to.test.ts › refuses a registration over a stored edge to a type the key may not write, without naming the type`, `› registers a cascading edge type over stored edges whose to items the key may write`.

### `edges/types-register-hosts-from`

If a key sends `POST /edge-types` for an edge type whose `cascade_on_delete` is `with-hosts`, and a stored edge of that `id` has a from item whose type the key may not write, then the server MUST answer `403 type_not_permitted` and register nothing.

**Reason:** the registration makes the from item of every one of those edges a part, which goes to the bin with its hosts (`edges/parts-trash`). Drawing such an edge needs write on its from item (`edges/write-from-type`).

**Tests:** `compliance/edge-cascade-to.test.ts › refuses a registration that would send a stored edge's from item, of a type the key may not write, to the bin with its hosts, without naming the type`, `› registers an edge type whose from items go with their hosts over stored edges from items the key may write, and draws one from its own item to an item it may only read`.

### `edges/types-register-cascade-unnamed`

When the server refuses `POST /edge-types` under `edges/types-register-cascade-to` or `edges/types-register-hosts-from`, the server MUST NOT name in its answer the item the key may not write or that item's type.

**Reason:** it can be an item whose type the key may not read.

**Tests:** `compliance/edge-cascade-to.test.ts › refuses a registration over a stored edge to a type the key may not write, without naming the type`, `› refuses a registration that would send a stored edge's from item, of a type the key may not write, to the bin with its hosts, without naming the type`.

### `edges/types-shipped`

When a credential sends `GET /edge-types`, the server MUST list the eleven shipped edge types `about`, `parent-of`, `in-thread`, `attached-to`, `comments-on`, `derived-from`, `excerpt-of`, `supersedes`, `references`, `in-collection` and `in-folder`.

**Tests:** `compliance/edge-types.test.ts › lists the shipped edge types and a registered one`.

### `edges/types-shipped-cardinality`

When a credential sends `GET /edge-types`, the server MUST list `parent-of` as `one-to-many`, `in-thread`, `comments-on` and `excerpt-of` as `many-to-one`, `supersedes` as `one-to-one` and the other six shipped types as `many-to-many`.

**Tests:** `device/fidelity.test.ts › matches the edge types a working copy holds and a folder reads its frontmatter lines by`, `compliance/edge-types.test.ts › core-first resolution: edge_type="about" always routes to core semantics`.

### `edges/types-shipped-cascade`

When a credential sends `GET /edge-types`, the server MUST list `parent-of` with `cascade_on_delete` `cascade`, `attached-to`, `comments-on` and `excerpt-of` with `with-hosts`, and the other seven shipped types with `orphan`.

**Tests:** `device/fidelity.test.ts › matches the edge types a working copy holds and a folder reads its frontmatter lines by`.

### `edges/types-in-collection`

When a credential sends `GET /edge-types`, the server MUST list `in-collection` with the to constraint `role:container`.

**Tests:** `device/fidelity.test.ts › matches the edge types a working copy holds and a folder reads its frontmatter lines by`.

### `edges/types-shipped-labels`

When a credential sends `GET /edge-types`, the server MUST list each shipped edge type with the `label` and `reverse_label` of the table above.

**Reason:** a shipped label names the from end and its reverse label the to end, such as `Children` on `parent-of` and `Parent` read from the child. An app shows them as the two headings of one relationship.

**Tests:** `compliance/edge-types.test.ts › lists a label and a reverse label on every shipped edge type`, `device/fidelity.test.ts › matches the edge types a working copy holds and a folder reads its frontmatter lines by`.

### `edges/types-shipped-label-case`

When a credential sends `GET /edge-types`, the server MUST list each shipped edge type with a `label` and a `reverse_label` whose every word starts with a capital letter.

**Reason:** an app shows an edge heading beside a field label, and a field label capitalizes every word, such as `End Time Zone`.

**Tests:** `compliance/edge-types.test.ts › lists every shipped edge type label and reverse label in title case`.

### `edges/types-reverse-names`

When a credential sends `GET /edge-types`, the server MUST list `reverse_name` `child-of` on `parent-of` and `has-attachment` on `attached-to`, and none on `references`.

**Reason:** the name an edge goes by read from its to item.

**Tests:** `compliance/edge-types.test.ts › lists the reverse names the shipped edge types declare`.

### `edges/types-written-at`

When a credential sends `GET /edge-types`, the server MUST list `written_from` `to` on `parent-of`, `from` on `attached-to` and `references`, and `none` on `in-folder`.

**Reason:** `written_from` is the end whose file writes the edge in a folder, and a child names its parent (`folder-documents/edge-writing-end`). `none` says no file writes the edge, as for a file's placement.

**Tests:** `compliance/edge-types.test.ts › lists the end whose file writes each shipped edge type`, `› ships in-folder from any item to a system.folder, carrying its path and its form`.

### `edges/types-list`

When a credential sends `GET /edge-types`, the server MUST list every registered edge type with its `cardinality`, beside the shipped ones.

**Reason:** the registry is open to every credential (`types/registry-open`).

**Tests:** `compliance/edge-types.test.ts › lists the shipped edge types and a registered one`, `compliance/unreadable-type-filter.test.ts › lists every type and edge type to a key that reads two types`.

### `edges/types-list-whole`

When a credential sends `GET /edge-types`, the server MUST answer `data` with the whole list and `next_cursor` `null`.

**Tests:** `compliance/edge-types.test.ts › answers the edge type list as the whole list, with a null next_cursor`.

### `edges/types-counts`

When a credential whose type map or mapping reaches a type sends `GET /edge-types?include=counts`, the server MUST give each edge type the credential's edge map lets it read a `count` equal to the number of edges that paging `GET /edges?edge_type=<id>` to its end, with no other filter, answers the credential at the same moment.

**Reason:** an app shows how much each edge type is used without paging every edge. The count follows the listing, so it takes in the edges of items in the bin (`edges/list-bin`) and leaves out an edge whose from item the credential cannot read.

**Tests:** `compliance/edge-type-counts.test.ts › counts for each edge type the edges a full paging of the listing answers the same credential, the bin's included`, `compliance/edge-type-counts.test.ts › lists and counts the edges of its own items with an empty type map`.

### `edges/types-counts-unreadable`

When a credential sends `GET /edge-types?include=counts`, the server MUST NOT give a `count` on an edge type the credential's edge map does not let it read.

**Tests:** `compliance/edge-type-counts.test.ts › counts for each edge type the edges a full paging of the listing answers the same credential, the bin's included`.

### `edges/types-counts-no-type`

If a credential whose type map and mapping reach no type sends `GET /edge-types?include=counts`, then the server MUST answer the list with no `count`.

**Reason:** its edge listing is refused (`edges/list-no-type`), so there is no number to give, while the registry stays open to it (`types/registry-open`).

**Tests:** `compliance/edge-type-counts.test.ts › gives no count without include=counts, or to a key whose type map reaches no type`.

### `edges/types-counts-asked`

When a credential sends `GET /edge-types` without `include=counts`, the server MUST give no `count`.

**Reason:** a working copy reads the list at every refresh, and must neither wait for a count nor take each new edge for a changed catalog (`device/catalog-version-moves`).

**Tests:** `compliance/edge-type-counts.test.ts › gives no count without include=counts, or to a key whose type map reaches no type`.

### `edges/types-include-refused`

If `GET /edge-types` names in `include` a value other than `counts`, then the server MUST answer `400 validation_error` naming `include`.

**Tests:** `compliance/edge-type-counts.test.ts › refuses an include it does not take`.

### `edges/types-shipped-flag`

When the server answers an edge type, on `GET /edge-types` and on the `201` of `POST /edge-types`, the server MUST give `shipped` `true` for a shipped type and `false` for a registered one.

**Reason:** a connector tells the two apart without a list of names.

**Tests:** `compliance/edge-types.test.ts › says whether Marfa ships each edge type, on the list and on registration`.

### `edges/types-acyclic`

When the server answers an edge type, on `GET /edge-types` and on the `201` of `POST /edge-types`, the server MUST give `acyclic` `true` for an edge type it refuses to close a cycle of its own edges over more than one edge (`edges/cycle`), and `false` for every other.

**Reason:** a device judges a cycle from the catalog it holds, not from a list of edge type names. The cycle a `with-hosts` edge may not close runs through edges of every `with-hosts` type (`edges/parts-cycle`), so a device reads it from `cascade_on_delete`.

**Tests:** `compliance/edge-types.test.ts › says which edge types refuse a cycle and which refuse nesting, on the list and on registration`.

### `edges/types-flat`

When the server answers an edge type, on `GET /edge-types` and on the `201` of `POST /edge-types`, the server MUST give `flat` `true` for an edge type that refuses a from item its own `to_type_constraints` admit (`edges/collection-no-nesting`), and `false` for every other.

**Reason:** a device judges nesting from the catalog it holds, not from a list of edge type names.

**Tests:** `compliance/edge-types.test.ts › says which edge types refuse a cycle and which refuse nesting, on the list and on registration`.

### `edges/types-register`

When a key sends `POST /edge-types` with an `id` and a `cardinality` it may register and leaves `evolve_constraints` absent or `false`, the server MUST answer `201` with the edge type, bare, as `GET /edge-types` lists it.

**Tests:** `compliance/edge-types.test.ts › registers a custom edge type and answers 201`.

### `edges/types-label`

When `POST /edge-types` names no `label`, or an empty one, the server MUST give the edge type one made from the last segment of its `id`, with each hyphen and underscore made a space and each word capitalized.

**Reason:** an edge type is read by people as well as by code, and an app that listed one by its `id` alone would show a dotted identifier where a heading belongs. An item type is labelled the same way (`types/label`), so the two registrations read alike.

**Tests:** `compliance/edge-types.test.ts › makes the label of a registered edge type from its identifier when it names none or an empty one`.

### `edges/types-label-kept`

When `POST /edge-types` names a non-empty `label`, the server MUST store it and answer it on every read of the edge type.

**Tests:** `compliance/edge-types.test.ts › keeps the label a registration names`.

### `edges/types-reverse-label`

When the server answers an edge type, on `GET /edge-types` and on the `201` or `200` of `POST /edge-types`, the server MUST give `reverse_label` as the type's registered reverse label, or its `label` where it registered none.

**Reason:** `reverse_label` is optional at registration, and an edge type with none names both ends alike, such as `Related to`, so an app shows one list for both directions. The listed value is read from the registration, never stored apart from it, so a later change to the `label` alone leaves no stale reverse label.

**Tests:** `compliance/edge-types.test.ts › lists the reverse label a registration names, and the label where it names none`, `› changes the labels of a registered edge type in place`.

### `edges/types-usable`

When a key registers an edge type, the server MUST accept `POST /edges` naming it.

**Tests:** `compliance/edge-types.test.ts › registered edge type is usable in POST /edges`.

### `edges/types-register-permission`

If a key without `metadata.edge_types:write` sends `POST /edge-types`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/edge-types.test.ts › a key without metadata.edge_types:write cannot register an edge type`.

### `edges/types-register-map`

If `POST /edge-types` names an `id` or a `reverse_name` that the key's own edge map leaves short of `write`, then the server MUST answer `403 edge_type_not_permitted` with `details.edge_type` naming it.

**Reason:** a registration claims both names, and one key cannot take a name another key was meant to register.

**Tests:** `compliance/edge-types.test.ts › registers only the edge type ids the key's own edge map grants write on`.

### `edges/types-register-map-scope`

When the server refuses `POST /edge-types` under `edges/types-register-map` for a name whose own write scope an app cannot be granted, because no edge type has that id, the server MUST name in `details.required_scope` the narrowest edge namespace wildcard covering the name that an app can be granted, where there is one.

**Reason:** a new edge type id or a reverse name has no scope of its own, so without the wildcard an app signed in through OAuth could not be asked for what lets it register the name.

**Tests:** `compliance/edge-types.test.ts › names the edge namespace wildcard an app can be granted when a key may not register a new edge type`.

### `edges/types-register-shipped`

If `POST /edge-types` names the `id` of a shipped edge type, then the server MUST answer `409 conflict`.

**Reason:** a shipped name always resolves to the shipped type.

**Tests:** `compliance/edge-types.test.ts › rejects a custom type whose id collides with a core edge type`.

### `edges/types-register-duplicate`

If `POST /edge-types` names the `id` of an edge type already registered and leaves `evolve_constraints` absent or `false`, then the server MUST answer `409 conflict`.

**Tests:** `compliance/edge-types.test.ts › refuses an id a registered edge type already holds with 409 conflict, and keeps the first`.

### `edges/types-register-duplicate-kept`

When the server refuses `POST /edge-types` for an `id` already registered, the server MUST leave the first registration as it was.

**Tests:** `compliance/edge-types.test.ts › refuses an id a registered edge type already holds with 409 conflict, and keeps the first`.

### `edges/types-evolve`

When a key admitted by `edges/types-register-permission` and `edges/types-register-map` sends `POST /edge-types` with `evolve_constraints: true` for a registered edge type and a definition `edges/types-evolve-safe` permits, the server MUST update its endpoint constraints and its labels in place and answer `200` with the resulting definition.

**Tests:** `compliance/edge-types.test.ts › widens endpoint constraints without rewriting held edges`, `› changes the labels of a registered edge type in place`.

### `edges/types-evolve-labels-kept`

When a constraint evolution of a registered edge type names no `label`, or an empty one, or names no `reverse_label`, the server MUST keep the stored value in its place.

**Reason:** a call that widens an endpoint says nothing of the headings, so it must not rename them. A reverse label is read from the registration (`edges/types-reverse-label`): a type that stored none keeps naming both ends by its `label`, and a caller makes a type two-way by sending a `reverse_label` equal to its `label`.

**Tests:** `compliance/edge-types.test.ts › keeps the labels of a registered edge type when an evolution names none`, `› changes the labels of a registered edge type in place`.

### `edges/types-evolve-safe`

If a constraint evolution that `edges/types-evolve-properties-judged` does not refuse removes an existing endpoint constraint token without making that endpoint unrestricted, or changes any definition member other than its endpoint constraints and its labels, then the server MUST answer `409 conflict` without changing the definition.

**Reason:** a label is a heading and no rule that an edge or a file depends on, so a key may correct it; a changed cardinality, name or property would reread edges already stored. Retaining every token preserves its subtypes and role members, including future registrations; this conservative operation does not infer equivalent constraint sets from the current type inventory. An empty constraint list and a list containing `*` both permit every type.

**Tests:** `compliance/edge-types.test.ts › refuses narrowing, structural changes, and a missing evolution target`, `› treats empty and wildcard constraint lists as unrestricted`.

### `edges/types-evolve-missing`

If `POST /edge-types` with `evolve_constraints: true` names no registered edge type, then the server MUST answer `404 edge_type_not_found` without registering it.

**Tests:** `compliance/edge-types.test.ts › refuses narrowing, structural changes, and a missing evolution target`.

### `edges/types-evolve-edges-kept`

When an endpoint constraint evolution succeeds, the server MUST preserve every stored edge of that type, including its identifier, version, timestamps and properties.

**Tests:** `compliance/edge-types.test.ts › widens endpoint constraints without rewriting held edges`.

### `edges/types-evolve-atomic`

When two `POST /edge-types` requests with `evolve_constraints: true` each add a different endpoint constraint to the same stored definition at once, the server MUST answer one `200` and the other `409 conflict`.

**Reason:** both requests were prepared from the same earlier definition, so admitting both would drop one request's addition.

**Tests:** `compliance/edge-types.test.ts › preserves an admitted addition when constraint evolutions compete`.

### `edges/types-evolve-winner-held`

When two `POST /edge-types` requests with `evolve_constraints: true` each add a different endpoint constraint to the same stored definition at once, the server MUST hold in the definition the addition of the request it answered `200`.

**Reason:** a request prepared from an earlier definition cannot remove another admitted request's additions.

**Tests:** `compliance/edge-types.test.ts › preserves an admitted addition when constraint evolutions compete`.

### `edges/types-evolve-option`

When `POST /edge-types` reads `evolve_constraints`, the server MUST treat it as operation metadata and exclude it from the stored and returned edge-type definition.

**Tests:** `compliance/edge-types.test.ts › widens endpoint constraints without rewriting held edges`.

### `edges/types-register-id`

If `POST /edge-types` names an `id` that is neither a type identifier (`types/id-grammar`) nor one segment that starts with a lowercase letter, ends with a lowercase letter or a digit, and holds only lowercase letters, digits, hyphens and underscores, then the server MUST answer `400 validation_error`.

**Reason:** single-segment names include `parent-of` and `parent_of`. Dotted names follow the same rules as type identifiers, including `types/id-reserved-scope-root`. A plugin names its edge types plainly, such as `blocks`, and the plugins repository keeps those names from clashing, so the server holds no rule of its own for them.

**Tests:** `compliance/edge-types.test.ts › refuses an id that is not an edge type identifier with 400 validation_error, and registers one that is`.

### `edges/types-register-role`

If `POST /edge-types` names in a type constraint a `role:` that is not a known role, then the server MUST answer `400 validation_error`.

**Reason:** an unknown role matches no type, so the edge type would refuse every end while reading as if it admitted a family of them.

**Tests:** `compliance/edge-types.test.ts › refuses a type constraint naming an unknown role with 400 validation_error, and takes a known one`.

### `edges/types-register-thumbnail`

If `POST /edge-types` names a property whose `type`, `items_type` or `format` is `thumbnail`, then the server MUST answer `400 validation_error`.

**Reason:** an edge carries no thumbnail, and nothing reads one from an edge.

**Tests:** `compliance/edge-types.test.ts › refuses an edge property of type thumbnail, as its type, its items type or its format, with 400 validation_error`, `compliance/thumbnails.test.ts › refuses a title or a body naming the thumbnail, and an edge property that is one`.

### `edges/types-register-property-type`

If `POST /edge-types` names a property whose `type` is neither `thumbnail` nor a field type a type's `fields` take, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/property_schema/<name>/type`.

**Reason:** the code a type's field of an unknown type gets (`types/field-grammar`).

**Tests:** `compliance/edge-types.test.ts › refuses an edge property of an unknown type with the code a type's field gets`.

### `edges/types-register-array-items`

If `POST /edge-types` names a property whose `type` is `array` and that names no `items_type`, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/property_schema/<name>/items_type`.

**Reason:** without an element type, an array accepts values of any type. Item fields also require an element type (`types/field-grammar`).

**Tests:** `compliance/edge-property-schema.test.ts › refuses an array property with no items_type, naming the property`.

### `edges/types-register-enum-values`

If `POST /edge-types` names a property whose `type` is `enum` and that names no `enum_values` or an empty list, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/property_schema/<name>/enum_values`.

**Reason:** without a list of allowed values, an enum accepts any string. Item fields also require a list of allowed values (`types/field-grammar`).

**Tests:** `compliance/edge-property-schema.test.ts › refuses an enum property with no enum_values or an empty list, naming the property`.

### `edges/types-register-enum-values-kind`

If `POST /edge-types` names `enum_values` on a property whose `type` is neither `enum` nor an `array` whose `items_type` is `enum`, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/property_schema/<name>/enum_values`.

**Reason:** a list of allowed values constrains enums and arrays of enums. The same rule applies to item fields (`types/enum-values-kind`).

**Tests:** `compliance/edge-property-schema.test.ts › refuses enum_values on a string property, naming the property`.

### `edges/types-register-items-type`

If `POST /edge-types` names a property whose `items_type` names no field type, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/property_schema/<name>/items_type`.

**Reason:** an element type that names no field type leaves the elements unchecked (`types/array-items-unnamed`), so a misspelling would turn the property's validation off without a word. A type's field is refused the same way (`types/field-grammar`).

**Tests:** `compliance/edge-property-schema.test.ts › refuses a property whose items_type names no field type, naming the property`.

### `edges/types-register-shapes-named`

If `POST /edge-types` names several properties that `edges/types-register-property-type`, `edges/types-register-array-items`, `edges/types-register-items-type`, `edges/types-register-enum-values` or `edges/types-register-enum-values-kind` refuse, then the server MUST name every such property in the `details.errors` of one answer.

**Tests:** `compliance/edge-property-schema.test.ts › refuses every property that breaks a rule in one answer`.

### `edges/types-properties-kept`

While a stored edge type holds a property that `edges/types-register-array-items`, `edges/types-register-enum-values`, `edges/types-register-enum-values-kind` or `edges/types-register-items-type` refuses, the server MUST answer a read of the edge type with the property as stored.

**Reason:** preserving the stored property lets a client read the same definition the owner can export and restore (`archive/restore-types-any-order`).

**Tests:** `compliance/restore-edge-property-shapes.test.ts › restores from an archive and reads as a registration would have stored it`.

### `edges/types-restore-properties-kept`

When `POST /restore` carries an edge type with a property that `edges/types-register-array-items`, `edges/types-register-enum-values`, `edges/types-register-enum-values-kind` or `edges/types-register-items-type` refuses, the server MUST register the edge type with the property's missing `items_type`, missing or empty `enum_values`, stray `enum_values` and unnamed `items_type` as the archive holds them.

**Reason:** an archive made by a server that took such a property must still restore, and an owner can then correct the property. The property is otherwise stored as a registration stores it (`edges/types-restore-format`): a `string` whose `format` is `url`, `email` or `date` becomes that type with no `format`, and keeps the `enum_values` it carried.

**Tests:** `compliance/restore-edge-property-shapes.test.ts › restores from an archive and reads as a registration would have stored it`.

### `edges/types-restore-property-type`

If `POST /restore` would register an edge type with a property whose `type` is not a field type a type's `fields` take, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/property_schema/<name>/type`, and register no edge type of the archive.

**Reason:** a restore refuses only this and a `format` that does not suit its property (`edges/types-restore-format-fit`), and keeps every fault `edges/types-restore-properties-kept` names.

**Tests:** `compliance/restore-edge-property-shapes.test.ts › refuses an archive whose edge type holds a property of no field type, and registers nothing`.

### `edges/types-evolve-properties-kept`

When `POST /edge-types` with `evolve_constraints` names a property exactly as the stored edge type holds it, the server MUST NOT refuse the change for that property under `edges/types-register-array-items`, `edges/types-register-enum-values`, `edges/types-register-enum-values-kind` or `edges/types-register-items-type`.

**Reason:** a stored edge type that holds such a property could otherwise never have its endpoint constraints widened. "Exactly" means the definition as sent equals the stored one, not the form a registration would store it in.

**Tests:** `compliance/restore-edge-property-shapes.test.ts › takes a change of its endpoint constraints that leaves the properties as held, and judges a property the change alters`.

### `edges/types-evolve-properties-judged`

When `POST /edge-types` with `evolve_constraints` names a property that is not exactly as the stored edge type holds it and that a registration would refuse, the server MUST answer `400 invalid_schema` naming the property, whatever else the change alters.

**Reason:** a refusal for a fault in what the request names comes before the comparison with the stored definition that gives `409 conflict` (`edges/types-evolve-safe`). A stored `url` property is not `{ "type": "integer", "format": "url" }`, which a registration refuses, though both would store as a `url`.

**Tests:** `compliance/edge-property-schema.test.ts › judges a property an evolution sends in any form but the stored one`, `compliance/restore-edge-property-shapes.test.ts › takes a change of its endpoint constraints that leaves the properties as held, and judges a property the change alters`.

### `edges/types-register-unknown-key`

If `POST /edge-types` names a key the edge type does not define, at the top level or in a property of `property_schema`, which takes only `type`, `description`, `required`, `enum_values`, `items_type` and `format`, then the server MUST answer `400 invalid_schema` with `details.errors` naming the path of each such key.

**Reason:** the code a type's field gets for the same fault (`types/unknown-key`). A key the server ignored would let a misspelled rule register as though it held.

**Tests:** `compliance/edge-types.test.ts › refuses a key the edge type or one of its properties does not define, naming each path`, `compliance/edge-refusals.test.ts › refuses an edge type registration naming its ends source and target, or written_at`.

### `edges/types-register-extends`

If `POST /edge-types` names `extends`, then the server MUST answer `400 validation_error`.

**Reason:** an edge type inherits nothing; a custom edge type states its own constraints.

**Tests:** `compliance/edge-types.test.ts › rejects registration that attempts extends on a core edge type (custom edges do not inherit)`.

### `edges/types-reverse-listed`

When a key registers an edge type with a `reverse_name`, the server MUST list and answer the type with it.

**Tests:** `compliance/edge-types.test.ts › registers an edge type with a reverse name and lists it`.

### `edges/types-reverse-grammar`

If `POST /edge-types` names a `reverse_name` that is not an edge type identifier as `edges/types-register-id` states it, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/edge-types.test.ts › refuses a reverse name that is not an edge type identifier`.

### `edges/types-name-held`

If `POST /edge-types` names an `id` that another edge type holds as its reverse name, a `reverse_name` that another edge type holds as its `id` or its reverse name, or a `reverse_name` equal to its own `id`, then the server MUST answer `409 conflict`.

**Reason:** a folder reads a frontmatter key as the edge type it names, so a name two types held would say two things at once.

**Tests:** `compliance/edge-types.test.ts › refuses a reverse name another edge type already uses as a name`.

### `edges/types-written-at-listed`

When a key registers an edge type, the server MUST list and answer it with the `written_from` the registration named, `from` where it named no `written_from`.

**Tests:** `compliance/edge-types.test.ts › registers an edge type written from its to end, and refuses one with no name to write it under`.

### `edges/types-written-at-none`

If `POST /edge-types` names a `written_from` other than `from`, `to` or `none`, then the server MUST answer `400 validation_error`.

**Reason:** `none` is the value for an edge no file writes, and the server keeps such an edge as it keeps any other. A value the server did not know would be listed back and read by a folder as no end at all.

**Tests:** `compliance/edge-types.test.ts › registers an edge type written from its to end, and refuses one with no name to write it under`.

### `edges/types-written-from-to`

If `POST /edge-types` names `written_from` `to` and no `reverse_name`, then the server MUST answer `400 validation_error`.

**Reason:** the to item's file has no other name to write the edge under.

**Tests:** `compliance/edge-types.test.ts › registers an edge type written from its to end, and refuses one with no name to write it under`.

### `edges/types-delete`

When a key sends `DELETE /edge-types/{id}` for a registered edge type it may delete, the server MUST remove the registration and no longer list the type.

**Tests:** `compliance/edge-types.test.ts › deletes a registered edge type and answers 404 for it afterwards`.

### `edges/types-delete-missing`

If `DELETE /edge-types/{id}` names an id nothing registers, including one already deleted, then the server MUST answer `404 edge_type_not_found`, whatever the key's edge map.

**Tests:** `compliance/edge-types.test.ts › deletes a registered edge type and answers 404 for it afterwards`, `› answers 404 when deleting an edge type that does not exist`.

### `edges/types-delete-shipped`

If `DELETE /edge-types/{id}` names a shipped edge type, then the server MUST answer `400 validation_error`, `force` included.

**Tests:** `compliance/edge-types.test.ts › refuses to delete a shipped edge type with 400 validation_error, and lists it still`.

### `edges/types-delete-permission`

If a key without `schema.write` sends `DELETE /edge-types/{id}`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/edge-types.test.ts › refuses a delete to a key without schema.write, and declares the refusal`.

### `edges/types-delete-map`

If `DELETE /edge-types/{id}` comes from a key whose edge map leaves the `id` or a `reverse_name` of the type short of `write`, then the server MUST answer `403 edge_type_not_permitted` with `details.edge_type` naming it, `force=true` included.

**Tests:** `compliance/edge-types.test.ts › deletes only the edge types whose id and reverse name the key's own edge map grants write on`.

### `edges/types-delete-map-kept`

When the server refuses `DELETE /edge-types/{id}` for the key's edge map, the server MUST keep the type registered.

**Tests:** `compliance/edge-types.test.ts › deletes only the edge types whose id and reverse name the key's own edge map grants write on`.

### `edges/types-delete-in-use`

If `DELETE /edge-types/{id}` names a type of which any edge is stored and names no `force=true`, then the server MUST answer `409 edge_type_in_use` with `details.edge_type`.

**Reason:** the sibling `DELETE /types/{id}` consults the items in the same way.

**Tests:** `compliance/edge-types.test.ts › refuses to delete an edge type while edges of it exist, and orphans them on force`.

### `edges/types-delete-force`

When `DELETE /edge-types/{id}` names `force=true`, the server MUST delete the registration whatever edges of the type are stored.

**Tests:** `compliance/edge-types.test.ts › refuses to delete an edge type while edges of it exist, and orphans them on force`.

### `edges/types-delete-force-keeps`

When `DELETE /edge-types/{id}` deletes a registration that stored edges name, the server MUST keep those edges, still naming the type.

**Reason:** forcing orphans rather than cascades, because deleting items nobody asked to delete is the worse of the two surprises.

**Tests:** `compliance/edge-types.test.ts › refuses to delete an edge type while edges of it exist, and orphans them on force`.

### `edges/orphan-read`

While an edge's type is not registered, the server MUST return the edge from `GET /edges/{id}`, `GET /edges`, `GET /items/{id}/edges`, `GET /items/{id}/backrefs` and the `edges` of an item read.

**Reason:** a forced delete keeps the edges (`edges/types-delete-force-keeps`), and an edge nothing can describe is still an edge a person made. An edge restored under an edge type that is not registered is read the same way (`archive/restore-edges-unregistered`).

**Tests:** `compliance/restore-edges-unregistered.test.ts › keeps the edge as the archive holds it, reads it as the origin does, and restores its own export again`, `compliance/edge-types.test.ts › lists an edge whose type a forced delete removed to a key whose edge map reads every edge type but one, on every edge door, as GET /edges/{id} reads it`.

### `edges/types-delete-unused`

When `DELETE /edge-types/{id}` names a registered type no edge names, the server MUST delete it without `force`.

**Tests:** `compliance/edge-types.test.ts › deletes an edge type no edge names, without force`.

### `edges/types-delete-race`

When `DELETE /edge-types/{id}` naming no `force=true` races an edge write of the type, the server MUST either refuse the delete `409 edge_type_in_use` where the edge landed first, or refuse the edge write `404 edge_type_not_found` where the delete did.

**Reason:** the delete counts the edges and removes the registration in one write, so no edge is left naming a type that was never counted.

**Tests:** `compliance/edge-races.test.ts › either keeps an edge type with its new edge or deletes it and refuses the edge`.

## What an edge's properties hold

An edge type's `property_schema` declares properties by name, each with a `type` and optionally `required`, `enum_values` and `format`. Every door that writes an edge judges the properties the edge would hold after the write against it, as `items/property-invalid` does for an item. `in-folder` is held to its own rules, under "The folder and collection edge types", and not to these.

### `edges/properties-wrong-type`

If `POST /edges` names a property the edge type's `property_schema` declares with a value that is not of the declared type, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Tests:** `compliance/edge-property-schema.test.ts › refuses a wrong-typed value, a value outside an enum and a missing required property with 400 invalid_properties naming the property`.

### `edges/properties-array-items`

If a write leaves an edge holding, for a property its edge type's `property_schema` declares as an `array`, an element that a value of its `items_type` is not, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property and the element's position in `path`, as `/properties/roles/1`.

**Reason:** `types/array-items-refused` holds the same for an item.

**Tests:** `compliance/edge-property-schema.test.ts › holds an array property's elements to its items_type on a create and an update`.

### `edges/properties-enum`

If `POST /edges` names a property the edge type's `property_schema` declares an `enum` with a value outside its `enum_values`, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Tests:** `compliance/edge-property-schema.test.ts › refuses a wrong-typed value, a value outside an enum and a missing required property with 400 invalid_properties naming the property`.

### `edges/properties-required`

If `POST /edges` names no value for a property the edge type's `property_schema` declares `required`, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Reason:** an edge that names no `properties` holds none, so it breaks the schema of a type that requires one.

**Tests:** `compliance/edge-property-schema.test.ts › refuses a wrong-typed value, a value outside an enum and a missing required property with 400 invalid_properties naming the property`.

### `edges/properties-undeclared`

When `POST /edges` names a property the edge type's `property_schema` does not declare, the server MUST create the edge holding it.

**Reason:** an undeclared item property is accepted outside strict mode, and an undeclared edge property is accepted the same way.

**Tests:** `compliance/edge-property-schema.test.ts › accepts a property the schema does not declare and stores it`.

### `edges/properties-empty-schema`

Where an edge type's `property_schema` declares no property, the server MUST create an edge of the type holding any properties the request names.

**Tests:** `compliance/edge-property-schema.test.ts › takes any properties on an edge type whose property_schema is empty`.

### `edges/properties-update-wrong-type`

If `PATCH /edges/{id}` would leave an edge, judged on the properties as they would stand after the merge, holding a value that is not of the type its `property_schema` declares, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Tests:** `compliance/edge-property-schema.test.ts › refuses a patch that sets a value of the wrong type with 400 invalid_properties naming the property, and changes nothing`.

### `edges/properties-update-enum`

If `PATCH /edges/{id}` would leave an edge, judged on the properties as they would stand after the merge, holding a value outside the `enum_values` its `property_schema` declares, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Tests:** `compliance/edge-property-schema.test.ts › refuses a patch that sets a value outside an enum with 400 invalid_properties naming the property, and changes nothing`.

### `edges/properties-update-unchanged`

If `PATCH /edges/{id}` is refused `invalid_properties`, then the server MUST leave the edge at its version, holding the properties it held.

**Tests:** `compliance/edge-property-schema.test.ts › refuses a patch that sets a value of the wrong type with 400 invalid_properties naming the property, and changes nothing`, `› refuses a patch that sets a value outside an enum with 400 invalid_properties naming the property, and changes nothing`.

### `edges/properties-update-required`

If `PATCH /edges/{id}` would leave an edge, judged on the properties as they would stand after the merge, without a property its `property_schema` declares `required`, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Reason:** a patch is judged on the merged result, so one that names none of the required properties passes where the edge holds them and is refused where it does not.

**Tests:** `compliance/edge-property-schema.test.ts › refuses a patch that leaves a required property missing, judged on the merged result`, `› leaves an edge stored before its type declared a schema as it is until the edge is next written`.

### `edges/properties-move`

If `PATCH /edges/{id}` moves an end and would leave the edge, judged on the merged properties, breaking its `property_schema`, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Tests:** `compliance/edge-property-schema.test.ts › holds a move of an end to the same schema, judged on the merged properties`.

### `edges/properties-bulk-entry`

If an entry of `POST /edges/bulk` under `atomic: false` would leave an edge, created or merged, breaking its `property_schema`, then the server MUST refuse the entry with `error.code` `invalid_properties` and `error.details.errors` naming the property in `path`.

**Tests:** `compliance/edge-property-schema.test.ts › refuses each broken entry, created or merged, as an errored entry naming the property, and writes the others`.

### `edges/properties-bulk-atomic`

If an entry of `POST /edges/bulk` under `atomic: true` would leave an edge, created or merged, breaking its `property_schema`, then the server MUST answer `400 bulk_atomic_rollback` with `details.code` `invalid_properties` and `details.index` the entry's position.

**Tests:** `compliance/edge-property-schema.test.ts › rolls the batch back under atomic, with the refusal's code and position`.

### `edges/properties-inline`

If `POST /items`, `PATCH /items/{id}` or an entry of `POST /items/bulk` names an inline edge of a type whose `property_schema` declares a property `required`, to a to item the item has no edge of that type to, then the server MUST refuse the write `invalid_properties` with a `details.errors` entry whose `path` points at that edge type's list in `edges`, such as `/edges/attached-to`, and whose `message` starts with the property's name and a colon.

**Reason:** an inline edge carries no properties, so a required property is what it lacks.

**Tests:** `compliance/edge-property-schema.test.ts › refuses an item write whose inline edge lacks a required property, and writes nothing of it`, `correctness/edges/edges-crud.test.ts › PATCH /items keeps a held edge whose type requires properties, and still refuses a new to item without them`.

### `edges/properties-inline-none`

Where an edge type's `property_schema` declares no `required` property, when `POST /items` names an inline edge of the type, the server MUST create the edge.

**Tests:** `compliance/edge-property-schema.test.ts › takes an inline edge of an edge type that requires nothing`.

### `edges/properties-shipped`

If a write names, on an edge of a shipped type other than `in-folder`, a value that is not of the type the type's `property_schema` lists for that property, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Tests:** `compliance/edge-property-schema.test.ts › holds a shipped edge type to its property_schema`.

### `edges/properties-null-optional`

When a write names `null` for an optional property its edge type's `property_schema` declares, the server MUST keep the `null` on the edge as sent.

**Tests:** `compliance/edge-property-schema.test.ts › keeps a null on an optional declared property as sent and refuses one on a required property`.

### `edges/properties-null-required`

If a write names `null` for a property its edge type's `property_schema` declares `required`, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Tests:** `compliance/edge-property-schema.test.ts › keeps a null on an optional declared property as sent and refuses one on a required property`.

### `edges/properties-format`

Where an edge type's `property_schema` declares a property as `url`, `email`, `date` or `datetime`, or as a `string` with the `format` `url`, `email` or `date`, or as a `string` with the `format` `currency`, if a write names a value that is not of that format, then the server MUST answer `400 invalid_properties` with `details.errors` naming the property in `path`.

**Tests:** `compliance/edge-property-schema.test.ts › registers a string property with a format as the type of that format, and judges its values on every edge write`, `› judges a datetime property on every edge write, and refuses datetime as a format`, `› keeps a currency property a string with its format, and judges its values on every edge write`.

### `edges/types-register-format`

When `POST /edge-types` declares a `string` property with the `format` `url`, `email` or `date`, the server MUST list the property with that format as its `type` and no `format`.

**Reason:** a type's fields store the same declaration the same way (`types/format-collapses`).

**Tests:** `compliance/edge-property-schema.test.ts › registers a string property with a format as the type of that format, and judges its values on every edge write`.

### `edges/types-register-format-fit`

If `POST /edge-types` declares a `format` on a property whose `type` the format does not suit, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/property_schema/<name>/format`.

**Tests:** `compliance/edge-property-schema.test.ts › refuses a registration that puts a format on a property it does not suit, naming the property`.

### `edges/properties-stored`

When a key registers an edge type whose `property_schema` an edge already stored under that id breaks, the server MUST leave the edge as it was and answer reads of it unchanged, until a write to the edge.

**Reason:** edges meet the schema at their next write, as items meet a field their type gains (`types/field-gained`).

**Tests:** `compliance/edge-property-schema.test.ts › leaves an edge stored before its type declared a schema as it is until the edge is next written`.

### `edges/properties-restore-kept`

When `POST /restore` meets an archived edge whose properties break its edge type's `property_schema`, the server MUST restore the edge with the properties it carries.

**Reason:** an archive records edges as they were stored, and an edge stored before its type declared the schema stands until it is written (`edges/properties-stored`).

**Tests:** `compliance/restore-archive.test.ts › restores an archived edge whose properties break its edge type's property_schema, and counts it as imported`.

### `edges/properties-restore-counted`

When `POST /restore` restores an archived edge whose properties break its edge type's `property_schema`, the server MUST count it in `edges_imported`.

**Tests:** `compliance/restore-archive.test.ts › restores an archived edge whose properties break its edge type's property_schema, and counts it as imported`.

### `edges/types-restore-format`

When `POST /restore` carries an edge type that declares a `string` property with the `format` `url`, `email` or `date`, the server MUST register the property with that format as its `type` and no `format`.

**Reason:** a registration through `POST /edge-types` stores the same declaration the same way (`edges/types-register-format`).

**Tests:** `compliance/restore-archive.test.ts › registers a string property with a format as the type of that format`.

### `edges/types-restore-format-fit`

If `POST /restore` would register an edge type that declares a `format` on a property whose `type` the format does not suit, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/property_schema/<name>/format`.

**Reason:** restore applies the same format checks as registration (`edges/types-register-format-fit`).

**Tests:** `compliance/restore-archive.test.ts › refuses an archive whose edge type puts a format on a property it does not suit, naming the property, and registers nothing`.

### `edges/types-restore-format-nothing`

If `POST /restore` is refused `invalid_schema` for an edge type's property `format`, then the server MUST register no edge type of the archive.

**Tests:** `compliance/restore-archive.test.ts › refuses an archive whose edge type puts a format on a property it does not suit, naming the property, and registers nothing`.

## What a key may read

### `edges/read-list-withheld`

When `GET /edges` meets an edge whose from item's type or whose edge type the credential may not read, the server MUST leave the edge out of the page.

**Reason:** a refusal would say the edge exists, so the listing drops it, as `GET /edges/{id}` answers it as missing.

**Tests:** `compliance/edge-permissions.test.ts › drops an edge whose from item is a type the credential cannot read`, `› drops an edge of an edge type the credential cannot read`.

### `edges/read-source-filter`

Where a source filter applies to the key, the server MUST leave an edge out of `GET /edges`, `GET /items/{id}/edges`, `GET /items/{id}/backrefs` and the `edges` and `backrefs` blocks that an item read, an item listing, `POST /items/bulk-get`, `POST /items/lookup` and the answer to a create or an update of an item carry, when the filter leaves out its from item, and not when it leaves out only its to item.

**Reason:** an edge is a statement its from item makes about its to item (`edges/to-named`), so the from item decides where the statement shows. A block is the first page of the listing it continues at, so it holds what that listing holds. The filter narrows what a read returns and not the item or edge a read by id names (`types/source-filter-by-id`), so an item the filter leaves out is still read by id, and is answered with none of its own outbound edges, as `GET /items/{id}/edges` answers none. The `neighbors` an item read carries are the far ends of these blocks (`edges/neighbors`), so an edge left out brings no neighbor.

**Tests:** `compliance/edge-source-filter.test.ts › decides an edge on GET /edges by the source of its from item, whatever the source of its to item`, `› decides an edge on GET /items/{id}/edges by the source of its from item, whatever the source of its to item`, `› decides an edge on GET /items/{id}/backrefs by the source of its from item, whatever the source of its to item`, `› lists the edges of every source a filter names that names several, and no other`, `› leaves an edge out of the inbound block of an item read when the filter hides its from item, whatever the source of its to item`, `› judges the outbound edges of an item read by the source of that item, whatever the source of their to items`, `› applies to the edges an item listing and a bulk read by id carry`, `› applies to the edges a lookup carries`, `› applies to the edges the answer to a write carries`, `› applies to the edges the answer to a create carries`.

### `edges/read-source-filter-bin`

While the from item of an edge is in the bin, the server MUST judge the edge under a source filter by the source of that item, as it does for an item that is not.

**Tests:** `compliance/edge-source-filter.test.ts › lists an edge on every listing while its from item is in the bin, by that item's source`.

### `edges/read-source-filter-page`

If a source filter leaves out an edge, then the server MUST NOT count the edge against the `limit` of a page of `GET /edges`, `GET /items/{id}/edges` or `GET /items/{id}/backrefs`, or against the cap of an `edges` or `backrefs` block that `edges/read-source-filter` names.

**Reason:** a caller stops on a `next_cursor` of `null` and not on a short page or block, so one cut before the filter would hand back a fraction of its size, or none, while the listing it continues at held more.

**Tests:** `compliance/edge-source-filter.test.ts › fills each page of every listing with the edges the filter shows, and pages to the end`, `› fills a hydrated block to its cap with the edges the filter shows, and continues it at the listing`, `› fills the block an item listing carries to its cap, whatever the source of the to items, and continues it at the listing`.

### `edges/read-withheld-page`

If the credential may not read the from item or the edge type of an edge, then the server MUST NOT count the edge against the `limit` of a page of `GET /edges`, `GET /items/{id}/edges` or `GET /items/{id}/backrefs`, or against the cap of an `edges` or `backrefs` block that an item read, an item listing, `POST /items/bulk-get`, `POST /items/lookup` or the answer to a write carries.

**Reason:** a caller stops on a `next_cursor` of `null` and not on a short page, so one cut before the edges it may not read are left out would hand back a fraction of its size, or none, and a cursor that counted edges the credential cannot see.

**Tests:** `compliance/edge-permissions.test.ts › fills each page of the listing with the edges it may read, though most are dropped, and pages to the end`, `› fills each page of a per-item door with the edges it may read, though most are dropped, and pages to the end`, `compliance/connector-reach.test.ts › fills each page of the edge listing and of an item's edges with the edges from its own items, between many from the owner's, and pages to the end`.

### `edges/read-from-trashed`

When the from item of an edge is in the bin, the server MUST judge the edge's readability by the type of that item, and for a plugin's connector key by its `source` too, as it does for an item that is not.

**Reason:** a from item read away is a from item with no type to refuse, so trashing it would turn a refusal into a disclosure.

**Tests:** `compliance/edge-permissions.test.ts › drops it still when the from item is trashed, which is when a null from item would read as none at all`.

### `edges/read-item-withheld`

When `GET /items/{id}/edges` or `GET /items/{id}/backrefs` meets an edge whose from item's type or whose edge type the credential may not read, the server MUST leave the edge out of the page.

**Tests:** `compliance/edge-permissions.test.ts › leaves an edge of an unreadable kind out of GET /items/{id}/edges`, `› leaves an edge with an unreadable from item out of GET /items/{id}/backrefs`, `› fills each page of a per-item door with the edges it may read, though most are dropped, and pages to the end`.

### `edges/read-hydrated-withheld`

When an item read, an item listing or `POST /items/bulk-get` carries edges, the server MUST leave out each edge whose from item's type or whose edge type the credential may not read.

**Tests:** `compliance/edge-permissions.test.ts › narrows the edges carried on an item read and on a bulk read`.

### `edges/read-hydrated-block`

When every edge of a block an item read carries is one the credential may not read or one a source filter leaves out, the server MUST remove the block.

**Reason:** the key of a block is an edge type, so an empty block would say the item holds edges of that type the credential cannot see.

**Tests:** `compliance/edge-permissions.test.ts › narrows the edges carried on an item read and on a bulk read`, `compliance/edge-source-filter.test.ts › removes an inbound block whose every edge the filter hides`.

### `edges/read-export`

When `GET /export` answers a credential with edge lines, the server MUST leave out each edge whose edge type that credential may not read.

**Tests:** `compliance/export.test.ts › carries only the kinds of relationship the credential may read`.

### `edges/read-export-ends`

When `GET /export` carries edge lines, the server MUST leave out each edge whose from item or to item the export does not carry.

**Tests:** `compliance/edge-hidden-limits.test.ts › leaves an edge out of an export when the key cannot read its to item`.

### `edges/read-id-kind`

If `GET /edges/{id}`, `PATCH /edges/{id}` or `DELETE /edges/{id}` names an edge whose edge type the key may not read, then the server MUST answer `404 edge_not_found` with the message an id no edge holds gets.

**Tests:** `compliance/unreadable-items.test.ts › an edge of a type it cannot read answers as a missing edge on every door naming it`.

### `edges/read-id-from`

If `GET /edges/{id}`, `PATCH /edges/{id}` or `DELETE /edges/{id}` names an edge whose from item is of a type the key may not read, in the bin or not, then the server MUST answer `404 edge_not_found` with the message an id no edge holds gets.

**Tests:** `compliance/unreadable-items.test.ts › $name`, `compliance/edge-permissions.test.ts › trashed from item: PATCH/DELETE edge still gated on from item type`, `› drops it still when the from item is trashed, which is when a null from item would read as none at all`.

### `edges/filter-term-hidden`

If a filter term of `GET /items`, `GET /items/stats`, `GET /search`, `POST /items/bulk-actions` or the `query.filter` of the view `GET /views/{id}/items` lists names an edge type the credential may not read, then the server MUST answer `403 edge_type_not_permitted`.

**Reason:** a dropped term would answer a different question under the same status, which is the unfiltered page an unknown parameter is refused to prevent. This holds for `edge[<type>]=`, `backref[<type>]=` and the full `filter=` form, and `POST /items/bulk-actions` refuses it before it matches an item.

**Tests:** `compliance/edge-permissions.test.ts › refuses a filter term naming a relationship the credential may not read`, `› refuses the term on GET /items/stats and on a view's items, and answers one the credential may read`.

### `edges/filter-backref`

When a `backref` filter term of `GET /items`, `GET /items/stats`, `GET /search`, `POST /items/bulk-actions` or the `query.filter` of the view `GET /views/{id}/items` lists is counted, the server MUST count only edges whose from item the credential may read.

**Tests:** `compliance/unreadable-items.test.ts › a filter term anchored on an item it cannot read matches as one anchored on no item`, `› counts only edges from a from item it can read, on GET /items/stats and on a view's items`.

### `edges/filter-backref-source-filter`

Where a source filter applies to the key, when a `backref` filter term of `GET /items`, `GET /items/stats`, `GET /search`, `POST /items/bulk-actions` or the `query.filter` of the view `GET /views/{id}/items` lists is counted, the server MUST NOT count an edge whose from item the filter leaves out.

**Reason:** `GET /items/{id}/backrefs` leaves the edge out (`edges/read-source-filter`), and a filter term that counted it would answer what that listing does not.

**Tests:** `compliance/edge-source-filter.test.ts › counts only edges whose from item the filter shows, on GET /items, GET /search, GET /items/stats, POST /items/bulk-actions and a view's items`, `› matches a backref not_exists term on an item whose every inbound edge the filter hides`.

### `edges/filter-backref-anchor`

When a `backref` filter term names an item the credential may not read, in the bin or not, the server MUST match exactly as it matches a term naming an id no item holds.

**Tests:** `compliance/unreadable-items.test.ts › a filter term anchored on an item it cannot read matches as one anchored on no item`.

### `edges/filter-edge-to`

When an `edge` filter term names an item the credential may not read, the server MUST match every edge to it that the credential may read.

**Reason:** a device that holds those edges answers the same.

**Tests:** `compliance/unreadable-items.test.ts › an outbound term naming an item it cannot read matches the readable edges to it`, `device/fidelity.test.ts › answers an edge term naming a to item the key cannot read as the server does`.

## What a key may write

### `edges/write-from-type`

If a key that may read an edge's from item type but not write it sends `POST /edges`, `PATCH /edges/{id}` or `DELETE /edges/{id}` for the edge, then the server MUST answer `403 type_not_permitted`.

**Reason:** writing an edge needs write on its from item's type and on its edge type, and on its to item's type when its edge type cascades on delete (`edges/write-cascade-to`); the from item type is asked first.

**Tests:** `compliance/edge-permissions.test.ts › dual-gate: from item type write + edge-type write required`, `› trashed from item: PATCH/DELETE edge still gated on from item type`.

### `edges/write-edge-type`

If a key that may read an edge type but not write it sends `POST /edges`, `PATCH /edges/{id}` or `DELETE /edges/{id}` for an edge of the type, then the server MUST answer `403 edge_type_not_permitted` with `details.edge_type`, `details.required` and `details.grant`.

**Tests:** `compliance/edge-permissions.test.ts › dual-gate: from item type write + edge-type write required`, `› narrow scope: key with edge.about:write cannot create parent-of edges`, `› edge read scope: key with edge.about:read can list but not write`, `compliance/edge-refusals.test.ts › refuses an update and a delete from a key that reads the edge but may not write its type`, `device/fidelity.test.ts › matches the refusal of a second parent, a parent moved in one step, and each refusal of a move`.

### `edges/write-grant`

When the server refuses `POST /edges` for a grant the key lacks, the server MUST name the grant in `details.grant`.

**Reason:** the refusal says which grant to ask for (`errors/grant-edge-type`).

**Tests:** `compliance/write-refusal-details.test.ts › names the type, edge type or extension namespace and the level the key lacks`.

### `edges/write-wildcard`

When a key holds `edge.*:write`, the server MUST accept `POST /edges` for any edge type the key's other grants allow.

**Tests:** `compliance/edge-permissions.test.ts › wildcard edge_permissions: edge.*:write creates any edge type`, `› a key holding every edge type creates any edge`.

### `edges/write-bulk`

If a key sends `POST /edges/bulk` with an entry whose from item it may read and whose from item type or edge type it may not write, then the server MUST refuse the entry with `type_not_permitted` or `edge_type_not_permitted`, naming the grant in `details.grant`, as `error` on the entry under `atomic: false` and as `details.details` of a `403` rollback under `atomic: true`.

**Tests:** `compliance/edges-bulk.test.ts › gates bulk edges per type and edge permission`, `compliance/write-refusal-details.test.ts › names the grant on a bulk page, inside the rollback or on the entry`.

### `edges/write-cascade-to`

If a key may not write the type of an item, and sends `POST /edges`, an entry of `POST /edges/bulk`, an inline `edges` of `POST /items`, `PATCH /items/{id}` or an entry of `POST /items/bulk`, or a `PATCH /edges/{id}` that moves an end, so that an edge of an edge type whose `cascade_on_delete` is `cascade` would have the item as its to item, then the server MUST refuse it with `403 type_not_permitted` and `details.grant` naming the type and the level `write`, on a bulk page as `error` on the entry under `atomic: false` and as `details.details` of the rollback under `atomic: true`.

**Reason:** a delete of the from item moves a cascading edge's to item to the bin, so the edge takes what writing the to item takes.

**Tests:** `compliance/edge-cascade-to.test.ts › $name refuses an edge of a type that cascades to a to item the key may read and not write, naming the grant to write its type`, `› refuses an edge of a registered type that cascades as it refuses parent-of`, `› refuses a move of the from item of an edge to a to item the key may not write, and a move of the to item onto one`.

## Ends the key may not read

### `edges/end-to-hidden`

If `POST /edges`, an entry of `POST /edges/bulk` from a key that may write its edge type, or an inline `edges` of `POST /items`, `PATCH /items/{id}` or an entry of `POST /items/bulk` names a to item whose type the key may not read, then the server MUST answer exactly as for a to item no item holds, `item_not_found` with the message `Edge to item not found: <id>`, on a bulk page as `error` on the entry under `atomic: false` and as `details.code` of the rollback under `atomic: true`, but where `edges/end-to-hidden-kept` keeps an edge the item holds.

**Reason:** the answer discloses neither the item's existence nor its type.

**Tests:** `compliance/edge-permissions.test.ts › $name answers an unreadable to item as a missing one, whatever its type`, `compliance/edge-check-order.test.ts › answers an entry's end the key cannot read as a refused edge type when the key cannot write it, and as missing when it can`.

### `edges/end-to-hidden-kept`

When `PATCH /items/{id}`, a `POST /items` that lands on an item by its natural key or a `POST /items/bulk` entry that lands on an item lists under `edges` a to item whose type the key may not read, and the item has an outbound edge of that edge type to it that the key may read, the server MUST take the listed to item as it takes one the key may read.

**Reason:** the key reads that edge with its `to_id` already (`edges/to-named`), so the answer tells it nothing new. A device lists each edge its copy did not show, so that a save keeps it (`queue-and-verdicts/keyed-create-keeps-edges`), and refused here, an app that reads few types could never save the item again.

**Tests:** `compliance/connector-reach.test.ts › adds an edge to its own item of the mapped type in an item write and keeps it when a later write lists it, and finds the owner's item only where its own item already links to it`, `compliance/edge-permissions.test.ts › keeps an edge the item holds to an unreadable to item where a write lists it, and answers one the item does not hold as missing`, `device/create-edges-read-live.test.ts › saves an item twice with a key that cannot read the item an unseen edge leads to, and keeps the edge`.

### `edges/end-to-hidden-first`

When an edge write names a to item whose type the key may not read, the server MUST answer as `edges/end-to-hidden` does before it applies an endpoint constraint to the to item, so a to item a constraint would refuse answers the same.

**Tests:** `compliance/edge-permissions.test.ts › $name answers an unreadable to item as a missing one, whatever its type`.

### `edges/end-to-hidden-matched`

When an entry of `POST /edges/bulk` names a to item whose type the key may not read and a triple an edge already holds, the server MUST answer as `edges/end-to-hidden` does, and not report the entry `updated` or `skipped` with the edge's `id`.

**Tests:** `compliance/edge-permissions.test.ts › answers an unreadable to item as a missing one on the bulk door, where an edge to it already exists`.

### `edges/end-to-hidden-stale`

When `PATCH /items/{id}` names a stale `version` and an inline edge to a to item whose type the key may not read, the server MUST answer as `edges/end-to-hidden` does, and not `409`.

**Tests:** `compliance/edge-permissions.test.ts › answers an unreadable to item as a missing one on a stale PATCH, before the version is read`.

### `edges/end-to-hidden-move`

If `PATCH /edges/{id}` moves the to item onto an item whose type the key may not read, then the server MUST answer exactly as for a to item no item holds, `404 item_not_found`.

**Tests:** `compliance/edge-move.test.ts › refuses a move onto a to item its type's constraint refuses, and answers one the key cannot read exactly as a missing one`.

### `edges/end-from-hidden`

If `POST /edges`, or an entry of `POST /edges/bulk` from a key that may write its edge type, names a from item whose type the key may not read, then the server MUST answer exactly as for a from item no item holds, `404 item_not_found` with the message `Edge from item not found: <id>`.

**Reason:** an entry is judged as a create even where an edge from the from item already matches it, so the answer discloses neither the from item nor its edges (`keys-and-oauth/unreadable-as-missing`).

**Tests:** `compliance/unreadable-items.test.ts › $name`, `compliance/edge-check-order.test.ts › answers an entry's end the key cannot read as a refused edge type when the key cannot write it, and as missing when it can`.

### `edges/end-from-hidden-move`

If `PATCH /edges/{id}` moves the from item onto an item whose type the key may not read, then the server MUST answer exactly as for a from item no item holds, `404 item_not_found`, before it asks the key's write on that type.

**Tests:** `compliance/unreadable-items.test.ts › PATCH /edges/{id} moving the from item onto an item it cannot read`.

## Concurrent writes

### `edges/race-parent`

When concurrent requests each create a `parent-of` edge giving one child a different parent, the server MUST write exactly one of them.

**Reason:** each request judges the cardinality against the edges as they stand when its write lands, so no child ends with two parents.

**Tests:** `compliance/edge-races.test.ts › lands one of two parents named for the same child`.

### `edges/race-duplicate`

When concurrent requests create the same triple, the server MUST write one edge and refuse the others as `edges/create-duplicate` does.

**Tests:** `compliance/edge-races.test.ts › lands one of two creates of the same triple`.

### `edges/race-retype`

If an edge write lands after its from item was retyped into a type the key may not write, then the server MUST refuse the write `403 type_not_permitted`.

**Reason:** the permission is judged against the from item's type as it stands when the write lands.

**Tests:** `compliance/write-order.test.ts › refuses edge creation after its from item is retyped outside write reach`.

### `edges/race-event`

When an operation announces an event for an edge it wrote or removed, the server MUST carry the edge as the write left it.

**Reason:** an event naming ends the edge did not have when it was written or removed tells a subscriber of something that did not happen.

**Tests:** `compliance/write-order.test.ts › announces the moved endpoints when a waiting delete removes the edge`.
