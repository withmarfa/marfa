# Keys and sign-in

## The fifteen permissions

A credential holds any of these permissions, each a row of the table below, which is written from the server's own permission list and so cannot differ from it. Only a connector host's own key holds `connectors.host` (`plugins/host-key-holds`).

<!-- permissions-table:start -->

| Permission          | What it lets a credential do                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| ------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `audit.read`        | Reading the audit log.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `backups.manage`    | Listing the backups, taking one now, adopting the backup folder and restoring a backup or an archive.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `blobs.manage`      | Reading the contents of every file, whatever types the credential's maps hold, and managing file bytes and copies. It gives no access to items.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `config.manage`     | Reading and replacing the instance configuration at `/config`: the enforcement levers, the cleanup-job retention overrides and the stored settings, such as the addresses, the object store, the backup destination, the heartbeat and the PostHog settings. A secret setting can be set or removed but is never read back. A `PUT` keeps unnamed secrets, except `object_store_secret_access_key` when its bucket or endpoint changes. Changing `backup_path` or an `object_store_` setting other than `object_store_secret_access_key` needs a recent sign-in, as `allow_private_addresses` does. Reading, starting and ending the instance's link to Marfa Cloud at `/cloud/link`. |
| `connectors.host`   | Reading the connector host's assignments, minting each assigned connector's key and reporting whether the host started it with the operating-system sandbox.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `connectors.manage` | Reading and administering connector registrations, their runs and their endpoints, deleting registrations and clearing a registration's retained state, making, linking and removing connector hosts, and assigning a plugin's connector to a host.                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `grants.manage`     | Listing, narrowing and revoking other apps' access.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `instance.maintain` | Running housekeeping, canceling bulk jobs, updating the server and confirming the server's clock.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `instance.read`     | Reading detailed health, what needs the owner's attention, metrics, housekeeping status, blob storage diagnostics and bulk job status.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `items.purge`       | Destroying a trashed item irrecoverably, through the single-item operation and the bulk one alike, and listing and emptying the trash.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `keys.manage`       | Listing and revoking keys across the instance, changing their metadata, narrowing their access or lengthening their life, granting any source as a claim, and setting the name and mark of any source.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `keys.mint`         | Minting keys within the caller's current access, and listing, changing and revoking keys within that access.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `schema.write`      | Removing or replacing type and edge type definitions, within the credential's type or edge write access, and adding, changing or removing a type's guidance when registering, replacing or restoring.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `sign_ins.manage`   | Listing, renaming and ending the owner's sign-ins, listing, renaming and removing the owner's passkeys, getting the link that adds one and changing the owner's password.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `webhooks.manage`   | Reading, registering, changing and removing the outbound subscriptions that send an instance's events out, and redelivering what they sent.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |

<!-- permissions-table:end -->

## Content reach

A named permission opens the operations it names. A credential's maps govern which items it can read and write. They do not limit `blobs.manage`, which reads the contents of every file (`blobs/read-blobs-manage-or-local`). A restore with `backups.manage` can add items and definitions outside those maps. An archive the credential sends draws an edge onto an item the restore did not add only within those maps (`archive/restore-edge-access`), and lends a file the instance held only where the archive carries its bytes or the credential had uploaded it or could read it (`blobs/restore-sent`). Adding settings also requires `config.manage` (`archive/restore-settings-permission`), and adding a connector's state, agreements or purged links requires `connectors.manage` (`archive/restore-connector-state-permission`, `archive/restore-connector-agreement-permission`, `archive/restore-purged-links-permission`), and so does adding an item a connector acts on (`archive/restore-connector-item-linked`, `archive/restore-connector-item-mapped`, `archive/restore-connector-item-owners`). Adding a plugin with a connector requires write on the type of each of the connector's kinds (`archive/restore-plugin-types`) and on each edge type the plugin brings (`archive/restore-plugin-edge-types`).

### `keys-and-oauth/permissions-no-content`

When a credential holding named permissions and no content map reads or writes items, the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/key-management.test.ts › management permissions do not grant content access`, `› refuses a bulk action to a key reaching no type, and narrows one for a key writing none`, `compliance/unreadable-items.test.ts › a key reaching no type is refused a single item, whatever the id names`.

### `keys-and-oauth/direct-mint-everything`

When local authority mints a key from a body naming no permission, map or `sources`, the server MUST give the key every permission but `connectors.host`, `*: write` in each of the five maps and no claimed source.

**Reason:** The owner holds no ceiling of their own, so a key minted with nothing named holds everything a key can.

**Tests:** `compliance/key-management.test.ts › the local command issues an ordinary key without a caller ceiling`.

### `keys-and-oauth/type-write-includes-read`

While a credential's type map grants `write` on a type, the server MUST let the credential read items of that type wherever a `read` entry on it would.

**Reason:** A map entry names the most a credential may do with a type, and `write` is the level above `read`, so a credential that writes a type can read back what it writes.

**Tests:** `compliance/type-scoped-access.test.ts › note-write key can create and read notes but not bookmarks`, `› mixed permissions: read notes, read+write bookmarks`.

### `keys-and-oauth/edge-write-includes-read`

While a credential's edge map grants `write` on an edge type, the server MUST let the credential read edges of that type wherever a `read` entry on it would.

**Reason:** An edge map entry names the most a credential may do with an edge type, and `write` is the level above `read`.

**Tests:** `compliance/edge-permissions.test.ts › an edge type granted write is readable without a read entry`.

### `keys-and-oauth/content-excludes-app`

The server MUST NOT let an app's `content:read`, `content:write`, `*:read` or `*:write` scope reach an item of a type under `app.*`.

**Reason:** a type under `app.<vendor>` is the machinery the app that holds the vendor keeps for itself (`types/app-vendor-bound`), so another app reaches it only where the owner granted that vendor by name (`keys-and-oauth/app-vendor-explicit-grant`).

**Tests:** `compliance/app-vendors.test.ts › keeps their items from another app's content grant in a read, a listing, a search and a copy stream`.

### `keys-and-oauth/app-vendor-holders`

While a vendor is bound to a `software_id`, the server MUST NOT treat a client that registered that `software_id` as holding the vendor before the vendor is given to the client (`types/app-vendor-bound`, `keys-and-oauth/app-vendor-move`, `archive/restore-app-vendor`) or the owner's approval shares it with the client (`keys-and-oauth/app-vendor-same-app`).

**Reason:** anyone can register a client that declares another app's `software_id`, so declaring it gives nothing.

**Tests:** `compliance/app-vendors.test.ts › gives a client of the same software_id nothing before the owner approves it on a page that named the vendor`.

### `keys-and-oauth/app-vendor-same-app`

When the owner approves, on the consent screen or the device approval page, a client that registered the `software_id` a vendor is bound to (`types/app-vendor-identity`), the server MUST share the vendor with that client in the same write, beside the clients that already hold it.

**Reason:** an app signed in again or on another computer is a new client and the same app, so it keeps what it holds under its vendor: it reaches the items (`keys-and-oauth/app-reaches-own-vendor`), replaces the types and registers more.

**Tests:** `compliance/app-vendors.test.ts › shares the vendor with a second client of the same software_id once the owner approves it, which then reads its items and replaces its types`, `› names the vendor on the consent screen and the device approval page of an app that would reach it, and of no other`.

### `keys-and-oauth/app-vendor-other-identity`

If the owner approves a client that did not register the `software_id` a vendor is bound to, or approves any client while a vendor is bound to a `client_id` alone, then the server MUST NOT share the vendor in that approval.

**Tests:** `compliance/app-vendors.test.ts › shares no vendor with a client of another software_id or of none, and refuses it a type there`.

### `keys-and-oauth/app-vendor-silent`

When the server answers an authorization request naming `prompt=none` with a code, the server MUST NOT share a vendor with the client.

**Reason:** the person saw no page, so approved nothing the client does not already hold.

**Tests:** `compliance/app-vendors.test.ts › shows the consent screen for access already held that would share a new vendor, and shares none under prompt=none`.

### `keys-and-oauth/approval-vendor-named`

Where a client being approved holds a vendor, or would hold one once approved (`keys-and-oauth/app-vendor-same-app`), the server MUST name each such vendor on the consent screen and the device approval page, saying that allowing the app lets it reach the data there.

**Reason:** a `software_id` is only a claim, so the owner's approval, told what it gives, is what lets a client in.

**Tests:** `compliance/app-vendors.test.ts › names the vendor on the consent screen and the device approval page of an app that would reach it, and of no other`.

### `keys-and-oauth/approval-vendor-holders`

Where the consent screen or the device approval page names a vendor (`keys-and-oauth/approval-vendor-named`), the server MUST name on that page each other client holding the vendor that has a standing sign-in, by where it sends the owner back and by the name the owner gave the sign-in, falling back to the name the client registered and then to its client ID.

**Reason:** the owner sees who already reaches the data, so can tell an app of theirs from an impostor, and one sign-in of an app from another.

**Tests:** `compliance/app-vendors.test.ts › names on both approval pages each sign-in that holds the vendor now, and draws them again when those change`.

### `keys-and-oauth/approval-vendor-holder-place`

When the server names a client under `keys-and-oauth/approval-vendor-holders`, the server MUST give as where it sends the owner back the hosts, or for a private-use URI the scheme, of its redirect URIs outside the loopback, and where it has none `the command line` for a client that registered the `software_id` `so.marfa.cli` and `a device` for any other.

**Tests:** `compliance/app-vendors.test.ts › names on both approval pages each sign-in that holds the vendor now, and draws them again when those change`.

### `keys-and-oauth/approval-vendor-changed`

If the vendors `keys-and-oauth/approval-vendor-named` names for a client, or the clients `keys-and-oauth/approval-vendor-holders` names, changed after the consent screen or the device approval page was drawn, then the server MUST draw the page again as `keys-and-oauth/approval-held-changed-page` states, and grant and share nothing.

**Tests:** `compliance/app-vendors.test.ts › draws the page again and shares nothing when the vendors it named changed after it was drawn`, `› names on both approval pages each sign-in that holds the vendor now, and draws them again when those change`.

### `keys-and-oauth/consent-vendor-unshared`

When a signed-in person's authorization request without `prompt=none` names only scopes their standing consent covers, from a client that would be given a vendor it does not hold by an approval (`keys-and-oauth/app-vendor-same-app`), the server MUST show the consent screen.

**Reason:** only a page that names a vendor shares it, such as with a client approved before the app's vendor existed.

**Tests:** `compliance/app-vendors.test.ts › shows the consent screen for access already held that would share a new vendor, and shares none under prompt=none`.

### `keys-and-oauth/app-reaches-own-vendor`

While a client holds a vendor (`keys-and-oauth/app-vendor-holders`), the server MUST let the client's sign-ins reach the items of the types under the vendor at the most their scopes grant any type outside `app.*`, or at the level a scope naming `app.*` or the vendor grants where that is higher, without a scope that names the vendor.

**Reason:** an app keeps its own machinery under its vendor without asking the owner for it again each time it registers a type there, and an app the owner approved for every app's data keeps that approval for its own.

**Tests:** `compliance/app-vendors.test.ts › lets the app that registered them read, list, search and copy their items without a scope that names them`, `› lets an app approved for every app's data register its first type and reach its items`, `› shares the vendor with a second client of the same software_id once the owner approves it, which then reads its items and replaces its types`.

### `keys-and-oauth/app-key-own-vendor`

While an app holds a vendor, the server MUST let a key the app made reach the items of each type under the vendor only at the level the entries of the key's type map under `app.*` give it, and, while the app's grant stands, no higher than the app's sign-ins reach that type (`keys-and-oauth/app-reaches-own-vendor`).

**Reason:** a key reaches an app's machinery only as its map names it there, so an entry such as `*` or `core.*` gives nothing under `app.*`, and an app that wants a key to reach its own vendor names `app.<vendor>.*` when it mints the key. A key never does more than the app may do there now, and a key the owner kept when ending the app keeps its own vendor as its map names it.

**Tests:** `compliance/app-vendors.test.ts › keeps the own-vendor wildcard a key an app made asks for`, `› reaches nothing of its own vendor through a key whose map names nothing under app.*`, `› leaves a kept key an app made its own vendor as its map names it there once the grant ends, and nothing of other apps`, `› keeps a key an app made from other apps' data once the app's grant no longer names it, and leaves it its own vendor`, `› holds an owner's key an app made to what the app may do with its own vendor now`.

### `keys-and-oauth/app-made-owner-key`

When an app's sign-in, or a key an app made, mints a key, with or without `owner_key: true`, the server MUST treat the key as a key that app made wherever a statement on app vendors or their reach names one.

**Reason:** `owner_key` and `oauth_client_id` decide only how long a key lives (`keys-and-oauth/owner-key-mint`, `keys-and-oauth/owner-key-direct`). A key that came from the app, or from a key the app made, reaches other apps' machinery only as the app's grant does, and it may not move a vendor.

**Tests:** `compliance/app-vendors.test.ts › treats an owner's key minted through an app as the app's: refused a vendor move, and kept from other apps' data the app's grant no longer names`, `› holds an owner's key an app made to what the app may do with its own vendor now`, `› lets an owner's key an app made mint an owner's key by default and on request without keys.manage, each still the app's for vendors`.

### `keys-and-oauth/unknown-maker`

When the server upgrades a database written before it kept who made each key, the server MUST record as of unknown maker each key that carries no `oauth_client_id` and that no record of the instance shows the owner, or an app the instance can name, minted, directly or through the keys that minted it, whether or not those keys remain.

**Reason:** an app could mint an owner's key, which carries no `oauth_client_id`, and the audit records that name its minter are kept for a limited time while the key can live forever. Treating such a key as the owner's would let the app it was given to reach other apps' machinery and move vendors. A grant's records pair the grant with its app, so they name the app where the mint record survives and the grant has ended. A database that already kept whether an app made each key holds a record of its own, which says the owner made a key where its mint records are gone.

**Tests:** `compliance/upgrade-unknown-maker.test.ts › records as of unknown maker a key and the key it minted when no record shows the owner made them, and as the owner's when the record stays`, `› records as of unknown maker a key whose minting key was removed with its record, and as the owner's when the record stays`, `› records as an app's the key a grant that has ended minted, named through the records of the grant`.

### `keys-and-oauth/unknown-maker-descendant`

When a key of unknown maker (`keys-and-oauth/unknown-maker`) mints a key, the server MUST record the new key as of unknown maker.

**Reason:** a key minted from one whose maker no record names is no more the owner's than its parent.

**Tests:** `compliance/upgrade-unknown-maker.test.ts › records as of unknown maker the key an unknown key mints`.

### `keys-and-oauth/host-made-unknown`

When a key a connector host minted, or a host's own key, sends a request the server refuses to a key of unknown maker (`keys-and-oauth/unknown-maker`), the server MUST refuse it as it refuses a key of unknown maker, whatever permissions the owner gave it.

**Reason:** a host is a machine the owner linked to run connectors, not the owner, so a key it holds is no more the owner's than one whose maker no record names, even after the owner widens it.

**Tests:** `compliance/connector-hosts.test.ts › refuses 403 a vendor move to a key a host minted, given grants.manage, which the owner's key gets past`.

### `keys-and-oauth/unknown-maker-reach`

While a key of unknown maker (`keys-and-oauth/unknown-maker`) holds a type map, the server MUST let the key reach the items of a type under `app.*` only as the entries of its map under `app.*` give, only where the owner holds the type's vendor, and never where an app holds it.

**Reason:** no record says the key is the owner's, so it reaches no app's machinery the owner did not approve, and an entry such as `*` gives nothing under `app.*`. The owner mints a new key with an owner credential to reach every vendor.

**Tests:** `compliance/upgrade-unknown-maker.test.ts › reaches the items of a type under app.* only as its map names them there, and only where the owner holds the vendor, never where an app holds it`, `› reaches nothing under app.* through the entry * alone`.

### `keys-and-oauth/app-key-other-app-data`

The server MUST let a key an app made reach an item of a type under `app.*` outside its app's own vendors only where both the entries of the key's type map under `app.*` and the app's standing grant reach it, judged when the key is used.

**Reason:** only the owner lets an app reach another app's machinery, by naming it in the app's grant, so a key the app made reaches no more of it than the grant names now. An entry the key's map holds from before, or from a grant since narrowed or ended, gives nothing.

**Tests:** `compliance/app-vendors.test.ts › keeps a key an app made from other apps' data once the app's grant no longer names it, and leaves it its own vendor`, `› keeps a key an app made, narrowed to what the app's narrowed grant reaches, when the owner narrows the grant`.

### `keys-and-oauth/app-vendor-explicit-grant`

When an app's grant names `app.<vendor>.*:read` or `app.<vendor>.*:write`, the server MUST let the app reach the items of the types under that vendor at that level, whichever app holds the vendor.

**Tests:** `compliance/app-vendors.test.ts › lets another app reach their items through a grant that names the vendor`.

### `keys-and-oauth/owner-key-reaches-app`

While a key the owner made, which is neither a key an app made nor a key of unknown maker (`keys-and-oauth/unknown-maker`), holds a type map that reaches a type under `app.*`, the server MUST let the key reach the type's items as its map says, whichever app holds the vendor.

**Reason:** the owner's own credentials reach everything the owner keeps, apps' machinery included.

**Tests:** `compliance/app-vendors.test.ts › lets a key no app made read, list, search and copy their items as its map says`.

## How a type map is read

A type map's keys are exact type identifiers, subtree wildcards such as `core.media.*` and the global `*`. These rules decide which entry sets a credential's level on a type, at every operation that reads or writes items.

### `keys-and-oauth/map-exact-first`

When a credential's type map names a type exactly and a wildcard in the map also covers the type, the server MUST hold the credential to the level of the exact entry on items of that type.

**Tests:** `compliance/type-map-ranking.test.ts › decides a type by its exact entry over any wildcard that also covers it`, `› writes a type at the level of its exact entry over a wildcard`.

### `keys-and-oauth/map-longest-wildcard`

When two subtree wildcards in a credential's type map cover a type, the server MUST hold the credential to the level of the wildcard whose part before `.*` is longer on items of that type.

**Tests:** `compliance/type-map-ranking.test.ts › decides a type by the wildcard with the longer root when two cover it`.

### `keys-and-oauth/map-global-last`

When `*` is the only entry of a credential's type map that covers a type, the server MUST hold the credential to the level of `*` on items of that type.

**Tests:** `compliance/type-map-ranking.test.ts › applies the global wildcard only where no other entry covers a type`.

### `keys-and-oauth/map-exclusion-carves`

When a credential's type map names `none` for a pattern that a less specific entry granting `read` or `write` also covers, the server MUST leave the items of the types the `none` entry decides out of every read that returns a set.

**Reason:** `keys-and-oauth/map-exact-first`, `keys-and-oauth/map-longest-wildcard` and `keys-and-oauth/map-global-last` decide which entry holds, and a read by id answers such an item as missing (`keys-and-oauth/unreadable-as-missing`).

**Tests:** `compliance/type-map-ranking.test.ts › leaves out what a none entry under a granted wildcard covers, and keeps the rest`.

### `keys-and-oauth/map-wildcard-root`

When a credential's type map names a subtree wildcard, the server MUST apply the wildcard to the type named by its part before `.*` as well as to every type named under it.

**Reason:** `core.media.*` reads as media and everything under it, which is also how a granted scope lists it.

**Tests:** `compliance/type-map-ranking.test.ts › applies core.media.* to core.media itself, and not to a type outside it`.

## An item the key cannot read

### `keys-and-oauth/unreadable-as-missing`

When an operation names by id, in its path or its body, an item whose type the credential may not read, live or in the bin, the server MUST answer exactly as it answers an id no item holds, status, body and headers alike.

**Reason:** The answer says nothing of whether the item exists or what type it is. A key learns its own reach from `GET /keys/current`, never from a refusal. `items/create-id-unreadable`, `edges/end-from-hidden`, `edges/end-to-hidden`, `edges/read-id-from` and `edges/filter-backref-anchor` hold the same for a create, an edge's ends and a filter.

**Tests:** `compliance/unreadable-items.test.ts › an item the key cannot read answers as a missing one`, `compliance/type-permissions.test.ts › a key without reach on the item's type is answered as if the item, its edges and its backrefs were not there`.

### `keys-and-oauth/unreadable-replay`

When a write that answered an unreadable item's `404` is replayed under its `Idempotency-Key`, the server MUST replay the same `404`, as it replays one for an id no item holds.

**Reason:** Releasing the key, as a `403` is released, would tell the two apart.

**Tests:** `compliance/unreadable-items.test.ts › replays a hidden item's 404 under its Idempotency-Key, as it replays a missing id's`.

### `keys-and-oauth/unreadable-bulk-upsert`

When a `POST /items/bulk` entry under `upsert` names as its `id` the id of an item the credential may not read, the server MUST refuse it as a taken id alike for a live and a trashed item, naming nothing of its type.

**Tests:** `compliance/unreadable-items.test.ts › POST /items/bulk naming the id of an item it cannot read answers alike whether the item is live or trashed, and not with its type`.

### `keys-and-oauth/readable-not-writable`

If a credential that may read an item's type and not write it writes the item, then the server MUST answer `403 type_not_permitted`.

**Reason:** The credential already knows the item is there, so the refusal says nothing it did not know.

**Tests:** `compliance/unreadable-items.test.ts › a write to a type the key reads and does not write is still refused 403`, `compliance/type-permissions.test.ts › read-only scoped key cannot DELETE items of that type`.

### `keys-and-oauth/neighbors-omitted`

When `GET /items/{id}?include=neighbors` reaches neighbors whose type the credential may not read, the server MUST leave them out of `neighbors` and count them in `neighbors_omitted`.

**Reason:** A limit accepted: the count says how many there are and never their ids or types.

**Tests:** `compliance/unreadable-items.test.ts › count the neighbors the key cannot read in neighbors_omitted, and leave them out of neighbors`.

## Extension namespaces

An extension namespace is gated twice: by the type map on the item's type, as every item operation is, and then by the extension map. An app's access token is gated the same way, by the maps its scopes give (`keys-and-oauth/extension-scope`). What a credential is answered of an item's extensions is held by `items/extension-answer`, `items/extension-read`, `search-and-filters/export-extensions` and `events/metadata-namespaces`.

### `keys-and-oauth/extension-unreadable-type`

When an extension operation names an item whose type the key may not read, the server MUST answer exactly as for an id no item holds, `404 item_not_found`.

**Tests:** `compliance/extensions.test.ts › answers every door on an item whose type the key does not hold as a missing item, as the item doors answer it`.

### `keys-and-oauth/extension-unreadable-unchanged`

When an extension operation names an item whose type the key may not read, the server MUST leave the item's extensions as they were.

**Tests:** `compliance/extensions.test.ts › answers every door on an item whose type the key does not hold as a missing item, as the item doors answer it`.

### `keys-and-oauth/extension-read-only-type`

If a key that may read an item's type and not write it replaces or deletes one of the item's extension namespaces, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/extensions.test.ts › refuses a replace and a delete to a key that may read the item's type and not write it`.

### `keys-and-oauth/extension-read-only-unchanged`

If a key that may read an item's type and not write it replaces or deletes one of the item's extension namespaces, then the server MUST leave the namespace as it was.

**Tests:** `compliance/extensions.test.ts › refuses a replace and a delete to a key that may read the item's type and not write it`.

### `keys-and-oauth/extension-folder`

If a key holding write on `system.folder` replaces or deletes an extension namespace of a folder, then the server MUST answer `403 type_not_permitted`.

**Reason:** A folder is written through `/folders`, and its extensions take the write fence the item operations put on every `system.*` item (`items/system-types`).

**Tests:** `compliance/extensions.test.ts › refuses a folder's extensions to a key holding write on system.folder, as the item doors refuse the folder`.

### `keys-and-oauth/extension-namespace-map`

If a key holding the item's type and not the namespace at the level an extension operation needs uses that operation, then the server MUST answer `403 forbidden`, naming the namespace and the level in `details.grant`.

**Tests:** `compliance/extensions.test.ts › refuses a key without reach on the namespace`, `compliance/write-refusal-details.test.ts › names the type, edge type or extension namespace and the level the key lacks`.

### `keys-and-oauth/extension-map-only`

The server MUST give a key reach on an extension namespace only through its extension map, by the namespace's name or `*`, whatever the key's label says.

**Tests:** `compliance/extensions.test.ts › grants no namespace to a key relabeled with its name`, `› grants no namespace to a key minted with its name for a label`, `› is reached only by a key whose extension map names it`, `› is not granted by a key whose extension map does not name it`.

### `keys-and-oauth/extension-exact-precedence`

When a key's extension map has an entry for a namespace, the server MUST grant the namespace the level of that entry and not the level of `*`.

**Tests:** `compliance/extension-permission-levels.test.ts › grants a normal %s level on its namespace in place of the wildcard's`, `› keeps an exact read ceiling when minting or updating wildcard write`.

## Minting

### `keys-and-oauth/mint-answer`

When `POST /keys` mints a key, the server MUST answer `201` with the key's `id`, its plaintext `key`, its `label`, its `permissions`, its claimed `sources`, its five maps and its `created_at`.

**Tests:** `compliance/key-management.test.ts › key creation response includes expected fields`, `› every key answer carries its permissions and its maps, empty where it holds nothing`, `› the local command issues an ordinary key without a caller ceiling`.

### `keys-and-oauth/mint-whole-set`

When a working key mints a key from a body naming no permission, map or `sources`, the server MUST give the new key the creator's permissions, five maps and claimed sources.

**Tests:** `compliance/key-management.test.ts › a mint naming no permissions, maps or claims takes the creator's whole set`, `compliance/claimed-sources.test.ts › a mint naming nothing takes the creator's claims`.

### `keys-and-oauth/app-mint-whole-set`

When an app's sign-in mints a key from a body naming no permission, map or `sources`, the server MUST give the new key the type map its grant's scopes give, with no entry for the app's own vendors.

**Reason:** a sign-in reaches its app's own vendors without a scope that names them (`keys-and-oauth/app-reaches-own-vendor`), but a key the app made reaches them only as its own map names them (`keys-and-oauth/app-key-own-vendor`), so a key minted by default stores only what the app was granted.

**Tests:** `compliance/app-vendors.test.ts › mints a key naming no family with the app's grant map, and no entry for the app's own vendor`.

### `keys-and-oauth/mint-names-families`

When a `POST /keys` body names any of `permissions`, the five maps or `sources`, the server MUST give the key exactly what the body names in each family it names, an empty value included, and nothing in each family it leaves out.

**Reason:** A key holds what it was asked for and nothing more, so a key minted with only `permissions` reads and writes no item, and one minted with only a map holds no permission.

**Tests:** `compliance/key-management.test.ts › a mint naming only permissions holds those permissions and no reach`, `› a mint naming a map holds no permission it did not name`, `› a mint naming permissions and one map holds exactly those`, `compliance/claimed-sources.test.ts › a mint naming nothing takes the creator's claims`, `compliance/type-permissions.test.ts › scoped key can create items of permitted type`, `› scoped key cannot create items of non-permitted type`, `compliance/type-scoped-access.test.ts › note-write key can create and read notes but not bookmarks`.

### `keys-and-oauth/mint-ceiling`

If a working key's mint names a permission, or an entry in any of the five maps, that the caller does not hold, then the server MUST answer `403 forbidden` with `details.required_scope` naming the scope that gives it.

**Tests:** `compliance/key-management.test.ts › refuses a mint reaching past what the caller holds`.

### `keys-and-oauth/mint-ceiling-stored`

If a key mints or updates a key with a type map entry that matches a type the caller's own stored type map does not grant at that level, judging a wildcard entry by every type it can match, reading a map that names nothing under `app.*` as granting nothing there where an app or an unknown maker made the caller, then the server MUST answer `403 forbidden` with `details.required_scope` naming it, whatever the caller reaches now.

**Reason:** a key an app made reaches under `app.*` only what its app's grant allows now, so a child judged only by that reach could store an entry its parent never held and gain it when the owner widens the grant.

**Tests:** `compliance/app-vendors.test.ts › refuses a key an app made a mint or an update naming app data its own map does not grant`, `› refuses a parent holding only exact types under a vendor a child holding the vendor's wildcard`.

### `keys-and-oauth/namespace-ceiling`

If a working key's mint or update names an extension namespace at a level the caller does not hold, then the server MUST answer `403 forbidden` with `details.required_scope` naming the scope that gives it.

**Reason:** a sign-in can ask for that scope (`keys-and-oauth/extension-scope`), so a client that reads it can offer to sign in again.

**Tests:** `compliance/key-management.test.ts › refuses a mint reaching past what the caller holds`, `compliance/keys-update.test.ts › refuses a key widening itself past what it holds`, `compliance/extension-permission-levels.test.ts › keeps an exact read ceiling when minting or updating wildcard write`.

### `keys-and-oauth/namespace-ceiling-unnamed`

If a mint or an update of a key is refused for an extension namespace that no scope can name (`keys-and-oauth/extension-scope-form`), then the server MUST name `extension.*` at the level asked in `details.required_scope`.

**Reason:** only the wildcard gives a sign-in such a namespace. `details.grant` names the namespace itself (`errors/grant-ceiling`).

**Tests:** `compliance/write-refusal-details.test.ts › names the map, the entry and the level a mint or an update reaches past, and no grant for a permission`.

### `keys-and-oauth/mint-ceiling-words`

If a mint names a permission or a map entry that the caller does not hold, then the server MUST give in `error.message` the first one it refuses in access words, such as `Read and edit every app’s own data`, followed by its scope in parentheses.

**Reason:** a scope literal alone is not the words the owner approved on the approval page (`GLOSSARY.md`, Access words).

**Tests:** `compliance/key-management.test.ts › names in a refused mint what it reaches in access words and its scope, and says to ask for less or use a key that holds it`, `compliance/app-vendors.test.ts › tells an app minting past its sign-in what it lacks, an extension namespace included, and to ask for less or sign in again`.

### `keys-and-oauth/mint-ceiling-what-to-do`

If a key mints a key naming a permission or a map entry that it does not hold, then the server MUST say in `error.message` to ask for less or to use a key that holds it.

**Tests:** `compliance/key-management.test.ts › names in a refused mint what it reaches in access words and its scope, and says to ask for less or use a key that holds it`.

### `keys-and-oauth/app-mint-ceiling-what-to-do`

If an app's sign-in mints a key naming a permission or a map entry that the sign-in does not hold, then the server MUST say in `error.message` to ask for less or to sign in again asking for it.

**Tests:** `compliance/app-vendors.test.ts › tells an app minting past its sign-in what it lacks, an extension namespace included, and to ask for less or sign in again`.

### `keys-and-oauth/plaintext-once`

The server MUST carry a key's plaintext `key` only in the answer to the mint that created it.

**Tests:** `compliance/key-management.test.ts › key secret is not included in list response`, `› a key holding no permission reads itself, and no other key`, `compliance/keys-update.test.ts › updates the label and the maps in place, never the source`.

### `keys-and-oauth/plaintext-no-store`

When `POST /keys` mints a key, the server MUST send `Cache-Control: no-store` with the `201`.

**Reason:** The plaintext is in that answer and nowhere else, so no cache, shared or in the browser, may keep a copy.

**Tests:** `compliance/key-management.test.ts › the answer to a mint carries the plaintext and forbids a cache keeping it`.

### `keys-and-oauth/own-source-unique`

If a mint names as the new key's own `source` one that another key, neither revoked nor past its `expires_at`, holds as its own, then the server MUST answer `409 conflict` with `details.source` naming it.

**Reason:** A key's own source is stamped on what it writes and is how a file of fixtures or a device tells its items apart. Two keys share a source by claiming it instead.

**Tests:** `compliance/key-management.test.ts › refuses a second key naming as its own a source already in use`.

### `keys-and-oauth/own-source-held`

If a caller holding neither `keys.manage` nor direct owner or local authority mints a key naming as its own `source` one that no live key holds as its own and that a connector registration names, or that holds connector state, connector agreements, purged links or inbound endpoints, then the server MUST answer `403 forbidden` with `details.required_scope` naming `keys.manage` and `details.source` naming the source.

**Reason:** A key whose own source a connector held writes that connector's items as its own. Choosing who succeeds a connector belongs to whoever manages keys. A source nothing holds stays open to `keys.mint`.

**Tests:** `compliance/key-expiry.test.ts › leaves a source a connector holds to keys.manage, and a source never used to keys.mint`.

### `keys-and-oauth/own-source-race`

When several mints name one unused `source` as their own at once, the server MUST answer exactly one of them `201` and the rest `409 conflict`.

**Tests:** `compliance/key-management.test.ts › answers mints racing for one source with one 201 and 409 conflict for the rest`.

### `keys-and-oauth/mint-permission`

If a caller holding neither `keys.mint` nor local authority sends `POST /keys`, then the server MUST answer `403 forbidden` with `details.required_scope` naming `keys.mint`.

**Reason:** `keys.manage` lists, narrows and revokes keys across the instance, and minting a new credential is a different power.

**Tests:** `compliance/key-management.test.ts › minting requires keys.mint`, `compliance/approval-screens.test.ts › lets an app make keys when the person allows Make keys, and keeps Manage every key apart from it, on both pages`, `› refuses to make a key an app that the person allowed Manage every key and not Make keys, and lets it list keys, on both pages`, `› gives an app no power over keys when the person sets the admin level to None, on both pages`.

### `keys-and-oauth/owner-key-mint`

When an app's access token, or a key that carries `oauth_client_id`, holds `keys.manage` and mints a key with `owner_key: true`, the server MUST mint a key that carries no `oauth_client_id`.

**Reason:** An owner signed in through an app reaches every key, and a key that person makes for a connector or a script must outlast that app's sign-in, as a key the local command makes does.

**Tests:** `compliance/owner-keys.test.ts › mints an owner's key from an app that holds keys.manage, and an app's key without owner_key`, `› mints an owner's key from a key an app made that holds keys.manage`, `› makes an owner's key through an app that holds keys.mint and keys.manage, and an app's key without owner_key`.

### `keys-and-oauth/owner-key-manage`

If an app's access token, or a key that carries `oauth_client_id`, that does not hold `keys.manage` sends `POST /keys` with `owner_key: true`, then the server MUST answer `403 forbidden` with `details.required_scope` naming `keys.manage` and mint no key.

**Reason:** A key that no change to the app's access ends is a key the app's grant no longer bounds, which only a caller that reaches every key may make.

**Tests:** `compliance/owner-keys.test.ts › refuses owner_key from an app, or a key an app made, that does not hold keys.manage`, `› decides owner_key on the caller's access when it mints, not when it was read`.

### `keys-and-oauth/owner-key-direct`

When local authority, or a key that carries no `oauth_client_id`, sends `POST /keys` with `owner_key: true`, the server MUST mint the key as it would without `owner_key`, whether or not the caller holds `keys.manage`.

**Reason:** Such a caller mints only owner's keys already, so a client can send `owner_key` without first finding out what kind of credential it holds.

**Tests:** `compliance/owner-keys.test.ts › accepts owner_key from a caller no app made and mints the key it would without it`, `compliance/app-vendors.test.ts › lets an owner's key an app made mint an owner's key by default and on request without keys.manage, each still the app's for vendors`.

### `keys-and-oauth/owner-key-value`

If `POST /keys` names `owner_key` with a value other than `true` or `false`, then the server MUST answer `400 validation_error` with `details.field` naming `owner_key`.

**Tests:** `compliance/owner-keys.test.ts › refuses an owner_key that is not true or false, naming it`.

### `keys-and-oauth/owner-key-audited`

When `POST /keys` mints a key with `owner_key: true`, the server MUST record `owner_key: true` in the `details` of the mint's `key.create` audit entry.

**Tests:** `compliance/owner-keys.test.ts › records owner_key in the audit entry of the mint`.

### `keys-and-oauth/key-operations-permission`

If a caller holding none of `keys.mint`, `keys.manage` and local authority lists, updates or revokes keys, then the server MUST answer `403 forbidden` with `details.required_scope` naming `keys.mint`.

**Tests:** `compliance/key-management.test.ts › list keys requires keys.mint`, `› revoke key requires keys.mint`, `compliance/keys-update.test.ts › refuses a caller without keys.mint`.

### `keys-and-oauth/mint-invalid-level`

If a key body names a map level the map does not take, then the server MUST answer `400 validation_error` with `details.errors[].path` naming the entry.

**Tests:** `compliance/type-scoped-access.test.ts › rejects invalid permission values in key creation`.

### `keys-and-oauth/type-map-name`

If the type map of a key body names anything but `*`, an identifier `types/id-grammar` takes or a subtree wildcard over a first segment a type can have, then the server MUST answer `400 validation_error` with `details.errors[].path` naming the entry.

**Reason:** A name no type can have, such as `edge.x`, `keys.*` or `Core.Note`, grants nothing, and the key would list it beside the access it does hold.

**Tests:** `compliance/type-map-ranking.test.ts › refuses a name no type can have, on a mint and an update, naming the entry`.

### `keys-and-oauth/type-map-name-unregistered`

When the type map of a key body names a valid type identifier that nothing registers, the server MUST take it.

**Reason:** A key can be made before the type it is for is registered.

**Tests:** `compliance/type-map-ranking.test.ts › takes a valid name nothing registers`.

## Updating and revoking

### `keys-and-oauth/update-in-place`

When `PATCH /keys/{id}` names `label`, `default_tier`, `sources` or a permission family, the server MUST replace each field it names and leave each field it does not name as it was.

**Tests:** `compliance/keys-update.test.ts › updates the label and the maps in place, never the source`, `compliance/claimed-sources.test.ts › answers a key's claims on the mint, the listing and the update`.

### `keys-and-oauth/update-empty-family`

When `PATCH /keys/{id}` names a family empty, the server MUST leave the key holding nothing in that family.

**Reason:** A key minted too wide is narrowed in place rather than revoked and minted again.

**Tests:** `compliance/keys-update.test.ts › takes every permission and map from a key named empty`.

### `keys-and-oauth/update-source-fixed`

If a `PATCH /keys/{id}` body names `source`, then the server MUST answer `400 validation_error`.

**Reason:** A key's own source is stamped on every item it wrote, so a key that needs another source is a new key.

**Tests:** `compliance/keys-update.test.ts › refuses a change of source`.

### `keys-and-oauth/update-ceiling`

If a working key's update gives a key a permission, or an entry in any of the five maps, that the caller does not hold, then the server MUST answer `403 forbidden` with `details.required_scope` naming the scope that gives it.

**Tests:** `compliance/keys-update.test.ts › refuses a key widening itself past what it holds`.

### `keys-and-oauth/update-ceiling-unchanged`

If a working key's update gives a key a permission, or an entry in any of the five maps, that the caller does not hold, then the server MUST leave the key as it was.

**Tests:** `compliance/keys-update.test.ts › refuses a key widening itself past what it holds`.

### `keys-and-oauth/manage-narrows-only`

If a caller holding `keys.manage`, and neither `keys.mint` nor local authority, updates a key to hold a permission, map entry or claimed source the key does not already hold, then the server MUST answer `403 forbidden`.

**Reason:** `keys.manage` reaches every key so that it can take access away, and a power to add access to any key would be a power to mint. A later expiry adds no permission, map entry or source, so `keys.manage` may lengthen a key's life (`keys-and-oauth/expiry-manage-lengthens`) and still never widens its reach.

**Tests:** `compliance/keys-update.test.ts › only narrows a key for a caller acting through keys.manage`, `compliance/owner-keys.test.ts › narrows a key through keys.manage alone, and says the key does not hold what a widening adds`, `› narrows only, through an app that holds keys.manage and not keys.mint`.

### `keys-and-oauth/manage-narrows-says-why`

If `keys-and-oauth/manage-narrows-only` refuses an update, then the server MUST answer with `details.required_scope` naming the first permission or map entry the update adds, or `details.source` naming the first claimed source, and a message saying that the key does not hold it and that widening a key needs `keys.mint`.

**Reason:** The caller may hold what it asked to add, so a refusal that said the caller lacks it would send the caller looking for access it already has.

**Tests:** `compliance/owner-keys.test.ts › narrows a key through keys.manage alone, and says the key does not hold what a widening adds`.

### `keys-and-oauth/mint-and-manage-widens`

When a caller holding both `keys.mint` and `keys.manage` widens a key that no app made and that expires no later than the caller, without `narrow_only`, so that the key holds only permissions and map entries the caller holds and claims only sources the caller may grant, the server MUST update the key.

**Reason:** `keys.mint` gives access within the caller's own and `keys.manage` reaches every key, so a caller holding both does at least what either allows.

**Tests:** `compliance/owner-keys.test.ts › widens a key within its caller through keys.mint, with keys.manage or without it`, `› widens a key through an app that holds keys.mint and keys.manage`.

### `keys-and-oauth/mint-and-manage-ceiling`

If a caller holding both `keys.mint` and `keys.manage`, and not local authority, widens a key so that it would hold a permission or map entry the caller does not hold, then the server MUST answer `403 forbidden` with `details.required_scope` naming the first one, and leave the key as it was.

**Reason:** A widening gives a key what a mint would, within the caller's own access. Holding `keys.manage` as well lets a caller reach every key, not give a key more than the caller holds.

**Tests:** `compliance/owner-keys.test.ts › holds a widening by keys.mint and keys.manage to the caller's own access`.

### `keys-and-oauth/app-key-narrows-only`

If an update would give a key an app made a permission, map entry or claimed source the key does not already hold, then the server MUST answer `403 forbidden`, whoever the caller is.

**Reason:** The consent screen tells a person that a key an app makes holds what the app held and never more, and that promise is worth something only if no credential can lift it. A later expiry lifts nothing the key reaches, so a caller holding `keys.manage` may lengthen it (`keys-and-oauth/expiry-manage-lengthens`).

**Tests:** `compliance/key-reach.test.ts › a signed-in app gives a key within its reach a permission its grant holds, and no other`, `compliance/claimed-sources.test.ts › never widens a key an app made to a new source`, `compliance/owner-keys.test.ts › never widens a key an app made, whoever holds keys.mint and keys.manage`.

### `keys-and-oauth/update-narrow-only`

If `PATCH /keys/{id}` names `narrow_only: true` and would give the key a permission, map entry or claimed source the key does not hold, then the server MUST answer `403 forbidden`, whoever the caller is.

**Reason:** A caller narrowing access may have read the key before another change. The update must not restore access the key has since lost.

**Tests:** `compliance/keys-update.test.ts › refuses an update that widens a key when it names narrow_only`.

### `keys-and-oauth/update-narrow-only-unchanged`

If `PATCH /keys/{id}` names `narrow_only: true` and would give the key a permission, map entry or claimed source the key does not hold, then the server MUST leave the key as it was.

**Tests:** `compliance/keys-update.test.ts › refuses an update that widens a key when it names narrow_only`.

### `keys-and-oauth/update-narrow-only-applies`

When `PATCH /keys/{id}` names `narrow_only: true` and would give the key nothing it does not hold, no `expires_at` later than its own or `null` when it has one, and no `enforcement_override` other than its own, the server MUST update the key as it would without `narrow_only`.

**Reason:** A denial beside a wildcard counts as held, so an update that carries each held denial forward is a narrowing, and one that drops a denial is not.

**Tests:** `compliance/keys-update.test.ts › refuses an update that widens a key when it names narrow_only`.

### `keys-and-oauth/update-narrow-only-levers`

If `PATCH /keys/{id}` names `narrow_only: true` and an `enforcement_override` other than the key's own, including `null` for a key that has one, then the server MUST answer `403 forbidden` and leave the key as it was, whoever the caller is.

**Reason:** Whether levers are looser than the key's own depends on the instance's levers, which a lever left out or `null` falls back to and which can change, so the server refuses any change to them rather than judging its direction. A caller without `config.manage` is refused for naming `enforcement_override` at all, whatever its value; one that holds it is refused only a value other than the key's own.

**Tests:** `compliance/keys-update.test.ts › refuses a change to a key's write rules when it names narrow_only`.

### `keys-and-oauth/key-unknown`

When `PATCH` or `DELETE /keys/{id}` names a well-formed id that no key within the caller's reach holds, the server MUST answer `404 key_not_found`.

**Tests:** `compliance/keys-update.test.ts › answers 404 for an unknown key and 400 for a malformed id`, `compliance/key-reach.test.ts › cannot revoke a key beyond its reach, and is answered as for no key`.

### `keys-and-oauth/key-malformed-id`

When `PATCH` or `DELETE /keys/{id}` names a malformed id, the server MUST answer `400 validation_error`.

**Tests:** `compliance/keys-update.test.ts › answers 404 for an unknown key and 400 for a malformed id`, `compliance/declared-refusals.test.ts › is refused 400 on the key and blob-copy doors`.

### `keys-and-oauth/revoke-answer`

When `DELETE /keys/{id}` revokes a key, the server MUST answer `200` with `ok: true`.

**Tests:** `compliance/key-management.test.ts › revoke key: create, use, revoke, retry fails with 401`.

### `keys-and-oauth/revoke-immediate`

When a key has been revoked, the server MUST answer the next request bearing it `401 unauthorized`.

**Reason:** What the key queued or holds open ends with it: `items/job-credential-lost` holds its bulk actions, `events/credential-revoked` its event streams and `search-and-filters/export-credential-ended` its exports.

**Tests:** `compliance/key-management.test.ts › revoke key: create, use, revoke, retry fails with 401`.

### `keys-and-oauth/revoke-twice`

When `DELETE /keys/{id}` names a key that is already revoked, the server MUST answer `404 key_not_found`, with a message saying it was already revoked only to a caller holding `keys.manage` or local authority.

**Reason:** A revoked key's reach cannot be measured, so a caller acting through `keys.mint` is told what it would be told of a key it never reached.

**Tests:** `compliance/key-reach.test.ts › answers a second revoke as an unknown key, and tells keys.manage the key was already revoked`.

### `keys-and-oauth/last-used-new`

When a key is minted, the server MUST answer its `last_used_at` as `null`.

**Tests:** `compliance/key-last-used.test.ts › new key has null or absent last_used_at`.

### `keys-and-oauth/last-used-set`

When a key's authenticated use has been recorded, the server MUST answer its `last_used_at` on `GET /keys` as the observed request time in ISO 8601 UTC.

**Reason:** Usage is recorded asynchronously and coalesced for one hour. Contention, storage failure or a full bounded queue can leave the previous timestamp or `null`; a later use retries recording without deciding whether authentication succeeds.

**Tests:** `compliance/key-last-used.test.ts › last_used_at is set after first use`, `› last_used_at is a valid ISO 8601 timestamp`, `› last_used_at appears in list response`.

## Expiry

A key's `expires_at` is when it stops working, or `null` where it never does. `POST /keys` and `PATCH /keys/{id}` may name it.

### `keys-and-oauth/mint-expiry`

When `POST /keys` names an `expires_at` ahead of now, the server MUST mint the key with that `expires_at`.

**Tests:** `compliance/key-expiry.test.ts › is minted with the expiry named, and answers it in UTC on the mint, the listing and its own read`.

### `keys-and-oauth/mint-no-expiry`

When a caller that has no `expires_at` of its own sends `POST /keys` with no `expires_at`, the server MUST mint the key with an `expires_at` of `null`.

**Reason:** A caller with an expiry of its own gives the key it mints that expiry (`keys-and-oauth/expiry-inherited`); every other key is minted to last until it is revoked.

**Tests:** `compliance/key-expiry.test.ts › is minted with a null expiry where the caller has none and the body names none`.

### `keys-and-oauth/expiry-utc`

When `POST /keys` or `PATCH /keys/{id}` names an `expires_at`, the server MUST answer it in UTC at millisecond precision, as `YYYY-MM-DDTHH:mm:ss.sssZ`.

**Tests:** `compliance/key-expiry.test.ts › is minted with the expiry named, and answers it in UTC on the mint, the listing and its own read`.

### `keys-and-oauth/expiry-invalid`

If `POST /keys` or `PATCH /keys/{id}` names an `expires_at` string that is not an RFC 3339 date-time, as `items/occurred-at-form` states, then the server MUST answer `400 validation_error` with `details.field` `expires_at`.

**Tests:** `compliance/key-expiry.test.ts › refuses an expires_at that %s, naming the field, on a mint and on an update`, `› takes an expiry written with a lowercase t or z, as RFC 3339 allows, on a mint and on an update`.

### `keys-and-oauth/expiry-range`

If `POST /keys` or `PATCH /keys/{id}` names an `expires_at` whose UTC year is outside 0000 to 9999, then the server MUST answer `400 validation_error` with `details.field` `expires_at`.

**Tests:** `compliance/key-expiry.test.ts › refuses an expires_at that %s, naming the field, on a mint and on an update`.

### `keys-and-oauth/expiry-past`

If `POST /keys` or `PATCH /keys/{id}` names an `expires_at` that is not ahead of the time of the request, then the server MUST answer `400 validation_error` with `details.field` `expires_at`.

**Reason:** A key given a time that has passed is dead on arrival, and revoking is how a key is ended on purpose.

**Tests:** `compliance/key-expiry.test.ts › refuses an expires_at that %s, naming the field, on a mint and on an update`.

### `keys-and-oauth/expiry-refused-unchanged`

If `PATCH /keys/{id}` is refused for its `expires_at`, then the server MUST leave the key's `expires_at` as it was.

**Tests:** `compliance/key-expiry.test.ts › refuses an expires_at that %s, naming the field, on a mint and on an update`.

### `keys-and-oauth/update-expiry`

When `PATCH /keys/{id}` names an `expires_at` ahead of now, the server MUST replace the key's `expires_at` with it.

**Tests:** `compliance/key-expiry.test.ts › replaces it, clears it with null, and leaves it as it was where the update names none`.

### `keys-and-oauth/update-expiry-clear`

When `PATCH /keys/{id}` names an `expires_at` of `null`, the server MUST clear the key's `expires_at`, so the key never expires.

**Tests:** `compliance/key-expiry.test.ts › replaces it, clears it with null, and leaves it as it was where the update names none`.

### `keys-and-oauth/update-expiry-omitted`

When `PATCH /keys/{id}` names no `expires_at`, the server MUST leave the key's `expires_at` as it was.

**Tests:** `compliance/key-expiry.test.ts › replaces it, clears it with null, and leaves it as it was where the update names none`.

### `keys-and-oauth/expired-refused`

When a key is past its `expires_at`, the server MUST answer a request bearing it `401 unauthorized`.

**Tests:** `compliance/key-expiry.test.ts › is refused 401, left out of the listing, and answered 404 key_not_found to an update or a revoke`, `› is refused 401 once the expiry it was minted with comes`.

### `keys-and-oauth/expired-named`

When a request bears the secret of a key that is past its `expires_at` and not revoked, the server MUST carry that `expires_at` in `details.expired_at` of the `401 unauthorized`.

**Reason:** a person whose key stopped working can tell an expired key from a mistyped one and knows to use another key. Only the key's own secret reaches this answer, so it tells nothing to anyone who does not already hold the key.

**Tests:** `compliance/key-expiry.test.ts › names when it expired to a request bearing its own secret, and nothing to a secret no key holds`, `compliance/app-vendors.test.ts › names when the key expired at both vendor doors, as GET /keys/current does`.

### `keys-and-oauth/unknown-secret-unnamed`

If a request bears a secret that no unrevoked key holds, then the server MUST answer `401 unauthorized` with no `details`.

**Reason:** a guessed or revoked secret learns nothing of any key.

**Tests:** `compliance/key-expiry.test.ts › names when it expired to a request bearing its own secret, and nothing to a secret no key holds`, `› names no expiry once the key is revoked`.

### `keys-and-oauth/expired-unlisted`

When a key is past its `expires_at`, the server MUST leave it out of `GET /keys`.

**Tests:** `compliance/key-expiry.test.ts › is refused 401, left out of the listing, and answered 404 key_not_found to an update or a revoke`.

### `keys-and-oauth/expired-source-free`

When a mint names as the new key's own `source` one that only keys past their `expires_at` hold as their own, the server MUST mint the key unless `keys-and-oauth/own-source-held` refuses it.

**Reason:** A key past its `expires_at` answers as unknown to a revoke, so nothing else could free its source for the key that replaces it.

**Tests:** `compliance/key-expiry.test.ts › gives up its own source to the next mint, and holds it until then`.

### `keys-and-oauth/expired-source-revoked`

When a mint takes a `source` from keys past their `expires_at`, the server MUST record a `key.revoke` audit entry for each of those keys, with `resource_id` naming it.

**Reason:** The mint revokes those keys, and their webhook subscriptions go with them, as with any revoke. A key's own source is held while it is not revoked.

**Tests:** `compliance/key-expiry.test.ts › gives up its own source to the next mint, and holds it until then`.

### `keys-and-oauth/expired-unknown`

When `PATCH` or `DELETE /keys/{id}` names a key past its `expires_at`, the server MUST answer `404 key_not_found`, whoever the caller is.

**Reason:** A key whose time has passed cannot be given a new one; a new key is minted instead.

**Tests:** `compliance/key-expiry.test.ts › is refused 401, left out of the listing, and answered 404 key_not_found to an update or a revoke`, `› answers 404 key_not_found to an update that would clear its expiry, and stays past it`.

### `keys-and-oauth/expired-unchanged`

When `PATCH` or `DELETE /keys/{id}` names a key past its `expires_at`, the server MUST leave the key as it was, whoever the caller is.

**Tests:** `compliance/key-expiry.test.ts › is refused 401, left out of the listing, and answered 404 key_not_found to an update or a revoke`, `› answers 404 key_not_found to an update that would clear its expiry, and stays past it`.

## A key's life is held to its maker's

### `keys-and-oauth/expiry-inherited`

When a key that has an `expires_at` sends `POST /keys` with no `expires_at`, the server MUST mint the key with the sender's `expires_at`.

**Reason:** A key that expires could otherwise outlast itself by minting a copy of what it holds that never expires.

**Tests:** `compliance/key-expiry.test.ts › mints a key that expires when its own does where the body names none, and no later where it names one`.

### `keys-and-oauth/expiry-mint-ceiling`

If a key that has an `expires_at` sends `POST /keys` naming an `expires_at` later than its own, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/key-expiry.test.ts › mints a key that expires when its own does where the body names none, and no later where it names one`.

### `keys-and-oauth/expiry-update-ceiling`

If a key that has an `expires_at` and does not hold `keys.manage` sends `PATCH /keys/{id}` naming an `expires_at` later than its own, or `null`, then the server MUST answer `403 forbidden` and leave the key as it was.

**Reason:** A key that could move its own expiry, or the expiry of a key it made, would hold the bound only until it chose not to. A caller holding `keys.manage` is held by `keys-and-oauth/expiry-manage-ceiling` instead.

**Tests:** `compliance/key-expiry.test.ts › neither lengthens nor clears the expiry of a key, its own included, and leaves the key as it was`.

### `keys-and-oauth/expiry-manage-ceiling`

If a caller that has an `expires_at` and holds `keys.manage` sends `PATCH /keys/{id}` for a key that has an `expires_at`, naming an `expires_at` later than both its own and that key's, or `null`, then the server MUST answer `403 forbidden` and leave the key as it was.

**Reason:** What a credential that expires gives a key ends when that credential does. A shorter expiry gives a key nothing, so a caller holding `keys.manage` may shorten any key, even to a time past its own.

**Tests:** `compliance/key-expiry.test.ts › lengthens a key up to its own expiry, and is refused one past it or none`, `compliance/owner-keys.test.ts › holds a widening by keys.mint and keys.manage to the caller's own expiry`.

### `keys-and-oauth/expiry-widen-ceiling`

If a key that has an `expires_at` sends `PATCH /keys/{id}` naming no `expires_at`, to give a key whose `expires_at` is later than its own, or `null`, a permission, map entry or claimed source that key does not already hold, then the server MUST answer `403 forbidden` and leave the key as it was.

**Reason:** What a key that expires gives another key ends when it does. An update that only narrows a key, or changes its label or tier, gives it nothing, and an update naming an `expires_at` is held by `keys-and-oauth/expiry-update-ceiling` or `keys-and-oauth/expiry-manage-ceiling`. A change to `enforcement_override` is held to `config.manage` instead (`keys-and-oauth/levers-permission`), which already changes the instance's own levers for good.

**Tests:** `compliance/key-expiry.test.ts › gives a key that outlives it nothing more, unless the update names an expires_at no later than its own, and still narrows or relabels it`, `› widens a key that expires no later than it, and a key that never expires widens any key it reaches`, `compliance/stored-times.test.ts › answers 500 internal_error to an update that widens a key whose stored expiry does not read, and leaves the key as it was`, `compliance/owner-keys.test.ts › holds a widening by keys.mint and keys.manage to the caller's own expiry`.

### `keys-and-oauth/expiry-manage-lengthens`

When local authority, or a caller holding `keys.manage` that has no `expires_at` of its own, sends `PATCH /keys/{id}` naming a later `expires_at`, or `null`, the server MUST replace the key's `expires_at` with it, whether or not an app made the key.

**Reason:** A later expiry adds no reach, destroys nothing and is undone by shortening the key or revoking it, so it needs no recent sign-in.

**Tests:** `compliance/key-expiry.test.ts › lengthens and clears the expiry of a key a key made, refuses either under narrow_only, and the key's secret still works`, `› lengthens or clears the expiry of a key that no app made`, `› is lengthened and cleared by local authority and by a signed-in app that holds keys.manage, and its secret still works`.

### `keys-and-oauth/expiry-manage-within`

When a caller holding `keys.manage` that has an `expires_at` sends `PATCH /keys/{id}` naming an `expires_at` later than the key's and no later than its own, the server MUST replace the key's `expires_at` with it, whether or not an app made the key.

**Tests:** `compliance/key-expiry.test.ts › lengthens a key up to its own expiry, and is refused one past it or none`.

### `keys-and-oauth/expiry-change-keeps-secret`

When `PATCH /keys/{id}` replaces a key's `expires_at` with a later one or `null`, the server MUST authenticate a request bearing the secret the key already had.

**Reason:** The secret does not change, so nothing that uses the key has to change.

**Tests:** `compliance/key-expiry.test.ts › lengthens and clears the expiry of a key a key made, refuses either under narrow_only, and the key's secret still works`, `› is lengthened and cleared by local authority and by a signed-in app that holds keys.manage, and its secret still works`.

### `keys-and-oauth/expiry-app-key-narrows`

If a caller holding neither `keys.manage` nor local authority sends `PATCH /keys/{id}` for a key an app made that has an `expires_at`, naming an `expires_at` later than it or `null`, then the server MUST answer `403 forbidden` and leave the key as it was.

**Reason:** `keys.mint` lengthens a key only as it widens one, and `keys-and-oauth/app-key-narrows-only` holds a key an app made to what the app gave it.

**Tests:** `compliance/key-expiry.test.ts › is refused a later expiry or none by a caller that does not hold keys.manage, and is shortened`.

### `keys-and-oauth/expiry-narrow-only-narrows`

If `PATCH /keys/{id}` names `narrow_only: true` for a key that has an `expires_at`, naming an `expires_at` later than it or `null`, then the server MUST answer `403 forbidden` and leave the key as it was, whoever the caller is.

**Reason:** `keys-and-oauth/update-narrow-only` holds for a key's life as for its reach: an update based on an earlier read must not lengthen the key's current life.

**Tests:** `compliance/key-expiry.test.ts › is shortened or given when the key has none, and refused a later expiry or none`, `› lengthens and clears the expiry of a key a key made, refuses either under narrow_only, and the key's secret still works`.

## Authentication

### `keys-and-oauth/no-credential`

When a request carrying no credential reaches an operation the API document publishes as taking one, the server MUST answer `401 unauthorized`, whatever its path, query and body.

**Tests:** `compliance/unauthenticated.test.ts › answers 401 unauthorized on each of them`, `compliance/auth.test.ts › returns 401 when no auth header is provided`.

### `keys-and-oauth/unknown-credential`

When a request bears a credential that is no live key and no live access token, the server MUST answer `401 unauthorized`.

**Tests:** `compliance/auth.test.ts › returns 401 for an invalid API key`, `compliance/key-management.test.ts › revoke key: create, use, revoke, retry fails with 401`.

### `keys-and-oauth/permission-before-body`

When an admitted credential lacks what an operation requires of every caller, the server MUST answer `403` before it judges the request's path, query or body.

**Reason:** A refusal that depended on the request would tell a caller that may not use the operation something about what lies behind it.

**Tests:** `compliance/key-management.test.ts › refuses a key that may not use a door 403 before it reads the request`.

### `keys-and-oauth/health-open`

The server MUST answer `GET /health` without a credential.

**Tests:** `compliance/instance.test.ts › answers /health without a credential and names its components`.

### `keys-and-oauth/document-open`

The server MUST answer `GET /openapi.json` without a credential with the same document a credentialed read gets.

**Tests:** `compliance/instance.test.ts › serves its OpenAPI document, with and without a credential`.

## The calling key

### `keys-and-oauth/current-key`

When a key sends `GET /keys/current`, the server MUST answer that key's `id`, `source`, `permissions`, five maps, claimed `sources` and `default_tier`, without its plaintext, whatever the key holds.

**Reason:** A process handed a key can check it holds what it should and no more, which a key holding no permission cannot do at `GET /keys`.

**Tests:** `compliance/key-management.test.ts › a key holding no permission reads itself, and no other key`, `› every key answer carries its permissions and its maps, empty where it holds nothing`.

### `keys-and-oauth/current-key-app`

If a signed-in app's access token sends `GET /keys/current`, then the server MUST answer `403 forbidden`.

**Reason:** An access token is not a key. An app reads what it holds from the `scope` its token answer carried.

**Tests:** `compliance/declared-refusals.test.ts › cannot register a connector`.

## The shape of a key

### `keys-and-oauth/key-answer-fields`

The server MUST carry `permissions`, claimed `sources` and each of the five maps on every answer that holds a key, empty where the key holds nothing.

**Reason:** An empty list is never left for a reader to tell from a missing one, and the published `KeyResponse` and `ApiKey` declare each field required.

**Tests:** `compliance/key-management.test.ts › every key answer carries its permissions and its maps, empty where it holds nothing`.

### `keys-and-oauth/key-expires-field`

The server MUST carry `expires_at` on `POST /keys`, `GET /keys`, `GET /keys/current` and the answer to `PATCH /keys/{id}`, `null` on a key that has none.

**Tests:** `compliance/key-management.test.ts › every key answer carries its permissions and its maps, empty where it holds nothing`.

### `keys-and-oauth/app-key-origin`

The server MUST carry `oauth_client_id`, naming the app's `client_id`, on every answer that holds a key an app minted, or a key minted by such a key, without `owner_key: true`.

**Reason:** A client that must not run on an app's key tells one by this field, and minting another key from an app's key does not shed the app's ceiling.

**Tests:** `compliance/key-oauth-client.test.ts › names the client an app minted the key through, on every door that answers a key`.

### `keys-and-oauth/app-key-origin-absent`

The server MUST leave `oauth_client_id` out of every answer that holds a key no app minted, or a key minted with `owner_key: true`.

**Tests:** `compliance/key-oauth-client.test.ts › is absent from a key no app minted, on every door that answers a key`, `compliance/owner-keys.test.ts › mints an owner's key from an app that holds keys.manage, and an app's key without owner_key`.

## A key's own levers

A key may carry any of the instance's three enforcement levers in `enforcement_override`, in the shape `/config` gives them: `strict_mode` with its `types`, and `source_allowlist` and `source_filter` each with `types` and `sources`.

### `keys-and-oauth/levers-replace`

Where a key carries a lever, the server MUST hold that key's writes to the key's lever in place of the instance's, looser or stricter.

**Tests:** `compliance/schema-enforcement.test.ts › replaces the instance's lever for the key, loosening as well as tightening`.

### `keys-and-oauth/levers-unset`

Where a key does not carry a lever, the server MUST hold that key's writes to the instance's lever.

**Tests:** `compliance/schema-enforcement.test.ts › leaves a lever it does not set to the instance`.

### `keys-and-oauth/levers-permission`

If a caller holding neither `config.manage` nor local authority mints or updates a key with a body naming `enforcement_override`, then the server MUST answer `403 forbidden` with `details.required_scope` naming `config.manage`.

**Reason:** A key's levers can be looser than the instance's, so setting them is a change to how the instance is enforced, which only a caller that may change the instance's own levers makes.

**Tests:** `compliance/schema-enforcement.test.ts › refuses a mint or an update naming levers to a caller without config.manage`, `› an app holding config.manage sets a key's levers looser than the instance's, and one without it is refused`.

### `keys-and-oauth/levers-permission-unchanged`

If a caller holding neither `config.manage` nor local authority mints or updates a key with a body naming `enforcement_override`, then the server MUST create no key and change none.

**Tests:** `compliance/schema-enforcement.test.ts › refuses a mint or an update naming levers to a caller without config.manage`, `› an app holding config.manage sets a key's levers looser than the instance's, and one without it is refused`.

### `keys-and-oauth/levers-not-inherited`

When a mint names no `enforcement_override`, the server MUST give the key no levers, whatever its creator carries.

**Tests:** `compliance/schema-enforcement.test.ts › is not taken from the creator by a mint naming none`.

### `keys-and-oauth/levers-replaced-whole`

When an update names `enforcement_override`, the server MUST replace the key's levers whole, and clear them when it names `null`.

**Tests:** `compliance/schema-enforcement.test.ts › reads back on the mint, the listing, the key itself and the update, is replaced whole and cleared by null`.

### `keys-and-oauth/levers-missing-field`

If a lever in a mint or an update lacks `types` or `sources`, then the server MUST answer `400 missing_required_field` with `details.field` naming it in full, such as `enforcement_override.source_filter.types`.

**Tests:** `compliance/schema-enforcement.test.ts › names the field a lever lacks, on the mint and on the update`.

### `keys-and-oauth/levers-missing-unchanged`

If a lever in a mint or an update lacks `types` or `sources`, then the server MUST create no key and change none.

**Tests:** `compliance/schema-enforcement.test.ts › names the field a lever lacks, on the mint and on the update`.

### `keys-and-oauth/levers-answered`

The server MUST answer a key's levers under `enforcement_override` on the mint, the listing, `GET /keys/current` and the update, and leave the field out for a key carrying none.

**Tests:** `compliance/schema-enforcement.test.ts › reads back on the mint, the listing, the key itself and the update, is replaced whole and cleared by null`.

## Claimed sources

A key may claim sources besides its own, and a write may name one it claims (`items/source-claimed`).

Who may grant a claim depends on the caller: local authority (`keys-and-oauth/claims-direct`), a working key or an app holding `keys.manage` and `keys.mint` (`keys-and-oauth/claims-manage`), and any other working key or app (`keys-and-oauth/claims-ceiling`). A browser session mints and updates no key.

### `keys-and-oauth/claims-answered`

The server MUST take `sources` on `POST /keys` and `PATCH /keys/{id}`, and answer it on the mint, the listing and the update.

**Tests:** `compliance/claimed-sources.test.ts › answers a key's claims on the mint, the listing and the update`.

### `keys-and-oauth/claims-once`

When a mint or an update names a claim more than once, the server MUST hold it once, in the order it was first named.

**Tests:** `compliance/claimed-sources.test.ts › holds a claim named twice once, on the mint and on the update`.

### `keys-and-oauth/claims-bounds`

If a mint or an update names more than 1,000 claims, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/claimed-sources.test.ts › refuses a mint or an update claiming more than 1,000 sources`.

### `keys-and-oauth/claims-bounds-unchanged`

If a mint or an update names more than 1,000 claims, then the server MUST create no key and change none.

**Tests:** `compliance/claimed-sources.test.ts › refuses a mint or an update claiming more than 1,000 sources`.

### `keys-and-oauth/claims-entry`

If a mint names a claim that is empty once trimmed or longer than 200 characters, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/claimed-sources.test.ts › refuses a claim that is empty or longer than a source may be, and trims one`.

### `keys-and-oauth/claims-trimmed`

When a mint names a claim with spaces around it, the server MUST store the claim trimmed.

**Tests:** `compliance/claimed-sources.test.ts › refuses a claim that is empty or longer than a source may be, and trims one`.

### `keys-and-oauth/claims-ceiling`

If a working key or an app that does not hold `keys.manage` mints or updates a key to claim a source other than the caller's own `source` and its own claims, then the server MUST answer `403 forbidden` with `details.source` naming the first such source.

**Tests:** `compliance/claimed-sources.test.ts › refuses a mint or an update claiming a source its caller does not hold`, `compliance/owner-keys.test.ts › grants any source as a claim through keys.manage, on a mint and on an update`, `› grants a claim through an app that holds keys.manage, and refuses it to one that does not`.

### `keys-and-oauth/claims-manage`

When a working key or an app holding `keys.manage` and `keys.mint` mints a key, or updates a key no app made without `narrow_only`, to claim any source outside the reserved prefixes, the server MUST grant it.

**Reason:** `keys.manage` reaches every key and every source's name and mark, so it decides which keys share a source, as local authority does.

**Tests:** `compliance/owner-keys.test.ts › grants any source as a claim through keys.manage, on a mint and on an update`, `› grants any source as a claim through an app that holds keys.manage`, `› grants a claim through an app that holds keys.manage, and refuses it to one that does not`.

### `keys-and-oauth/claims-direct`

When local authority mints a key, or updates a key no app made, the server MUST grant any source outside the reserved prefix.

**Tests:** `compliance/claimed-sources.test.ts › refuses a mint or an update claiming a source its caller does not hold`, `› grants a source under any other prefix, connector: included`.

### `keys-and-oauth/claims-own-elsewhere`

If a mint names as the new key's own `source` one another key claims, and the caller could not grant that claim, then the server MUST answer `403 forbidden` with `details.source` naming it.

**Reason:** A key writes under its own source as surely as under a claim, so naming it as the source would take a claim the caller was refused.

**Tests:** `compliance/claimed-sources.test.ts › refuses a key whose own source another key claims, unless its caller could grant it`, `compliance/owner-keys.test.ts › takes as a key's own source one another key claims, through keys.manage`.

### `keys-and-oauth/claims-reserved`

If a mint or an update names a claim or an own `source` that, after trimming whitespace and ignoring case, starts with `oauth:`, `restored:`, `connector-host:` or `import:`, then the server MUST answer `400 validation_error`, whoever the caller is.

**Reason:** An OAuth source names an app's identity, which no key earns by naming it. A restored source records history without granting any credential authority over it. A connector host's source names the host whose key holds it (`plugins/host-key-holds`). An import source belongs to no credential: every credential that may write its type may already name one (`items/source-import`). A key keeps an own source or a claim it held before a prefix was reserved.

**Tests:** `compliance/claimed-sources.test.ts › refuses a reserved prefix, even to the owner`, `compliance/owner-keys.test.ts › refuses a reserved prefix through keys.manage`.

### `keys-and-oauth/host-permission-refused`

If a mint or an update names `connectors.host` in `permissions`, then the server MUST answer `400 validation_error`, whoever the caller is.

**Reason:** the permission is given only to a connector host's own key, when its one-time link is redeemed (`plugins/host-key-holds`), and a key holding it with no host would reach nothing.

**Tests:** `compliance/connector-hosts.test.ts › refuses connectors.host to a key mint or update, from local authority too`.

### `keys-and-oauth/plugin-source-held`

If a mint names as its own `source`, or a mint or an update names as a claim, the source of an installed plugin's connector, then the server MUST answer `409 connector_source_held` with `details.source` and `details.plugin` naming the plugin, whoever the caller is.

**Reason:** the source belongs to the plugin, so the only key that holds it is the one the connector's host mints (`plugins/host-mint-holds`).

**Tests:** `compliance/plugin-connectors.test.ts › refuses a key mint or a claim of a source a plugin's connector holds, naming the plugin`.

### `keys-and-oauth/claims-case`

The server MUST compare a key's own `source` with another key's claims exactly, case included.

**Tests:** `compliance/claimed-sources.test.ts › compares a key's own source with another key's claim case included`.

### `keys-and-oauth/claims-narrowed`

If a key whose claim was taken away creates or upserts by natural key under that source, then the server MUST answer `403 forbidden` with `details.source`.

**Reason:** A claim is not unique, so two separately enrolled devices can share natural keys (`items/natural-key-upsert`), and narrowing one takes effect at its next write. An item already under the source stays editable by `items/source-fixed`.

**Tests:** `compliance/claimed-sources.test.ts › stops a narrowed key writing under a source it no longer claims, and leaves its items there editable`.

### `keys-and-oauth/claims-narrowed-unwritten`

If a key whose claim was taken away creates or upserts by natural key under that source, then the server MUST write nothing.

**Tests:** `compliance/claimed-sources.test.ts › stops a narrowed key writing under a source it no longer claims, and leaves its items there editable`.

## Source names and marks

Every item carries a source code that says what wrote it. A source also has a name and an optional mark, an icon ID, to be shown by. `GET /sources` lists the sources a credential can see, and `GET /sources/{source}` and `PATCH /sources/{source}` read and set one.

### `keys-and-oauth/source-code-path`

The server MUST take the source code of `GET /sources/{source}` and `PATCH /sources/{source}` from the `source` path segment, percent-decoded.

**Reason:** a valid code can hold `/`, `?` or `#`, which a client percent-encodes to keep it in one segment.

**Tests:** `compliance/source-names.test.ts › travels as one path segment, so a code holding a slash, a question mark or a hash reaches its source`.

### `keys-and-oauth/source-code-length`

The server MUST take a nonempty source code with no Unicode `White_Space` at either end at `GET /sources/{source}`, `PATCH /sources/{source}` and every other door that takes one only if it is at most 200 characters long or is `restored:` followed by at most 200 characters.

**Reason:** a key holds a source of at most 200 characters, and a restore puts `restored:`, 9 more, before an app's source of that length, so no door may refuse a code the instance can hold.

**Tests:** `compliance/source-names.test.ts › takes a code as long as a restore can make one, and refuses a longer`, `compliance/source-name-characters.test.ts › counts a code in characters and takes no Unicode White_Space at either end`.

### `keys-and-oauth/source-dot-segment`

If a mint or an update names `.` or `..`, after trimming whitespace, as a claim or as an own `source`, then the server MUST answer `400 validation_error`, whoever the caller is.

**Reason:** a client folds a `.` or `..` segment out of a path, so `GET /sources/{source}` could never name such a source.

**Tests:** `compliance/source-names.test.ts › refuses . and .. as a source, as a key's own and as a claim, which a client folds out of a path`.

### `keys-and-oauth/source-read`

When a credential sends `GET /sources/{source}` naming a source it can see, the server MUST answer the source's `source`, `name` and `name_from`, and its `mark` only where one is set.

**Tests:** `compliance/source-names.test.ts › is the name set on it, then its key's label, then its code`.

### `keys-and-oauth/source-list`

When a credential sends `GET /sources`, the server MUST answer every source it can see, in the shape `GET /sources/{source}` answers each, ordered by code, in one page whose `next_cursor` is `null`.

**Tests:** `compliance/source-names.test.ts › is the name set on it, then its key's label, then its code`, `› answers source_not_found for a source the credential cannot see, and leaves it out of the list`.

### `keys-and-oauth/source-name-set`

Where a name is set on a source, the server MUST answer that name as the source's `name`, with `name_from` `set`.

**Tests:** `compliance/source-names.test.ts › is the name set on it, then its key's label, then its code`.

### `keys-and-oauth/app-source-code`

When an app signed in to the instance writes an item, the server MUST store as the item's `source` the code `oauth:` followed by the app's `client_id`.

**Reason:** an instance has one owner, so the app alone names what it wrote, and the same app keeps one source across its sign-ins.

**Tests:** `compliance/source-names.test.ts › is oauth: followed by the app's client_id, on what the app writes and in the sources it lists`.

### `keys-and-oauth/source-name-app`

Where no name is set on the source an app signed in to the instance writes under, the server MUST answer the app's sign-in name as the source's `name`, with `name_from` `app`.

**Tests:** `compliance/source-names.test.ts › is an app's sign-in name for the source the app writes under`.

### `keys-and-oauth/source-name-key`

Where no name is set on a source that is the own `source` of a key that is neither revoked nor expired, the server MUST answer that key's label as the source's `name`, with `name_from` `key`.

**Tests:** `compliance/source-names.test.ts › is the name set on it, then its key's label, then its code`.

### `keys-and-oauth/source-name-claimed`

The server MUST NOT answer as a source's `name` the label of a key that only claims the source.

**Reason:** many keys can claim one source, and none of them is what the source names.

**Tests:** `compliance/source-names.test.ts › takes no key's label for a claimed source`.

### `keys-and-oauth/source-name-code`

Where no name is set on a source, no app writes under it and no live key holds it as its own `source`, the server MUST answer its code as its `name`, with `name_from` `code`.

**Tests:** `compliance/source-names.test.ts › is the name set on it, then its key's label, then its code`, `› keeps a set name when its source passes to a new key, and drops the revoked key's label`.

### `keys-and-oauth/source-name-kept`

When the key whose own `source` a source is ends, and a new key takes the source as its own, the server MUST keep the name set on the source.

**Reason:** the name belongs to the source, which outlives each key that writes under it.

**Tests:** `compliance/source-names.test.ts › keeps a set name when its source passes to a new key, and drops the revoked key's label`.

### `keys-and-oauth/source-label-dropped`

When the key whose own `source` a source is ends, the server MUST NOT answer that key's label as the source's `name`.

**Tests:** `compliance/source-names.test.ts › keeps a set name when its source passes to a new key, and drops the revoked key's label`.

### `keys-and-oauth/source-name-length`

If `PATCH /sources/{source}` sends a `name` that is empty once trimmed, holds a control character or a bidirectional formatting character, or is longer than 200 characters once trimmed, then the server MUST answer `400 validation_error` and leave the source's name and mark as they were.

**Reason:** it is the rule a sign-in's name is held to, and an archive refuses a name that `PATCH /sources/{source}` could not store, so a name measured another way would stop an export.

**Tests:** `compliance/source-names.test.ts › refuses a name an archive could not carry, and keeps what was set`, `compliance/source-name-characters.test.ts › counts a name in characters`.

### `keys-and-oauth/source-set-own`

When a credential sends `PATCH /sources/{source}` naming its own `source` or a source it claims, the server MUST set the name and mark the body gives.

**Tests:** `compliance/source-names.test.ts › lets a key set its own source and one it claims, and refuses another without keys.manage`.

### `keys-and-oauth/source-set-manage`

When a credential holding `keys.manage`, or local authority, sends `PATCH /sources/{source}` naming any source, the server MUST set the name and mark the body gives.

**Tests:** `compliance/source-names.test.ts › lets a key set its own source and one it claims, and refuses another without keys.manage`.

### `keys-and-oauth/source-set-refused`

If a credential without `keys.manage` sends `PATCH /sources/{source}` naming a source that is neither its own `source` nor one it claims, then the server MUST answer `403 forbidden` with `details.required_scope` `keys.manage`.

**Reason:** a source's name is what the owner reads to tell what wrote an item, so only what writes under it, or what manages keys, may change it.

**Tests:** `compliance/source-names.test.ts › lets a key set its own source and one it claims, and refuses another without keys.manage`.

### `keys-and-oauth/source-set-refused-unchanged`

If a credential without `keys.manage` sends `PATCH /sources/{source}` naming a source that is neither its own `source` nor one it claims, then the server MUST leave the source's name and mark as they were.

**Tests:** `compliance/source-names.test.ts › lets a key set its own source and one it claims, and refuses another without keys.manage`.

### `keys-and-oauth/source-set-omitted`

When `PATCH /sources/{source}` leaves `name` or `mark` out of its body, the server MUST keep that field's value.

**Tests:** `compliance/source-names.test.ts › keeps a field left out, and clears one sent as null`.

### `keys-and-oauth/source-set-null`

When `PATCH /sources/{source}` sends `name` or `mark` as `null`, the server MUST clear that field.

**Tests:** `compliance/source-names.test.ts › keeps a field left out, and clears one sent as null`.

### `keys-and-oauth/source-mark-name`

If `PATCH /sources/{source}` sends a `mark` that `types/icon-name` refuses as a type's icon, then the server MUST answer `400 invalid_schema` naming it in `details.errors`.

**Reason:** a mark is drawn where a type's icon is, from the same pinned sets.

**Tests:** `compliance/source-names.test.ts › refuses a mark outside the pinned icon sets with invalid_schema, and sets nothing`.

### `keys-and-oauth/source-mark-unchanged`

If `PATCH /sources/{source}` sends a `mark` that `types/icon-name` refuses as a type's icon, then the server MUST leave the source's name and mark as they were.

**Tests:** `compliance/source-names.test.ts › refuses a mark outside the pinned icon sets with invalid_schema, and sets nothing`.

### `keys-and-oauth/source-list-manage`

When a credential holding `keys.manage`, or local authority, sends `GET /sources`, the server MUST answer every source the instance holds: those of its items in any state, those with a name or mark, and those its keys hold as their own or claim, whatever types the credential reads.

**Reason:** `GET /sources/{source}` answers any source to such a credential, so the list says the same.

**Tests:** `compliance/source-names.test.ts › lists every source the instance holds to a credential with keys.manage, whatever types it reads`.

### `keys-and-oauth/source-hidden`

If a credential without `keys.manage` sends `GET /sources/{source}` naming a source that is not its own `source`, not one it claims, and carried by no item it can read in any state, then the server MUST answer `404 source_not_found`.

**Reason:** a source's code and name say what writes to the instance, which a credential that reads none of it has no reason to learn.

**Tests:** `compliance/source-names.test.ts › answers source_not_found for a source the credential cannot see, and leaves it out of the list`.

### `keys-and-oauth/source-hidden-unlisted`

The server MUST NOT list to a credential without `keys.manage`, on `GET /sources`, a source that is not its own `source`, not one it claims, and carried by no item it can read in any state.

**Tests:** `compliance/source-names.test.ts › answers source_not_found for a source the credential cannot see, and leaves it out of the list`.

### `keys-and-oauth/source-audit`

When `PATCH /sources/{source}` succeeds, the server MUST record an audit entry with the action `source.update` and the source code as the resource.

**Tests:** `compliance/source-names.test.ts › records a change to a source's name in the audit log`.

## Which keys a credential reaches

A key is within a caller's reach when it holds nothing the caller does not: each permission in its `permissions`, its five maps (an exact `none` in the caller's map denying what its wildcard would reach), and claimed sources the caller may grant. That is the ceiling a mint is held to, with the existing key in the place of the request.

### `keys-and-oauth/reach-minter`

When a caller acting through `keys.mint` updates or revokes a key beyond its reach, the server MUST answer exactly as for an id no key holds, `404 key_not_found` with the same message.

**Reason:** The answer says nothing of whether the key exists, as an item a key cannot read answers as a missing one.

**Tests:** `compliance/key-reach.test.ts › cannot revoke a key beyond its reach, and is answered as for no key`, `› cannot change a key beyond its reach, and is answered as for no key`, `› does not reach a key holding a permission it lacks`, `› does not reach a key claiming a source it could not grant`, `› does not reach a key holding an extension namespace it lacks`, `› a minter cannot reach a management key beyond its permissions; the owner can`.

### `keys-and-oauth/reach-list`

When a caller acting through `keys.mint` sends `GET /keys`, the server MUST list only the keys within its reach, itself among them.

**Tests:** `compliance/key-reach.test.ts › lists only the keys within its reach, itself included`.

### `keys-and-oauth/reach-app-key-live`

When a caller acting through `keys.mint` lists, updates or revokes keys, the server MUST judge each key an app made, and the caller itself where an app made it, by what it reaches when used (`keys-and-oauth/app-key-own-vendor`, `keys-and-oauth/app-key-other-app-data`), not by the type map it stores.

**Reason:** a key an app made reaches no more under `app.*` than its app's grant reaches now, so its stored map can name more than it reaches.

**Tests:** `compliance/app-vendors.test.ts › judges a key an app made by what it reaches when used, listing and revoking it only within that reach`.

### `keys-and-oauth/key-map-as-stored`

When a key sends `GET /keys/current`, or a caller lists keys with `GET /keys`, the server MUST show each key's `type_permissions` as the key stores them, with no entry the server derives when it judges what the key reaches.

**Reason:** what a key reaches under `app.*` follows its app's grant and who holds each vendor now, which a stored map does not carry. Showing derived entries would name other apps' vendors to the key.

**Tests:** `compliance/app-vendors.test.ts › reaches nothing of its own vendor through a key whose map names nothing under app.*`.

### `keys-and-oauth/reach-within`

When a caller acting through `keys.mint` updates or revokes a key within its reach, a key holding the same as the caller and the caller itself included, the server MUST make the change.

**Tests:** `compliance/key-reach.test.ts › revokes and changes keys within its reach, a peer included, and revokes itself`.

### `keys-and-oauth/reach-manage`

When a caller holding `keys.manage` or local authority lists, narrows or revokes keys, the server MUST reach every key.

**Tests:** `compliance/key-reach.test.ts › a minter cannot reach a management key beyond its permissions; the owner can`, `compliance/keys-update.test.ts › only narrows a key for a caller acting through keys.manage`.

### `keys-and-oauth/reach-app`

When a signed-in app lists, updates or revokes keys, the server MUST measure each key against the app's grant, so that the key it mints naming no family is within its reach and a key holding anything its grant does not cover is not.

**Tests:** `compliance/key-reach.test.ts › a signed-in app reaches the key it mints naming no reach, and no wider key`.

## Signed-in apps and keys

### `keys-and-oauth/app-mint-ceiling`

If a signed-in app mints or updates a key to hold reach its grant's scopes do not cover, then the server MUST answer `403 forbidden` with `details.required_scope` naming the first scope it lacks.

**Tests:** `compliance/key-reach.test.ts › a signed-in app gives a key within its reach a permission its grant holds, and no other`, `compliance/app-vendors.test.ts › tells an app minting past its sign-in what it lacks, an extension namespace included, and to ask for less or sign in again`.

### `keys-and-oauth/app-mint-extension`

When a signed-in app mints a key naming an extension namespace at a level its grant's scopes give, the server MUST make the key with that entry in its extension map.

**Tests:** `compliance/extension-scopes.test.ts › makes a key with every map at its widest for a sign-in that holds every map`, `› makes a key for the namespace a scope names, and no other`.

### `keys-and-oauth/app-key-extension-narrowed`

When the owner narrows an app's access below the extension map of a key the app made, the server MUST end the key.

**Tests:** `compliance/extension-scopes.test.ts › ends a key an app made once the app is narrowed below its extension map, and keeps one within it`.

### `keys-and-oauth/app-key-extension-kept`

When the owner disconnects an app without ending its keys, the server MUST leave each key the app made its extension map.

**Reason:** a key an app made keeps its other maps too, and `revoke_keys` ends the keys with the app.

**Tests:** `compliance/extension-scopes.test.ts › leaves a key an app made its extension map once the app is disconnected`.

### `keys-and-oauth/app-update-held`

When a signed-in app updates a key no app made, within its reach, to hold a permission its grant holds, the server MUST make the change.

**Tests:** `compliance/key-reach.test.ts › a signed-in app gives a key within its reach a permission its grant holds, and no other`.

### `keys-and-oauth/key-known-by-id`

When a key sends a request, the server MUST count its requests, credit its uploads and keep its `Idempotency-Key` records for that key alone, whoever made it and whatever its `source` names.

**Reason:** a source is text its maker chooses. The server makes each key's ID, so no key is taken for another key, for a key revoked before it or for the local command.

**Tests:** `compliance/key-oauth-client.test.ts › holds the uploads it sent and none of what its source names`, `› keeps its Idempotency-Key records apart from those of the key its source names`, `compliance/credential-rate-limit.test.ts › counts a key an app made apart from the key its source names`.

## The rate limiter

One limiter, held in the server's memory, counts every limit in this chapter. Every count starts afresh when the server starts. The limiter holds a bounded number of windows for each kind of limit. When one kind is full, it drops that kind's window that ends soonest, and the key that window counted starts afresh. It never drops the windows that count password sign-in attempts from every address, with a known device cookie or without one, the owner's device code lookup window or the instance-wide windows. The limits on a credential's requests are off for a run, so their rules are asserted against a server booted with the limiter on.

### `keys-and-oauth/keys-rate-cap`

Where the limiter is on, when a credential's requests to the operations under `/keys` pass the cap `rate_limit_keys_requests` names within a window, the server MUST answer `429 rate_limited`.

**Tests:** `compliance/key-rate-limit.test.ts › refuses past the limit the instance set, and the key doors share one window`.

### `keys-and-oauth/keys-rate-default`

Where the limiter is on and the instance names no cap for the key operations, the server MUST hold them to 200 requests per window.

**Tests:** `compliance/key-rate-limit.test.ts › falls back to 200 when the instance names no number`.

### `keys-and-oauth/keys-rate-own-window`

Where the limiter is on, when a credential has passed the cap on the key operations, the server MUST still answer it on an operation outside `/keys`.

**Tests:** `compliance/key-rate-limit.test.ts › closes the key doors while a data-plane read on the same credential is answered`.

### `keys-and-oauth/credential-rate-cap`

Where the limiter is on, when one key's or one app's requests to all operations together pass `rate_limit_requests` within a window, the server MUST answer each further request in that window `429 rate_limited`.

**Reason:** A key or an app that loops cannot take the instance's attention from the others, and the key operations have a cap of their own beneath it.

**Tests:** `compliance/credential-rate-limit.test.ts › refuses a key past the cap across operations, and counts none of its refused requests against another key`.

### `keys-and-oauth/credential-rate-default`

Where the limiter is on and the instance names no cap for a credential's requests, the server MUST hold a key or an app to 4000 requests per window.

**Tests:** `compliance/credential-rate-limit.test.ts › falls back to 4000 when the instance names no number`.

### `keys-and-oauth/credential-rate-own-window`

Where the limiter is on, when one credential has passed `rate_limit_requests`, the server MUST still answer another credential's requests.

**Tests:** `compliance/credential-rate-limit.test.ts › refuses a key past the cap across operations, and counts none of its refused requests against another key`.

### `keys-and-oauth/rate-limit-retry-after`

When the server answers `429 rate_limited` for any reason but `instance/request-bytes-refused`, the server MUST carry in `Retry-After` the whole seconds, from 1 to 86400, until the latest end among the limits that are spent, rounded up.

**Reason:** The wait is a real number of seconds and not an invitation to retry at once. A request refused by one limit can meet another that is spent for longer, so a client that waits less meets a second refusal.

**Tests:** `compliance/key-rate-limit.test.ts › refuses past the limit the instance set, and the key doors share one window`, `compliance/credential-rate-limit.test.ts › refuses a key past the cap across operations, and counts none of its refused requests against another key`.

### `keys-and-oauth/rate-limit-retry-detail`

When the server answers `429 rate_limited` in the error envelope to a request made with a key or an app's access token, the server MUST name in `details.retry_after_seconds` the number of seconds `Retry-After` carries.

**Tests:** `compliance/key-rate-limit.test.ts › refuses past the limit the instance set, and the key doors share one window`, `compliance/credential-rate-limit.test.ts › refuses a key past the cap across operations, and counts none of its refused requests against another key`.

## Discovery

### `keys-and-oauth/as-metadata`

The server MUST serve its authorization server metadata at `/.well-known/oauth-authorization-server` without a credential, with `issuer` set to the origin of its sign-in address, with no path and no trailing slash, `code` among `response_types_supported` and `S256` among `code_challenge_methods_supported`.

**Reason:** RFC 8414 and the MCP authorization specification have a client compare `issuer`, and the `iss` of an authorization response, to the issuer it built the metadata address from, character for character.

**Tests:** `compliance/oauth.test.ts › serves the authorization server metadata at the root, naming the instance's origin as its issuer`.

### `keys-and-oauth/as-metadata-prompts`

The server MUST name `none`, `login` and `consent` in `prompt_values_supported` in its authorization server metadata.

**Tests:** `compliance/step-up.test.ts › advertises prompt=login in the authorization server metadata`.

### `keys-and-oauth/discovery-one-path`

If a request asks for the authorization server metadata at a path other than `/.well-known/oauth-authorization-server`, such as `/auth/.well-known/oauth-authorization-server` or `/.well-known/oauth-authorization-server/auth`, then the server MUST answer it as it answers a path it does not serve.

**Tests:** `compliance/oauth.test.ts › answers the issuer-path spellings of the metadata as it answers a path it does not serve`.

### `keys-and-oauth/discovery-endpoints`

The server MUST name in its authorization server metadata the authorization, token, registration, revocation and device authorization endpoints as the issuer followed by `/oauth/authorize`, `/oauth/token`, `/oauth/register`, `/oauth/revoke` and `/oauth/device-authorization`.

**Tests:** `compliance/oauth.test.ts › names every endpoint under the issuer, and serves the code, refresh and device grants and no other`.

### `keys-and-oauth/discovery-grants`

The server MUST advertise exactly the authorization code, refresh token and device code grants in `grant_types_supported`.

**Tests:** `compliance/oauth.test.ts › names every endpoint under the issuer, and serves the code, refresh and device grants and no other`.

### `keys-and-oauth/protected-resource`

The server MUST serve `/.well-known/oauth-protected-resource` without a credential, naming its own origin as `resource` and its issuer as the only authorization server.

**Tests:** `compliance/oauth.test.ts › serves the protected resource metadata, naming this server as the resource and its issuer as the authorization server`.

### `keys-and-oauth/protected-resource-mcp`

The server MUST serve `/.well-known/oauth-protected-resource/mcp` and `/.well-known/oauth-protected-resource/mcp/admin` without a credential, each naming its MCP endpoint's URI, the server's origin followed by `/mcp` or `/mcp/admin`, as `resource` and its issuer as the only authorization server.

**Reason:** RFC 9728 places a resource's metadata at the well-known path followed by the resource's own path, which is where an MCP client looks for it.

**Tests:** `compliance/oauth.test.ts › serves protected resource metadata for each MCP endpoint, naming the endpoint as the resource`.

### `keys-and-oauth/protected-resource-default`

When the server serves the protected resource metadata of its origin, the server MUST name in its `scopes_supported` exactly `content:read`, `content:write`, `edge.*:read`, `edge.*:write` and `offline_access`.

**Reason:** a client that is not told which scopes to ask for asks for every scope the metadata names, so the metadata names what `keys-and-oauth/register-default-scope` registers a client that names none for.

**Tests:** `compliance/oauth.test.ts › advertises the owner's content and links alone at the origin, as a client naming no scope is registered for, and each MCP endpoint's own scopes beside them`.

### `keys-and-oauth/protected-resource-mcp-default`

When the server serves the protected resource metadata of `/mcp`, the server MUST name in its `scopes_supported` exactly the scopes the metadata of its origin names, `metadata.types:write` and `system.view:write`.

**Reason:** an MCP client asks for the scopes the metadata names, and an endpoint lists a tool only to a credential that holds what opens it and answers a call to any other as an unknown tool (`mcp/unlisted-tool`), so a scope the metadata leaves out hides its tools from a client signed in the standard way, with nothing to tell it to ask for more. `schema.write` is left out because it removes and replaces types, which an agent that uses an instance does not need.

**Tests:** `compliance/oauth.test.ts › advertises the owner's content and links alone at the origin, as a client naming no scope is registered for, and each MCP endpoint's own scopes beside them`, `compliance/oauth-tokens.test.ts › creates a new type and saves an item of it at /mcp for an agent that asks for exactly the scopes its metadata names and is given what the page offers`.

### `keys-and-oauth/protected-resource-mcp-scopes`

When the server serves the protected resource metadata of `/mcp/admin`, the server MUST name in its `scopes_supported` exactly the scopes the metadata of `/mcp` names, `schema.write` and every permission that opens a tool in `mcp/tools-for-admin`, which is `audit.read`, `backups.manage`, `blobs.manage`, `config.manage`, `connectors.manage`, `grants.manage`, `instance.maintain`, `instance.read`, `items.purge`, `keys.manage`, `keys.mint`, `sign_ins.manage` and `webhooks.manage`.

**Reason:** the metadata is how a client learns what to ask for (`keys-and-oauth/protected-resource-mcp-default`).

**Tests:** `compliance/oauth.test.ts › advertises the owner's content and links alone at the origin, as a client naming no scope is registered for, and each MCP endpoint's own scopes beside them`, `compliance/oauth-tokens.test.ts › lists every admin tool at /mcp/admin to an app that asks for exactly the scopes its metadata names and is given full access`.

### `keys-and-oauth/discovery-metadata-documents`

The server MUST advertise `client_id_metadata_document_supported` as `true` in its authorization server metadata.

**Reason:** An MCP client names itself by a client ID metadata document only when the server advertises that it accepts one, and otherwise falls back to registration.

**Tests:** `compliance/oauth.test.ts › advertises client ID metadata documents beside public clients`.

## Registration

### `keys-and-oauth/register-answer`

When a client registers at `POST /oauth/register`, which takes no credential, the server MUST answer `201` with a `client_id` and the metadata it registered.

**Tests:** `compliance/oauth.test.ts › registers a native client dynamically and issues a client_id`, `compliance/oauth-registration-schema.test.ts › describes the public metadata registration accepts and echoes`.

### `keys-and-oauth/register-unsupported-metadata`

When client metadata at `POST /oauth/register` holds a member the server does not support, such as `dpop_bound_access_tokens`, `subject_type`, `software_statement` or `resources`, the server MUST answer `201` without that member.

**Reason:** RFC 7591 section 2 has a server ignore metadata it does not understand, and section 3.1.1 a software statement it does not support, and an answer without the member tells the client it was not honored.

**Tests:** `compliance/oauth-registration-schema.test.ts › registers a client whose metadata the server does not support, and leaves that metadata out of its answer`.

### `keys-and-oauth/register-resource-uri`

If client metadata at `POST /oauth/register` names in `resources` a value that is not an absolute URI without a fragment, then the server MUST answer `400 invalid_target`.

**Reason:** RFC 8707 section 2 holds a resource indicator to an absolute URI with no fragment.

**Tests:** `compliance/oauth-registration-schema.test.ts › describes the refusal of a resource that is not an absolute URI`.

### `keys-and-oauth/register-auth-methods`

When valid client metadata at `POST /oauth/register` names `token_endpoint_auth_method` as `none` or leaves it out, the server MUST register the client with `none`.

**Tests:** `compliance/oauth-client-auth-methods.test.ts › registers a public client, the method a registration names or leaves out`.

### `keys-and-oauth/register-other-auth-method`

If client metadata at `POST /oauth/register` names a `token_endpoint_auth_method` other than `none`, then the server MUST answer `400 invalid_client_metadata` with an `error_description` naming that method.

**Reason:** An app proves itself at each sign-in with PKCE and holds no secret, so registration refuses any other method before an app relies on it.

**Tests:** `compliance/oauth-client-auth-methods.test.ts › refuses every method but none, naming the method`.

### `keys-and-oauth/discovery-auth-methods`

The server MUST advertise `none` as its only token and revocation authentication method in its authorization server metadata.

**Tests:** `compliance/oauth-client-auth-methods.test.ts › advertises only the client authentication methods it accepts`.

### `keys-and-oauth/register-scope`

When the server accepts a registration that names a scope, the server MUST register and answer that scope, each literal once, in the order first named.

**Tests:** `compliance/oauth.test.ts › registers a client naming a scope at that scope, once each`.

### `keys-and-oauth/register-offline-no-refresh`

If a registration names `offline_access` in its scope and its `grant_types` name neither `refresh_token` nor `authorization_code`, then the server MUST answer `400 invalid_client_metadata` with an `error_description` that names the `refresh_token` registration the client lacks.

**Reason:** Such a client may not exchange a refresh token, so `offline_access` is a scope it could never use.

**Tests:** `compliance/device-offline-access.test.ts › refuses a registration naming offline_access for grant types that cannot refresh, and names refresh_token`.

### `keys-and-oauth/register-default-scope`

When a registration or a client ID metadata document names no scope, the server MUST register the client for exactly `content:read`, `content:write`, `edge.*:read`, `edge.*:write` and `offline_access`, leaving out `offline_access` for a client whose `grant_types` name neither `refresh_token` nor `authorization_code`.

**Reason:** An app that asks for nothing in particular is offered the owner's content and the links between items, and none of the `system` types, the permissions, the metadata or the profile: an app that needs one names it. A client that may not exchange a refresh token is refused `offline_access` by `keys-and-oauth/device-offline-no-refresh`, so a default that held the scope would register the client for a scope it can never use.

**Tests:** `compliance/oauth.test.ts › registers a native client dynamically and issues a client_id`, `› registers a client naming an empty or blank scope for the owner's data alone`, `compliance/device-offline-access.test.ts › registers a client that may not refresh, naming no scope, for the owner's data alone without offline_access, and answers its device flow an access token alone`, `compliance/approval-screens.test.ts › offers an app that names no scope the owner's content and links, read only beside read and edit or chosen types, and no permission`.

### `keys-and-oauth/register-unknown-scope`

When a registration names only scopes the instance cannot grant, the server MUST register the client for those scopes and for no other.

**Reason:** A registration that names scopes has asked for something, so it is never read as one that names none, and an authorization request that falls back to it has nothing to grant (`keys-and-oauth/authorize-nothing-grantable`).

**Tests:** `compliance/oauth.test.ts › registers a client naming only scopes it cannot be granted at those scopes, not the default`.

### `keys-and-oauth/register-web-default`

When a registration names no `application_type`, the server MUST register a web client.

**Tests:** `compliance/oauth.test.ts › registers a web client, whose redirect URI must be https and off the loopback`.

### `keys-and-oauth/register-web-loopback`

If a web client's registration names a redirect URI on the loopback, by `http` or `https`, then the server MUST answer `400 invalid_redirect_uri`.

**Tests:** `compliance/oauth.test.ts › registers a web client, whose redirect URI must be https and off the loopback`.

### `keys-and-oauth/register-native-loopback`

When a native client's registration names an `http` redirect URI on the loopback, the server MUST register it.

**Tests:** `compliance/oauth.test.ts › registers a native client dynamically and issues a client_id`, `compliance/oauth-registration-schema.test.ts › describes the public metadata registration accepts and echoes`.

### `keys-and-oauth/redirect-loopback-any-port`

When an authorization request names an `http` redirect URI on the loopback that differs from one the client registered on the loopback only in its port, the server MUST take it as the registered redirect URI.

**Reason:** A native app listens on whatever port the system gives it when it signs in (RFC 8252, section 7.3), so it cannot register the port in advance.

**Tests:** `compliance/sign-in-door-limits.test.ts › takes a loopback redirect URI on any port for one registered on the loopback`.

### `keys-and-oauth/register-native-private-use`

When a native client's registration names a redirect URI in a private-use scheme that is a reverse domain name, with a path and no authority, such as `com.example.app:/callback`, the server MUST register it.

**Reason:** RFC 8252 section 7.1: an app on a phone receives its sign-in at a scheme it claims, named for a domain its developer controls, because it cannot listen on the loopback.

**Tests:** `compliance/oauth.test.ts › registers a native client's private-use redirect URI in reverse-domain form, and refuses one in any other form`.

### `keys-and-oauth/register-native-private-form`

If a native client's registration names a redirect URI in a scheme other than `http` or `https` that is not a reverse domain name, or that has an authority, then the server MUST answer `400 invalid_redirect_uri`.

**Reason:** RFC 8252 section 7.1: a scheme not named for a domain can be claimed by another app on the device, and a private-use URI has no naming authority, so a single slash follows the scheme.

**Tests:** `compliance/oauth.test.ts › registers a native client's private-use redirect URI in reverse-domain form, and refuses one in any other form`.

### `keys-and-oauth/register-web-private-use`

If a web client's registration names a redirect URI in a private-use scheme, then the server MUST answer `400 invalid_redirect_uri`.

**Reason:** Only an app installed on a device can claim a scheme there, so a web client has no way to receive a code sent to one.

**Tests:** `compliance/oauth.test.ts › refuses a web client a private-use redirect URI that a native client may register`.

### `keys-and-oauth/register-unparseable`

If a registration names a redirect URI that does not parse, then the server MUST answer `400` with an RFC 7591 error object, `error` and `error_description`, rather than the error envelope.

**Tests:** `compliance/oauth.test.ts › refuses an unparseable redirect URI with an RFC 7591 error object`.

### `keys-and-oauth/register-body-cap`

If a body sent to `POST /oauth/register` is larger than 8192 bytes, then the server MUST answer `413 request_too_large`.

**Reason:** Registration takes no credential and answers every origin. Every value a registered client keeps is a value its body carries, so the body cap bounds the metadata one client holds to 8192 bytes. The bounds on the values themselves add up to 7202 characters, so a registration at every bound still fits. Marfa's own clients register in about 200 bytes.

**Tests:** `compliance/web-page-register.test.ts › refuses a registration over 8192 bytes, and takes one just under it`.

### `keys-and-oauth/register-redirect-limit`

If a registration at `POST /oauth/register` names more than 10 redirect URIs, then the server MUST answer `400` with an RFC 7591 error object whose `error` is `invalid_redirect_uri`.

**Reason:** The consent screen names every origin a client's redirect URIs span, and a web page or hosted assistant registers one or two.

**Tests:** `compliance/web-page-register.test.ts › refuses a registration naming more than 10 redirect URIs, and takes one naming 10`.

### `keys-and-oauth/register-redirect-uri-bound`

If a registration at `POST /oauth/register` names a redirect URI of more than 256 characters, then the server MUST answer `400` with an RFC 7591 error object whose `error` is `invalid_redirect_uri`.

**Reason:** Registration takes no credential, and each value it stores is kept and shown on the consent screen, so each has a bound of its own.

**Tests:** `compliance/web-page-register.test.ts › refuses each registered value past its bound with a description that names it, and takes one at the bound`.

### `keys-and-oauth/register-name-bound`

If a registration at `POST /oauth/register` sets `client_name`, `software_id` or `software_version` to more than 100 characters, then the server MUST answer `400` with an RFC 7591 error object whose `error` is `invalid_client_metadata` and whose `error_description` names the member.

**Reason:** Registration takes no credential, and the audit log keeps the name for as long as it keeps the registration's record.

**Tests:** `compliance/web-page-register.test.ts › refuses each registered value past its bound with a description that names it, and takes one at the bound`.

### `keys-and-oauth/register-uri-bound`

If a registration at `POST /oauth/register` sets `client_uri`, `logo_uri`, `tos_uri` or `policy_uri` to more than 512 characters, then the server MUST answer `400` with an RFC 7591 error object whose `error` is `invalid_client_metadata` and whose `error_description` names the member.

**Tests:** `compliance/web-page-register.test.ts › refuses each registered value past its bound with a description that names it, and takes one at the bound`.

### `keys-and-oauth/register-scope-bound`

If a registration at `POST /oauth/register` sets `scope` to more than 1024 characters, then the server MUST answer `400` with an RFC 7591 error object whose `error` is `invalid_client_metadata` and whose `error_description` names `scope`.

**Tests:** `compliance/web-page-register.test.ts › refuses each registered value past its bound with a description that names it, and takes one at the bound`.

### `keys-and-oauth/register-contacts-bound`

If a registration at `POST /oauth/register` names more than 5 `contacts`, or a contact of more than 254 characters, then the server MUST answer `400` with an RFC 7591 error object whose `error` is `invalid_client_metadata`.

**Tests:** `compliance/web-page-register.test.ts › refuses each registered value past its bound with a description that names it, and takes one at the bound`.

### `keys-and-oauth/register-session-ignored`

When a registration at `POST /oauth/register` carries the owner's browser session cookie, from any origin, the server MUST register the client as it registers the same metadata sent without one.

**Reason:** Registration answers every origin, so a page the owner visits can send the owner's cookie along; the cookie must neither refuse the registration nor give the client anything the owner did not approve.

**Tests:** `compliance/web-page-register.test.ts › registers a client sent with the owner's session cookie as it registers one sent without`.

### `keys-and-oauth/register-idle-removed`

When the `credential-cleanup` job runs, the server MUST remove each registered client that no grant names, that holds no access or refresh token, and that was neither registered nor offered on the consent screen or the device approval page within `unapproved_app_retention_hours`.

**Reason:** Registration takes no credential and answers every origin, so any page the owner visits can add registrations. `keys-and-oauth/register-unoffered-bound` holds how many are kept at once, and this retention how long each is kept: until the first run of the job that reaches it after it has been idle for the retention. Each run that removes clients writes one `auth.clients.purged` audit record for each batch of up to 200 it removes.

**Tests:** `compliance/web-page-register.test.ts › removes a registration nobody approved once it is idle past the retention, and keeps an approved, a revoked and an offered one`, `compliance/oauth-refusals.test.ts › answers 400 invalid_client for a pending code whose client is no longer registered`.

### `keys-and-oauth/register-unoffered-bound`

When the server stores a client from a registration or a client ID metadata document while it holds 1000 other clients that no grant names, that hold no access or refresh token, and that neither the consent screen nor the device approval page has offered, the server MUST, in the same write, remove the one of those 1000 it stored first.

**Reason:** A registration or a metadata document takes no credential, and the limit for one address (`keys-and-oauth/register-address-limit`) does not bound what many addresses send. Refusing registrations past a count for every address together would also refuse the owner's own apps, so the oldest client nobody has looked at makes room instead, and a client the owner was offered is never removed this way. The server holds at most 1000 such clients, each with at most 8192 bytes of metadata (`keys-and-oauth/register-body-cap`), or what a metadata document of at most 5120 bytes names.

**Tests:** `compliance/sign-in-door-limits.test.ts › keeps at most 1000 clients no approval page has offered, removing the oldest, and keeps an offered one`.

### `keys-and-oauth/register-granted-kept`

While a grant names a registered client, live or revoked, the server MUST keep the client registered.

**Reason:** A revoked grant is kept, with the client it names, until the credential clean-up removes it after `revoked_grant_retention_days`, so it never names a client that is gone.

**Tests:** `compliance/web-page-register.test.ts › removes a registration nobody approved once it is idle past the retention, and keeps an approved, a revoked and an offered one`.

### `keys-and-oauth/register-offered-kept`

When the consent screen or the device approval page offers a registered client, the server MUST keep the client registered for `unapproved_app_retention_hours` from then, however long ago it registered.

**Reason:** A page may keep its registration between visits, so a registration older than the retention can be the one the owner is deciding on; the job must not remove it from under the decision.

**Tests:** `compliance/web-page-register.test.ts › removes a registration nobody approved once it is idle past the retention, and keeps an approved, a revoked and an offered one`, `› keeps a registration the device approval page offered after it aged`.

### `keys-and-oauth/no-backchannel-registered`

When a registration names a `backchannel_logout_uri` or `backchannel_logout_session_required`, the server MUST register the client without either and leave both out of its answer.

**Reason:** A client reads the answer as what the server registered. The registration itself is accepted, so a client library that sends its defaults still registers.

**Tests:** `compliance/browser-sessions.test.ts › registers an app without a back-channel logout address and does not echo one`.

### `keys-and-oauth/metadata-document-private-host`

If an authorization request names as `client_id` an `https` URL whose host is `localhost` or a loopback, private or link-local IP address, then the server MUST answer `400 invalid_client`.

**Reason:** The server fetches the document a `client_id` URL names, so a host on its own network would let any page make the server read from that network.

**Tests:** `compliance/oauth-authorize.test.ts › is refused 400 invalid_client at %s`.

### `keys-and-oauth/metadata-document-long-value`

When an otherwise valid client ID metadata document exceeds a registration bound for `client_uri`, `logo_uri`, `tos_uri`, `policy_uri`, `software_id`, `software_version`, `scope` or `contacts`, the server MUST accept the client.

**Reason:** A document is published for every server, so one server's bound on a member the client can do without must not refuse a client that other servers accept.

**Tests:** `compliance/client-document-limits.test.ts › accepts the client when %s is at or past its registration bound`.

### `keys-and-oauth/metadata-document-long-name`

If an authorization request names an otherwise valid client ID metadata document whose `client_name` exceeds 100 characters, then the server MUST answer `400 invalid_client`.

**Reason:** The consent screen shows the owner the name the document gives, so a name the server would cut short is not the name the owner approves.

**Tests:** `compliance/client-document-limits.test.ts › refuses a client_name past its bound while one at its bound names the app on the consent screen`.

## Authorization with consent

A signed-in person approves an app on the consent screen, and the decision ends at the app's redirect URI. Every request here carries a PKCE challenge unless the rule says otherwise.

### `keys-and-oauth/consent-screen`

When a signed-in person's authorization request names scopes no standing consent covers, the server MUST send the browser to `/auth/consent`, a consent screen offering each scope the request names that no standing consent covers.

**Reason:** A scope the person's standing consent already covers is shown as held and not offered again (`keys-and-oauth/approval-held-shown`). The server adds it to an approval while the consent still covers it (`keys-and-oauth/approval-held-now`).

**Tests:** `compliance/oauth-authorize.test.ts › shows a signed-in person a consent screen offering each scope the request names`, `compliance/approval-screens.test.ts › shows a scope the app holds in full without offering it as a choice, and does not post it, on the consent screen`.

### `keys-and-oauth/consent-accepted`

When a person approves on the consent screen and `keys-and-oauth/consent-nothing-denies` does not apply, the server MUST send the browser to the request's redirect URI with a `code` and the request's `state`.

**Tests:** `compliance/oauth-authorize.test.ts › sends the code for an accepted consent to the redirect URI with the request's state`.

### `keys-and-oauth/consent-declined`

When a person declines on the consent screen, the server MUST send the browser to the request's redirect URI with `error=access_denied`, the request's `state` and no code.

**Tests:** `compliance/oauth-authorize.test.ts › sends a declined consent to the redirect URI as access_denied with the request's state`.

### `keys-and-oauth/consent-decision-required`

If a post to `/auth/consent` carries no `authorization_request`, or a `decision` that is missing or is anything other than `approve` or `deny`, then the server MUST refuse it `400 validation_error`, record no consent and issue no code.

**Reason:** A post that names neither answer is neither a yes nor a no, so it is not read as either: a form from before the decision field, or a decision in another case, would otherwise decline or approve for the person.

**Tests:** `compliance/oauth-authorize.test.ts › refuses a consent post that names neither approve nor deny, and records no consent and issues no code`.

### `keys-and-oauth/consent-nothing-denies`

Where a request names a scope other than `offline_access` that the app's standing consent does not cover, when a person approves on the consent screen with none of those scopes chosen, or with types chosen in place of all data or content and none of them turned on, the server MUST send the browser to the request's redirect URI with `error=access_denied`, the request's `state` and no code.

**Reason:** Approving with everything turned off is declining, so the app is told what declining tells it, and no consent is recorded for an app that can do nothing with it. What a post carries without a choice is not a choice: `offline_access`, and every scope the app holds when the approval commits. An app that comes back and has everything newly asked turned off is denied, and keeps what it holds. A request that names nothing else offers nothing to turn off, and approving it is a yes.

**Tests:** `compliance/approval-screens.test.ts › answers an approval with nothing chosen as access_denied, as declining is answered`, `› answers an approval with everything newly asked turned off as access_denied for an app that already holds access, on the consent screen`, `› approves a request that names only offline_access, which offers nothing to turn off`, `› answers choosing types with none turned on as access_denied, as declining is answered, on both pages`, `› denies and keeps what an app holds when it asks again for all data and nothing new is chosen`.

### `keys-and-oauth/consent-ticked`

When a person approves on the consent screen with only some of the scopes the request names chosen, the server MUST issue a token for exactly the scopes chosen, plus the reads `keys-and-oauth/approval-write-read` adds and the held scopes `keys-and-oauth/approval-held-now` adds.

**Reason:** Types chosen in place of all data or content are a narrowing of that scope, and `keys-and-oauth/authorize-narrowed-types` states them.

**Tests:** `compliance/oauth-authorize.test.ts › issues a token for only the scopes the person chose`, `compliance/web-page-origin.test.ts › issues a narrowed page only what the person chose, though its origin is allowed`.

### `keys-and-oauth/consent-standing`

When a signed-in person's authorization request names only scopes their standing consent to the app covers and a redirect URI the owner has approved for the app, and approving it would share no vendor (`keys-and-oauth/consent-vendor-unshared`), the server MUST send the browser to the redirect URI with a code and no consent screen.

**Tests:** `compliance/oauth-authorize.test.ts › answers a request a standing consent covers with a code and no consent screen`, `compliance/recent-sign-in-consent.test.ts › answers a request a standing consent covers with a code, whatever the age of the session`, `› approves an app's held request that would share a vendor from a fresh session, then answers it with a code and no question from an older one`, `› answers a request to a redirect the app's approval covers with a code and no question, and shows a request to one its metadata document added since with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed`.

### `keys-and-oauth/consent-wider`

When an authorization request names a scope the person's standing consent to the app does not cover, the server MUST show the consent screen again, with the dialog `keys-and-oauth/consent-page-confirm` names when the request needs a recent sign-in.

**Tests:** `compliance/oauth-authorize.test.ts › asks again for a request reaching past the standing consent`.

### `keys-and-oauth/consent-new-redirect`

When a signed-in person's authorization request without `prompt=none` names a redirect URI the owner has not approved for the app, the server MUST show the consent screen, with the dialog `keys-and-oauth/consent-page-confirm` names.

**Reason:** An approval covers the redirect URIs the app registered at that moment, so one it registered since, such as one its client ID metadata document now lists, receives a code only once the owner approves the app again.

**Tests:** `compliance/recent-sign-in-consent.test.ts › answers a request to a redirect the app's approval covers with a code and no question, and shows a request to one its metadata document added since with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed`.

### `keys-and-oauth/consent-wider-keeps-grant`

When a person approves, on the consent screen or the device approval page, a request from a client whose consent they gave before, the server MUST keep the grant's `id` in `GET /grants`.

**Reason:** An app asks for more access by authorizing again with the client it holds, because `PATCH /grants/{id}` never widens a grant (`keys-and-oauth/grant-narrow-ceiling`). The grant, and everything it made, stays the same grant.

**Tests:** `compliance/app-widening.test.ts › keeps the grant's id and holds the scopes it held with those approved`, `› keeps the grant's id and holds the scopes it held with those approved on the device approval page`, `compliance/oauth-tokens.test.ts › of a refresh token from before the person revoked the grant and approved the app again leaves the new approval`.

### `keys-and-oauth/consent-wider-keeps-scopes`

When a person approves, on the consent screen or the device approval page, a request from a client whose standing consent holds scopes, the server MUST list in `GET /grants` the scopes that consent held together with those the person approved.

**Reason:** An approval never takes access from an app. Narrowing is the owner's act at `PATCH /grants/{id}`, so a request that names only the new access still leaves the grant holding what it held.

**Tests:** `compliance/app-widening.test.ts › keeps the grant's id and holds the scopes it held with those approved`, `› keeps the grant's id and holds the scopes it held with those approved on the device approval page`.

### `keys-and-oauth/consent-wider-keeps-chains`

When a person approves more access for a client, the server MUST keep each refresh chain of that client's grant that has not ended.

**Reason:** Another process of the app may still hold an earlier chain. A chain ends only as the statements that end it say, such as `keys-and-oauth/grant-narrow-tokens`, and a widening is none of them.

**Tests:** `compliance/app-widening.test.ts › keeps each refresh chain of the grant that has not ended`.

### `keys-and-oauth/consent-wider-keeps-jobs`

When a person approves more access for a client whose grant holds a bulk job, the server MUST keep running the job.

**Reason:** A job belongs to the grant that queued it, and it fails once that grant ends. A widening keeps the grant, so the job goes on.

**Tests:** `compliance/app-widening.test.ts › keeps running a job the grant holds`, `› fails a job the grant holds once the grant ends, which the widening above did not do`.

### `keys-and-oauth/grant-end-fails-jobs`

When an app's grant ends, the server MUST end `failed`, before it answers, every job of the grant that has not ended, with the `error` and `result` that `items/job-credential-lost` and `items/job-failed-result` give.

**Reason:** an app approved again takes up the same grant, and a job the earlier approval allowed does not go on under the new one.

**Tests:** `compliance/app-widening.test.ts › fails a running job at once when its grant ends, keeps what it wrote, and resumes none of it when the app is approved again`.

### `keys-and-oauth/consent-prompt`

When an authorization request names `prompt=consent`, the server MUST show the consent screen whatever the standing consent covers.

**Tests:** `compliance/oauth-authorize.test.ts › asks again under prompt=consent, whatever the standing consent covers`.

### `keys-and-oauth/authorize-narrowed`

When an authorization request names a scope the instance cannot grant beside scopes it can, the server MUST drop that scope and authorize the rest.

**Reason:** A client that cached an older list of scopes is given what can still be granted, and the token answer's `scope` tells it what it got.

**Tests:** `compliance/oauth-authorize.test.ts › drops a requested scope the instance cannot grant, and authorizes the rest`.

### `keys-and-oauth/authorize-type-registered`

When an authorization request names `<type>:read` or `<type>:write` for a type registered while the server runs, the server MUST offer the scope on the consent screen and grant it when the person accepts it, without a restart.

**Reason:** An app that registers its own types asks for them at once, so the scopes the server can grant follow the type registry, not the registry at boot.

**Tests:** `compliance/oauth-authorize.test.ts › is offered and granted at once, to an app registered before it`.

### `keys-and-oauth/authorize-app-vendor`

When an authorization request names a read or write of `app.<vendor>.*` or `edge.app.<vendor>.*`, the server MUST offer the scope on the consent screen and grant it when the person accepts it, whether or not anything is registered under `app.<vendor>.` and whatever the client registered for.

**Reason:** An app reaches another app's vendor only through a grant that names it (`keys-and-oauth/app-vendor-explicit-grant`), asks for that vendor once rather than for each type or for `app.*`, and can ask before anything is kept there. The person's approval is what lets it in.

**Tests:** `compliance/oauth-authorize.test.ts › is offered and granted for app.<vendor>.*, reaches that vendor's types registered before and after, and no other vendor's`, `› is offered and granted for another vendor's namespace to an app registered for none, or for another's`, `› is offered and granted for a vendor nothing is kept under, on both axes, says nothing is kept there, and publishes no such scope`.

### `keys-and-oauth/app-vendor-reach`

When a token holds `app.<vendor>.*:write`, the server MUST confine the token's writes to the types under `app.<vendor>.`, whether registered before or after the grant.

**Tests:** `compliance/oauth-authorize.test.ts › is offered and granted for app.<vendor>.*, reaches that vendor's types registered before and after, and no other vendor's`.

### `keys-and-oauth/app-vendor-malformed`

If an authorization request names a read or write of `app.<name>.*` or `edge.app.<name>.*` where `app.<name>` is no `app.<vendor>` namespace, such as `app.a.b.*` or a name with an uppercase letter, then the server MUST drop that scope.

**Tests:** `compliance/oauth-authorize.test.ts › drops a vendor scope whose name is no app.<vendor> namespace`.

### `keys-and-oauth/app-vendor-unpublished`

The server MUST NOT list a scope naming an `app.<vendor>` namespace in the `scopes_supported` of its authorization server metadata.

**Reason:** The metadata takes no credential, and which apps an instance holds is the owner's own.

**Tests:** `compliance/oauth-authorize.test.ts › is offered and granted for a vendor nothing is kept under, on both axes, says nothing is kept there, and publishes no such scope`.

### `keys-and-oauth/app-vendor-grant-no-hold`

If a person approves a scope naming `app.<vendor>.*` for a client the approval does not share the vendor with (`keys-and-oauth/app-vendor-same-app`), then the server MUST NOT give the client the vendor in that approval.

**Reason:** Seeing what is kept under a vendor and holding the vendor are separate: a grant lets an app reach it, and an app comes to hold a vendor by registering the first type under it (`types/app-vendor-bound`), by the owner's move (`keys-and-oauth/app-vendor-move`) or by being the same app as the one that holds it.

**Tests:** `compliance/app-vendors.test.ts › gives an app holding only a vendor's write and metadata.types:write the vendor with its first type, and nothing before it`, `› refuses an app granted a vendor's write a type under it while another app or the owner holds it, and gives it neither`.

### `keys-and-oauth/device-app-vendor`

When a device code request names a read or write of `app.<vendor>.*` or `edge.app.<vendor>.*`, the server MUST issue the code, whether or not anything is registered under `app.<vendor>.` and whatever the client registered for.

**Tests:** `compliance/oauth-authorize.test.ts › is offered on a device code for app.<vendor>.*, with or without a type or a registration for it, and refused for a name that is no vendor`.

### `keys-and-oauth/extension-scope`

When an authorization request or a device code request names a read or write of `extension.*` or of `extension.<namespace>`, the server MUST offer the scope on the approval page and grant it when the person accepts it, whatever the client registered for.

**Reason:** an owner's sign-in can then read and write what apps and plugins keep on items, and give a key that access. Nothing registers a namespace, so none has to exist first.

**Tests:** `compliance/extension-scopes.test.ts › offers the wildcard and a namespace by name on both pages, in words that never say extension`, `› reaches one namespace by its name, and no other`.

### `keys-and-oauth/extension-scope-reach`

While an access token holds `extension.<namespace>` at a level, the server MUST give the token that level on that namespace, in place of the level of `extension.*`.

**Tests:** `compliance/extension-scopes.test.ts › reaches one namespace by its name, and no other`, `› grants the wildcard and a name beside it as each is chosen`.

### `keys-and-oauth/extension-scope-every`

While an access token holds `extension.*` at a level, the server MUST give the token that level on every extension namespace that no other scope of the token names.

**Tests:** `compliance/extension-scopes.test.ts › reads every namespace through the wildcard, one no scope can name included, and writes none through a read`, `› grants the wildcard and a name beside it as each is chosen`.

### `keys-and-oauth/extension-scope-type-first`

If an access token holding `extension.*` or `extension.<namespace>` asks for the extensions of an item whose type its scopes do not read, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/extension-scopes.test.ts › answers an item its scopes do not read as a missing item, whatever extension scope it holds`.

### `keys-and-oauth/extension-scope-form`

If an authorization request names a scope `extension.<namespace>` whose namespace is not `*` or dotted segments of ASCII letters, digits, hyphens and underscores of at most 128 bytes in all, or is `core`, `marfa` or `system`, then the server MUST drop that scope.

**Reason:** a scope is a space-separated word (RFC 6749 section 3.3), and an extension map knows an exact namespace or `*`, so `extension.app.cursor.*` would name neither. A namespace of any other form is reached through `extension.*`.

**Tests:** `compliance/extension-scopes.test.ts › drops an extension scope that names no namespace a scope can name`.

### `keys-and-oauth/extension-scope-published`

The server MUST list `extension.*:read` and `extension.*:write` in the `scopes_supported` of its authorization server metadata.

**Tests:** `compliance/extension-scopes.test.ts › publishes the wildcard and no namespace by name`.

### `keys-and-oauth/extension-scope-unpublished`

The server MUST NOT list a scope naming one extension namespace in the `scopes_supported` of its authorization server metadata.

**Reason:** The metadata takes no credential, and which apps keep something on the owner's items is the owner's own.

**Tests:** `compliance/extension-scopes.test.ts › publishes the wildcard and no namespace by name`.

### `keys-and-oauth/authorize-common`

When an authorization request names `common.*:read` or `common.*:write`, the server MUST offer the scope on the consent screen, titled "Shared types", and grant it when the person accepts it, whether or not a type is registered under `common.`.

**Reason:** an app that installs a plugin and then reads its shared types asks for the namespace once, before any type sits under it.

**Tests:** `compliance/oauth-authorize.test.ts › is offered and granted for common.* where no common type is registered, titled Shared types`.

### `keys-and-oauth/approval-app-rows`

When the consent screen offers `app.*` or `app.<vendor>.*`, the server MUST title the row "Every app’s own data" for `app.*` and "<vendor>’s own data" for `app.<vendor>.*`.

**Tests:** `compliance/oauth-authorize.test.ts › titles the rows for every app's data and for one vendor's data on the consent screen`.

### `keys-and-oauth/approval-app-row-reach`

When the consent screen offers `app.*`, or `app.<vendor>.*` where a type is registered under `app.<vendor>.` or an item holds one, the server MUST describe the row as what other apps keep for themselves for `app.*`, and as what the `<vendor>` app keeps for itself for `app.<vendor>.*`, each read for a read and read and changed for a write.

**Reason:** a grant that names another app's vendor reaches what that app keeps for itself, which the owner cannot otherwise tell from the row's title.

**Tests:** `compliance/oauth-authorize.test.ts › titles the rows for every app's data and for one vendor's data on the consent screen`, `› does not say nothing is kept where a forced delete left items or links under the vendor, and the token reads them`.

### `keys-and-oauth/approval-app-row-empty`

When the consent screen offers `app.<vendor>.*` or `edge.app.<vendor>.*` and nothing is kept under `app.<vendor>.` on that scope's side, the server MUST describe the row as what is later kept there, whoever keeps it, with nothing kept there yet.

**Reason:** no app may be there yet, and the grant covers what is kept there later by any app or by the owner. On the side of types, something is kept when a type is registered under the vendor or an item holds one; on the side of edge types, when an edge type is registered under it or an edge is of one.

**Tests:** `compliance/oauth-authorize.test.ts › is offered and granted for a vendor nothing is kept under, on both axes, says nothing is kept there, and publishes no such scope`.

### `keys-and-oauth/approval-app-row-kept`

When the consent screen offers `app.<vendor>.*` or `edge.app.<vendor>.*` and an item holds a type, or an edge is of an edge type, under `app.<vendor>.` that the registry no longer holds, such as after a forced delete, the server MUST NOT say that nothing is kept there on the row of that side.

**Reason:** approving the scope gives the app those items or links at once, so a page that says nothing is kept would say what it never checked.

**Tests:** `compliance/oauth-authorize.test.ts › does not say nothing is kept where a forced delete left items or links under the vendor, and the token reads them`.

### `keys-and-oauth/approval-extension-rows`

When an approval page offers `extension.*` or `extension.<namespace>`, the server MUST title the row "Details apps keep on your items" for `extension.*` and "Details kept under <namespace>" for `extension.<namespace>`.

**Reason:** an owner would take "extension" for a browser extension.

**Tests:** `compliance/extension-scopes.test.ts › offers the wildcard and a namespace by name on both pages, in words that never say extension`.

### `keys-and-oauth/approval-extension-row-reach`

When an approval page offers `extension.*` or `extension.<namespace>`, the server MUST say on the row that the details are what any app keeps on the owner's items, or what is kept there under the namespace whoever added them, that a write reads, changes and deletes them and a read reads them, and that the app needs access to the item too.

**Tests:** `compliance/extension-scopes.test.ts › offers the wildcard and a namespace by name on both pages, in words that never say extension`, `› says of a read that it reads, on both pages`.

### `keys-and-oauth/approval-extension-row-later`

When an approval page offers `extension.*`, the server MUST say on the row that it covers what is added later.

**Tests:** `compliance/extension-scopes.test.ts › offers the wildcard and a namespace by name on both pages, in words that never say extension`.

### `keys-and-oauth/approval-row-included`

Where a choice of a wider row on an approval page gives all that a narrower row outside its own Each Type list asks for, the server MUST say on the narrower row that it is included in the wider row, by that row's title, when the wider row is at any such choice, naming each of them.

**Reason:** setting a row to No Access while a wider row is allowed still gives the app what the row names, which the owner cannot tell from the row alone. Each Type is never such a choice, because it gives only the types chosen under it.

**Tests:** `compliance/extension-scopes.test.ts › says on a row another row covers at which of that row's choices it is included, for every kind of row, and not on one it does not cover`, `› says that a row is included in a wider row already held at Read Only when that is set higher, and a token has it`, `› grants the wildcard and a name beside it as each is chosen`.

### `keys-and-oauth/approval-row-reading-included`

Where a choice of a wider row on an approval page gives only the read of a narrower row, outside its own Each Type list, that asks for a write, and the app does not hold that read, the server MUST say on the narrower row that reading is included in the wider row, by that row's title, when the wider row is at any such choice, naming each of them.

**Tests:** `compliance/extension-scopes.test.ts › says on a row another row covers at which of that row's choices it is included, for every kind of row, and not on one it does not cover`, `› says on the page of a sign-in for every scope only that reading the username is included in the profile, drawn once or again`, `compliance/approval-screens.test.ts › shows no identifier under either row, because both are the same type`.

### `keys-and-oauth/authorize-narrowed-types`

When a person approves on the consent screen types chosen under an all-data or content scope the request named, the server MUST NOT let the token the code is exchanged for reach an item type the person left off.

**Reason:** A type under `*:read` or `content:read` is a narrowing of what was asked, not an addition to it, so it is granted though the request never wrote it, and the scope that covers it is not granted beside it. A scope that no named all-data or content scope covers, such as a write beside `*:read` or a permission, is refused by `keys-and-oauth/approval-types-beyond`, so this grants nothing a request that kept `*:read` or `content:read` would not have granted.

**Tests:** `compliance/approval-screens.test.ts › does not let a token for the types chosen reach a type left off`, `› issues an app that names no scope a token for exactly the types chosen read only, which reads them, is refused the rest and writes nothing`.

### `keys-and-oauth/authorize-narrowed-refresh`

When an app refreshes a token that was issued for types chosen in place of an all-data or content scope, the server MUST issue the new token for those types and not for that scope.

**Tests:** `compliance/approval-screens.test.ts › refreshes a token for the types chosen without widening them to all data`, `› issues an app that names no scope a token for exactly the types chosen read only, which reads them, is refused the rest and writes nothing`.

### `keys-and-oauth/authorize-nothing-grantable`

Where the redirect URI is on the loopback or in a private-use scheme, or a signed-in person's standing consent to the app covers it, if an authorization request names no scope the instance can grant, then the server MUST send the browser to the redirect URI with `error=invalid_scope`.

**Tests:** `compliance/oauth-authorize.test.ts › sends a request in which no scope can be granted to the redirect URI as invalid_scope`.

### `keys-and-oauth/authorize-pkce`

Where the redirect URI is on the loopback or in a private-use scheme, or a signed-in person's standing consent to the app covers it, if an authorization request carries no PKCE challenge, then the server MUST send the browser to the redirect URI with `error=invalid_request`.

**Tests:** `compliance/oauth-authorize.test.ts › is refused at the redirect URI without a PKCE challenge`.

### `keys-and-oauth/authorize-redirect-unregistered`

If an authorization request names a redirect URI the client did not register, then the server MUST send the browser to its own `/auth/error` page with `error=invalid_redirect`, never to that URI.

**Tests:** `compliance/oauth-authorize.test.ts › is sent to the error page, never to a redirect URI the app did not register`, `› sends a request naming a private-use redirect URI the app did not register to the error page`.

### `keys-and-oauth/authorize-error-web-unapproved`

If an authorization request is refused for a redirect URI the client registered that is a web address off the loopback, and no standing consent of a signed-in person covers that URI, then the server MUST send the browser to its own `/auth/error` page with the error, never to that URI.

**Reason:** RFC 9700 section 4.11.2: anyone can register an app with a web address, so sending an error there would make the server an open redirector. A loopback or private-use URI reaches a program on the person's device, and a standing consent means the person chose that address.

**Tests:** `compliance/oauth-authorize.test.ts › sends a refusal for a web app nobody approved to the error page, and to its redirect URI once the person approves it`.

### `keys-and-oauth/authorize-error-web-signed-out`

Where the redirect URI is a web address off the loopback, if an authorization request is refused while nobody is signed in, then the server MUST send the browser to its own `/auth/error` page with the error, never to that URI, whether or not the owner has approved the app.

**Reason:** With nobody signed in the server cannot tell an app the owner approved from an attempt to use it as a redirector (RFC 9700 section 4.11.2), so the owner's earlier approval is not read. Once a person is signed in whose standing consent covers the URI, the same refusal goes to it.

**Tests:** `compliance/oauth-authorize.test.ts › sends a refusal from nobody signed in to the error page for a web app the person approved, and to its redirect URI once they are signed in`.

### `keys-and-oauth/authorize-response-type`

Where the redirect URI is on the loopback or in a private-use scheme, or a signed-in person's standing consent to the app covers it, if an authorization request's `response_type` is missing or is not `code`, then the server MUST send the browser to the redirect URI with `error=unsupported_response_type`.

**Tests:** `compliance/oauth-authorize.test.ts › sends a request for a response type other than code to the redirect URI as unsupported_response_type`.

### `keys-and-oauth/authorize-client-grant`

Where the redirect URI is on the loopback or in a private-use scheme, or a signed-in person's standing consent to the app covers it, if an authorization request comes from a client whose registration does not name the `authorization_code` grant, then the server MUST send the browser to the redirect URI with `error=unauthorized_client`.

**Tests:** `compliance/oauth-authorize.test.ts › sends a request from an app not registered for the authorization code grant to the redirect URI as unauthorized_client`.

### `keys-and-oauth/authorize-response-issuer`

When the server sends the browser to a redirect URI with an authorization response, a code or an error, the server MUST carry `iss` in it, equal to the `issuer` its authorization server metadata names.

**Reason:** the metadata sets `authorization_response_iss_parameter_supported` to `true` (RFC 9207), and a client that relies on it, as an MCP host does, rejects a response without `iss`.

**Tests:** `compliance/oauth-authorize.test.ts › sends its issuer with the code and with each error it sends to a redirect URI`.

### `keys-and-oauth/authorize-error-description`

When the server sends the browser to a redirect URI with an authorization error, the server MUST carry an `error_description` in it that says in words why the request was refused.

**Reason:** the error code alone does not tell a person who reads the app's failure screen what to change.

**Tests:** `compliance/oauth-authorize.test.ts › says why in an error_description with each error it sends to a redirect URI`.

### `keys-and-oauth/authorize-private-use`

When a person accepts an authorization request that names a private-use redirect URI the client registered, the server MUST send the browser to that URI, with the scheme and path as registered, carrying the code and the request's `state`.

**Tests:** `compliance/oauth-authorize.test.ts › sends the code to the private-use redirect URI the app registered, which the app exchanges there`.

### `keys-and-oauth/authorize-max-age`

When an authorization request names `max_age`, and nobody is signed in or the person's browser session began more than `max_age` seconds before the request, the server MUST send the browser to sign in before it issues a code.

**Reason:** OpenID Connect Core section 3.1.2.1 and RFC 9470 section 4: an app asks for a fresh sign-in this way to meet `keys-and-oauth/step-up-challenge`. `max_age=0` asks for a new sign-in whatever the session's age.

**Tests:** `compliance/step-up.test.ts › sends a browser that signed in longer ago than max_age to sign in again, and the code it then issues carries the new sign-in`, `› sends a browser that signed in this moment to sign in again under max_age=0`.

### `keys-and-oauth/authorize-max-age-met`

When an authorization request names `max_age` and the person's browser session began at most `max_age` seconds before the request, the server MUST answer the request as it would one that names no `max_age`.

**Tests:** `compliance/step-up.test.ts › issues a code at once to a browser that signed in within max_age`.

### `keys-and-oauth/authorize-max-age-signed-in`

When a person signs in again for an authorization request that named `max_age`, the app's standing consent covers the request, the owner has approved its redirect URI for the app and approving it would share no vendor (`keys-and-oauth/consent-vendor-unshared`), the server MUST send the browser to the redirect URI with a code, without the consent screen.

**Tests:** `compliance/step-up.test.ts › sends a browser that signed in longer ago than max_age to sign in again, and the code it then issues carries the new sign-in`.

### `keys-and-oauth/authorize-max-age-none`

Where the redirect URI is on the loopback or in a private-use scheme, if an authorization request names `prompt=none` and a `max_age` that the person's browser session began more than that many seconds before, then the server MUST send the browser to the redirect URI with `error=login_required` and no code.

**Tests:** `compliance/step-up.test.ts › answers login_required under prompt=none to a browser that signed in longer ago than max_age`.

### `keys-and-oauth/authorize-max-age-invalid`

Where the redirect URI is on the loopback or in a private-use scheme, if an authorization request names a `max_age` that is not a whole number of seconds written in digits alone, or is more than 9223372036854775 seconds, then the server MUST send the browser to the redirect URI with `error=invalid_request`, the request's `state` and no code.

**Tests:** `compliance/step-up.test.ts › refuses a max_age that is not a whole number of seconds or is too large with invalid_request at the redirect URI`.

### `keys-and-oauth/prompt-none-login`

Where the redirect URI is on the loopback or in a private-use scheme, if an authorization request naming `prompt=none` comes from nobody signed in, then the server MUST send the browser to the redirect URI with `error=login_required` and the request's `state`.

**Tests:** `compliance/oauth-authorize.test.ts › sends a request from nobody signed in to the redirect URI as login_required`, `compliance/signed-in-apps.test.ts › is answered login_required under prompt=none from nobody signed in, and is not caught up`.

### `keys-and-oauth/prompt-none-login-web`

Where the redirect URI is a web address off the loopback, if an authorization request naming `prompt=none` comes from nobody signed in, then the server MUST send the browser to its own `/auth/error` page with `error=login_required`, never to the redirect URI.

**Reason:** A web page that tries a silent sign-in this way ends on the server's page and never receives `login_required` at its own address, so an app that expects the standard answer there does not get it. `keys-and-oauth/prompt-none-login` is the answer for a loopback or private-use address.

**Tests:** `compliance/oauth-authorize.test.ts › sends a refusal from nobody signed in to the error page for a web app the person approved, and to its redirect URI once they are signed in`.

### `keys-and-oauth/prompt-none-alone`

Where the redirect URI is on the loopback or in a private-use scheme, or a signed-in person's standing consent to the app covers it, if an authorization request that no other invalid field refuses first names `prompt` as more than one word, split on ASCII whitespace, one of them `none`, even when every word is `none`, then the server MUST send the browser to the redirect URI with `error=invalid_request`, the request's `state` and no code.

**Reason:** OpenID Connect Core section 3.1.2.1 forbids combining `none` with another value. The server checks for this combination after resolving the client, validating the redirect URI, and checking the resource, response type, grant type, and PKCE challenge.

**Tests:** `compliance/oauth-authorize.test.ts › refuses prompt=none combined with another value at the redirect URI as invalid_request`.

### `keys-and-oauth/prompt-none-consent`

Where the redirect URI is on the loopback or in a private-use scheme, or a signed-in person's standing consent to the app covers it, if a signed-in person's authorization request naming `prompt=none` names a scope no standing consent covers, or a redirect URI the owner has not approved for the app, then the server MUST send the browser to the redirect URI with `error=consent_required` and the request's `state`.

**Tests:** `compliance/oauth-authorize.test.ts › sends a request no consent covers to the redirect URI as consent_required`, `compliance/recent-sign-in-consent.test.ts › sends a request that only reads and no standing consent covers to the redirect URI as consent_required under prompt=none, whatever the age of the session`, `compliance/recent-sign-in-consent.test.ts › sends a request to a redirect its metadata document added since to that redirect as consent_required under prompt=none, and answers one to a redirect the app's approval covers with a code`.

### `keys-and-oauth/prompt-none-code`

When a signed-in person's authorization request naming `prompt=none` names only scopes a standing consent covers and a redirect URI the owner has approved for the app, the server MUST send the browser to the redirect URI with a code.

**Tests:** `compliance/oauth-authorize.test.ts › answers a request a standing consent covers with a code`, `compliance/recent-sign-in-consent.test.ts › sends a request to a redirect its metadata document added since to that redirect as consent_required under prompt=none, and answers one to a redirect the app's approval covers with a code`.

### `keys-and-oauth/consent-recent-needed`

If a browser session that signed in more than fifteen minutes ago accepts on the consent screen with a scope the app's standing consent does not cover, a scope that only reads and `offline_access` included, accepts a request whose approval would share a vendor the client does not hold (`keys-and-oauth/app-vendor-same-app`), or accepts a request whose approval would approve a redirect URI the owner has not approved for the app, then the server MUST answer `403` with `X-Error-Code` `forbidden` and issue no code.

**Reason:** The owner's approval is what gives an app access, and access that only reads still reaches everything the owner keeps, so anything new an app is given needs the password or a passkey from the last fifteen minutes. An app the owner approved before signs in again with no question (`keys-and-oauth/consent-standing`).

**Tests:** `compliance/recent-sign-in-consent.test.ts › refuses a session that signed in more than fifteen minutes ago 403 for a permission or a write, and a fresh session approves the same request`, `› refuses a session that signed in more than fifteen minutes ago 403 for scopes that only read, and a fresh session approves the same request`, `› refuses a session that signed in more than fifteen minutes ago 403 for a request mixing access the app holds with access it does not, and approves the held part alone`, `› refuses a session that signed in more than fifteen minutes ago 403 for offline_access added to access the app holds, and answers offline_access the app holds with a code`, `› refuses a browser that approves a request on a screen left open past fifteen minutes 403, whatever it asks for, and issues no code`, `› approves a request that only reads once a session that signed in more than fifteen minutes ago confirms it's the owner, by password or by passkey`, `› shows an app's held request that would share a vendor with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed`, `› answers a request to a redirect the app's approval covers with a code and no question, and shows a request to one its metadata document added since with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed`.

### `keys-and-oauth/consent-recent-json`

If a request that `keys-and-oauth/consent-recent-needed` refuses does not ask for HTML as `errors/html-page` reads `Accept`, then the server MUST answer the refusal `authentication/recent-refusal` states.

**Reason:** The consent screen's script sends such a request. It recognises the refusal, asks the person to confirm it's them (`authentication/confirm-replaces`) and sends the approval once more.

**Tests:** `compliance/recent-sign-in-consent.test.ts › refuses a browser that approves a request on a screen left open past fifteen minutes 403, whatever it asks for, and issues no code`, `› approves a request that only reads once a session that signed in more than fifteen minutes ago confirms it's the owner, by password or by passkey`.

### `keys-and-oauth/consent-recent-page`

If a request that `keys-and-oauth/consent-recent-needed` refuses asks for HTML as `errors/html-page` reads `Accept`, then the server MUST answer a page whose Sign In link opens the sign-in form and, after a sign-in, returns the browser to the consent screen of the same authorization request.

**Reason:** A browser posting the form without script has no dialog, so the link is its way to finish.

**Tests:** `compliance/recent-sign-in-consent.test.ts › offers a form posted without script from an old sign-in a Sign In link that returns to the same request, which the owner then approves`.

### `keys-and-oauth/consent-recent-held`

When a browser session that signed in more than fifteen minutes ago accepts on the consent screen with only scopes the app's standing consent covers, for a request whose approval would share no vendor and approve no redirect URI the owner has not approved for the app, the server MUST send the browser to the redirect URI with a code.

**Tests:** `compliance/recent-sign-in-consent.test.ts › approves from a session that signed in more than fifteen minutes ago a permission the app was approved for before, and refuses a second one`, `› refuses a session that signed in more than fifteen minutes ago 403 for a request mixing access the app holds with access it does not, and approves the held part alone`.

### `keys-and-oauth/consent-page-confirm`

When a signed-in owner opens `/auth/consent` for a request that names a scope the app's standing consent does not cover, for a request whose approval would share a vendor the client does not hold (`keys-and-oauth/app-vendor-same-app`), or for a request whose approval would approve a redirect URI the owner has not approved for the app, the server MUST answer `200` with the consent screen holding the "Confirm it's you" dialog, whatever the age of the session.

**Reason:** The screen is shown to a session older than fifteen minutes, which confirms it's the owner when Allow is pressed, and to a fresh one, because a screen left open can pass its fifteen minutes before the person decides.

**Tests:** `compliance/recent-sign-in-consent.test.ts › shows a session that signed in more than fifteen minutes ago a request for access the app does not hold, reads included, with the way to confirm it's them`, `› shows an app's held request that would share a vendor with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed`, `› answers a request to a redirect the app's approval covers with a code and no question, and shows a request to one its metadata document added since with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed`.

### `keys-and-oauth/consent-page-held`

When a browser session that signed in more than fifteen minutes ago opens `/auth/consent` for a request whose scopes the app's standing consent covers and whose approval would share no vendor and approve no redirect URI the owner has not approved for the app, the server MUST answer `200` with the consent screen holding no "Confirm it's you" dialog.

**Tests:** `compliance/recent-sign-in-consent.test.ts › shows a session that signed in more than fifteen minutes ago a request the app's standing consent covers, with no question`, `› approves an app's held request that would share a vendor from a fresh session, then answers it with a code and no question from an older one`.

## What the approval pages offer

The consent screen at `/auth/consent` and the device approval page at `/auth/device/consent` are the two pages a person approves an app on. Their choices come from the request's scopes and from the consent the app already holds. Every choice is a form field named `scopes` whose value is a scope the request names, except the types chosen in place of all data or content, and the permissions. A row for all data or content that is set to choose types posts `choose-types:` followed by `*` or `content`, and the types under that row are fields named `types:` followed by the same, whose values are scopes that the row's own scope covers. The permissions are given by one admin level posted as `admin` and, under the level Custom, by fields named `powers` whose values are permissions the request names. So what a form posts is the request narrowed. A form also posts a field named `held`, whose value the server sets from the access the app held when the page was drawn.

### `keys-and-oauth/approval-starts-at-asked`

Where a request names a scope other than `offline_access` that the app's standing consent does not cover, when the server draws the consent screen or the device approval page for it, except a page drawn again as `keys-and-oauth/approval-held-changed-page` states, the server MUST start every choice on the page at the most the request names for it: each type at the level asked, the admin level at `full` and each `powers` row at Allow.

**Reason:** Most people give an app what it asked for, so the page as first drawn says yes to the whole request, and a person who wants less turns choices down (`keys-and-oauth/approval-as-drawn`). A page drawn again starts at the choices the person made (`keys-and-oauth/approval-redraw-kept`).

**Tests:** `compliance/approval-screens.test.ts › starts every choice at what the request names, on both pages`.

### `keys-and-oauth/approval-as-drawn`

When a person approves on the consent screen or the device approval page, except a page drawn again as `keys-and-oauth/approval-held-changed-page` states, with every field as the page drew it, and the app's standing consent holds the same access as when the page was drawn, the server MUST grant every scope the request names.

**Reason:** The choices start at what the request names (`keys-and-oauth/approval-starts-at-asked`), and the levels are always posted, so a page approved without opening its choices grants the request. A page drawn again shows the person's own choices, so approving it grants what it shows rather than the request. A page drawn on other access grants nothing (`keys-and-oauth/approval-held-changed`). The rule for a recent sign-in (`keys-and-oauth/consent-recent-needed`, `keys-and-oauth/device-recent-needed`) applies to the scopes that result.

**Tests:** `compliance/approval-screens.test.ts › grants the whole request for a page approved as drawn, on both pages`.

### `keys-and-oauth/approval-nothing-new`

Where every scope a request names other than `offline_access` is covered by the app's standing consent, the server MUST offer no choice on the consent screen or the device approval page.

**Reason:** There is nothing new to give, so the page shows what the app holds (`keys-and-oauth/approval-held-shown`) and asks only for a yes or a no. A request that names only `offline_access` offers nothing to choose either.

**Tests:** `compliance/approval-screens.test.ts › offers nothing to choose where the app's standing consent covers every scope, on both pages`, `› offers nothing to choose where the request names only offline_access`.

### `keys-and-oauth/approval-held-changed`

If a signed-in person whose browser session meets any new sign-in the request requires (`keys-and-oauth/authorize-max-age`, `keys-and-oauth/device-max-age-sign-in`) approves, on the consent screen or the device approval page, a request whose authorization link the server verifies and has not expired, or whose device code is still pending and was confirmed on the check page in that browser session (`keys-and-oauth/device-decision-unchecked`), with a `held` value other than the one the server sets for the access the app's standing consent holds when the approval commits, then the server MUST grant nothing, whatever else the post names.

**Reason:** A browser session that must first sign in again is sent to sign in, and one that has not confirmed the device code is sent to the check page, and the decision is read only once it has done so. Every choice on the page, and what Full Access or Read Only holds, was read against what the app held when the page was drawn. A page left open while the person narrows or disconnects the app in another tab would otherwise give back a power the person removed, or grant against a list the person never saw. The `held` value is read before anything else the post names, so a post from such a page is never read as granted or refused on what it chose (`keys-and-oauth/approval-as-drawn`, `keys-and-oauth/approval-beyond-shown`, `keys-and-oauth/approval-admin-beyond`, `keys-and-oauth/approval-types-beyond`).

**Tests:** `compliance/approval-screens.test.ts › draws the page again and restores no power the person removed while it was open, at Full Access and at Read Only, on both pages`, `› draws the consent screen again and grants nothing once the app is disconnected while it is open`, `› gives back no held read through Read Only beside the write once the app is disconnected`, `› draws the page again for a post with no held field from an app that holds access, and approves one from an app that holds none`, `› draws the page again for a stale post that names more than the request, rather than refusing it`.

### `keys-and-oauth/approval-held-changed-pending`

If a signed-in person approves, on the device approval page, a device code that is still pending with a `held` value other than the one the server sets for the access the app's standing consent holds when the approval commits, then the server MUST leave the device code pending.

**Reason:** The person has not yet answered the page that is true now, so the app keeps waiting for that answer rather than being told no.

**Tests:** `compliance/approval-screens.test.ts › draws the page again and restores no power the person removed while it was open, at Full Access and at Read Only, on both pages`.

### `keys-and-oauth/approval-held-changed-page`

Where an approval's `Accept` header does not name `application/json` or names `text/html`, each read as a media range without regard to case and refused by a quality of zero, when the server grants nothing for the approval as `keys-and-oauth/approval-held-changed` states, the server MUST answer `409` with the same page drawn for the access the app holds now, saying that the app's access changed after the page opened.

**Reason:** The person decides again on what is true now, and the page drawn again carries the `held` value an approval of it needs. The status is `409` so that a script reading the answer tells the page drawn again from one that answered the approval.

**Tests:** `compliance/approval-screens.test.ts › draws the page again and restores no power the person removed while it was open, at Full Access and at Read Only, on both pages`, `› draws the consent screen again and grants nothing once the app is disconnected while it is open`, `› answers the conflict a caller that takes only JSON reads, and leaves the code pending`.

### `keys-and-oauth/approval-held-changed-json`

Where an approval's `Accept` header names `application/json` and not `text/html`, each read as a media range without regard to case and refused by a quality of zero, when the server grants nothing for the approval as `keys-and-oauth/approval-held-changed` states, the server MUST answer `409` with the error code `conflict`.

**Reason:** A caller that reads only JSON gets the error every other JSON answer gives, and reads the page again to decide.

**Tests:** `compliance/approval-screens.test.ts › draws the consent screen again and grants nothing once the app is disconnected while it is open`, `› answers the conflict a caller that takes only JSON reads, and leaves the code pending`.

### `keys-and-oauth/approval-redraw-kept`

When the server draws the consent screen or the device approval page again as `keys-and-oauth/approval-held-changed-page` states, the server MUST start each choice on it at the value the approval posted for it where the page still offers that value, and otherwise at its least: the choice whose value is empty, the admin level `none` or Don't Allow.

**Reason:** The person made those choices a moment ago, so the page drawn again keeps them rather than starting over at what the request names. A choice the post did not make, or that the page no longer offers, starts where it gives nothing, so the page drawn again never chooses more than the person did.

**Tests:** `compliance/approval-screens.test.ts › draws the page again with the choices the post made that it still offers, open, on both pages`, `› draws each list of types again with what the post chose under its own row, on both pages`.

### `keys-and-oauth/approval-redraw-open`

When the server draws the consent screen or the device approval page again as `keys-and-oauth/approval-held-changed-page` states, the server MUST show the page's choices open.

**Reason:** The page says the access changed, so the person sees at once the choices to check.

**Tests:** `compliance/approval-screens.test.ts › draws the page again with the choices the post made that it still offers, open, on both pages`.

### `keys-and-oauth/approval-held-absent`

Where an approval post carries no field named `held`, the server MUST read it as posted from a page drawn while the app held nothing.

**Reason:** A post that does not say what the page showed is held to the narrowest page, so it never grants against access the app holds that the person did not see (`keys-and-oauth/approval-held-changed`).

**Tests:** `compliance/approval-screens.test.ts › draws the page again for a post with no held field from an app that holds access, and approves one from an app that holds none`.

### `keys-and-oauth/approval-one-control`

While an app holds no access to an item type, where a request names both the read and the write of it, the server MUST offer that type, on the consent screen or the device approval page, as one control with the choices no access, read only and read and edit.

**Reason:** Two boxes for one type let a person turn on writing and turn off reading, which is not a level anyone means. Once the app holds the read, `keys-and-oauth/approval-levels-held` takes no access away and the control starts at read only.

**Tests:** `compliance/approval-screens.test.ts › offers a type asked at both levels as one control on both pages`.

### `keys-and-oauth/approval-edit-words`

Where the consent screen or the device approval page offers the choice read and edit for an item type or for content, the server MUST say under the items that edit includes adding and deleting.

**Reason:** Read and Edit is the write level, which creates, changes and deletes items, a delete moving the item to the bin. Destroying a trashed item for good takes the separate power `items.purge`, which the page offers among the admin powers. Editing a definition, a link type or the profile adds and deletes no item, so those choices do not bring the line: `metadata.types:write` registers and changes types, and deleting one takes `schema.write`.

**Tests:** `compliance/approval-screens.test.ts › says that editing includes adding and deleting items, where a level to edit is offered, on both pages`.

### `keys-and-oauth/approval-levels-asked`

The server MUST NOT offer, on the consent screen or the device approval page, a level for a type above the highest level the request names for it.

**Tests:** `compliance/approval-screens.test.ts › offers no level above the one the request names, on both pages`.

### `keys-and-oauth/approval-only-asked`

The server MUST NOT offer, on the consent screen or the device approval page, a choice for a scope the request does not name.

**Reason:** Links between items, an app's own metadata and the profile appear only when an app asks for them.

**Tests:** `compliance/approval-screens.test.ts › offers only the scopes the request names, on both pages`.

### `keys-and-oauth/approval-open-ended`

Where a request names a scope that reaches types registered later, the server MUST say, on the consent screen or the device approval page, under the items, whether types added later are included.

**Tests:** `compliance/approval-screens.test.ts › says under the items that a scope reaching later types does, on both pages`.

### `keys-and-oauth/approval-admin-level`

Where a request names a permission that the app's standing consent does not cover, the server MUST offer, on the consent screen and the device approval page, an admin level as a form field named `admin`, with the values `full`, `none` and `custom`, and with `full` selected except on a page drawn again as `keys-and-oauth/approval-held-changed-page` states.

**Reason:** The permissions look after the instance rather than reach what the owner keeps, so a person gives them as one level, as they give a type its level, and Custom chooses them one by one. The level starts at everything asked, as every choice does on a page first drawn (`keys-and-oauth/approval-starts-at-asked`).

**Tests:** `compliance/approval-screens.test.ts › offers the permissions a request names as one admin level at Full Access, each row starting at Allow, on both pages`.

### `keys-and-oauth/approval-admin-read-only`

Where the permissions a request names that the app's standing consent does not cover include at least one of `instance.read` and `audit.read` and at least one permission outside those two, the server MUST offer, on the consent screen and the device approval page, the admin level `read_only` in the field named `admin`.

**Reason:** Read Only lets the owner grant the requested server health and activity log reads. `blobs.manage` is outside it because it reads the contents of every file (`blobs/read-blobs-manage-or-local`), and permits uploads and removal of stored copies.

**Tests:** `compliance/approval-screens.test.ts › offers Read Only only where it holds some of the powers asked and not all, on both pages`, `› draws the page again and restores no power the person removed while it was open, at Full Access and at Read Only, on both pages`.

### `keys-and-oauth/approval-admin-read-only-withheld`

Where the permissions a request names that the app's standing consent does not cover are all among `instance.read` and `audit.read`, or include neither of them, the server MUST NOT offer the admin level `read_only` on the consent screen or the device approval page.

**Reason:** Where Read Only would give every power asked it is Full Access, and where it would give none it is No Access, so it is offered only where it differs from both.

**Tests:** `compliance/approval-screens.test.ts › offers Read Only only where it holds some of the powers asked and not all, on both pages`.

### `keys-and-oauth/approval-admin-rows`

Where the consent screen or the device approval page offers an admin level, the server MUST offer on it a form field named `powers` for each permission the request names that the app's standing consent does not cover, with the choices Allow, whose value is the permission, and Don't Allow, whose value is empty, and with Allow selected except on a page drawn again as `keys-and-oauth/approval-held-changed-page` states.

**Reason:** Custom starts from the powers Full Access gives, so a person who opens it turns off what they do not want.

**Tests:** `compliance/approval-screens.test.ts › offers the permissions a request names as one admin level at Full Access, each row starting at Allow, on both pages`, `› shows Make keys and Manage every key as two choices, and in the summary of the request, on both pages`.

### `keys-and-oauth/approval-files-every-type`

Where the consent screen or the device approval page offers `blobs.manage`, the server MUST say on its row that it includes files on items the owner does not allow.

**Reason:** the permission reads the contents of every file (`blobs/read-blobs-manage-or-local`), so what the owner chooses for items on the same page does not limit it.

**Tests:** `compliance/approval-screens.test.ts › says on the row and in the summary of the request that blobs.manage reads every file, on both pages`.

### `keys-and-oauth/approval-admin-none`

Where a request names no permission that the app's standing consent does not cover, the server MUST NOT offer a field named `admin` or `powers` on the consent screen or the device approval page.

**Reason:** There is nothing to choose. A permission the app holds is shown with what it holds (`keys-and-oauth/approval-held-shown`) and never offered for removal, as `keys-and-oauth/approval-levels-held` holds for types.

**Tests:** `compliance/approval-screens.test.ts › shows no admin level to a request that names no permission, on both pages`, `› offers no admin level or row for a power the app holds, on both pages`.

### `keys-and-oauth/approval-admin-grants`

When a person approves on the consent screen or the device approval page with `admin` posted as `full`, `read_only` or `none`, the server MUST add to what the post chooses every permission the request names for `full`, only those of them among `instance.read` and `audit.read` for `read_only`, and no permission for `none`.

**Reason:** The page posts the level, and the server maps it, so the page decides nothing about what a level holds. The held permissions come from the standing consent (`keys-and-oauth/approval-held-now`), so No Access keeps them.

**Tests:** `compliance/approval-screens.test.ts › grants the permissions of the admin level posted, on both pages`.

### `keys-and-oauth/approval-admin-custom`

When a person approves on the consent screen or the device approval page with `admin` posted as `custom`, the server MUST add to what the post chooses exactly the permissions the fields named `powers` carry.

**Tests:** `compliance/approval-screens.test.ts › grants under Custom exactly the powers allowed`.

### `keys-and-oauth/approval-admin-rows-ignored`

Where an approval post carries no `admin` field or a value other than `custom`, the server MUST NOT read the fields named `powers` that the post carries.

**Reason:** A page without scripts shows and posts every row whatever level is chosen, so the level decides which rows count, as choosing types on a row decides whether the types under it count. The page says so under the rows (`keys-and-oauth/approval-rows-count-when`).

**Tests:** `compliance/approval-screens.test.ts › counts no power row posted beside a level other than Custom`.

### `keys-and-oauth/approval-rows-count-when`

The server MUST say, on the consent screen and the device approval page, under the `powers` rows and under each group of type controls chosen in place of all data or content, which choice of the control above them makes them count.

**Reason:** A page without scripts shows every row whatever is chosen above them (`keys-and-oauth/approval-admin-rows-ignored`, `keys-and-oauth/approval-types-unchosen`), so a person setting a row there learns that it counts only under Custom or Each Type. A page running its script shows the rows only under that choice, and hides the line.

**Tests:** `compliance/approval-screens.test.ts › says under the rows a page without scripts shows which choice makes them count, on both pages`.

### `keys-and-oauth/approval-admin-beyond`

If an approval posted from the consent screen, or from the device approval page for a device code the browser session confirmed on the check page, carries the `held` value the server sets for the access the app's standing consent holds when the approval commits, and names an `admin` value other than `full`, `read_only`, `none` and `custom`, names `admin` where the request names no permission, names a permission in a field named `scopes`, or with `admin` posted as `custom` names a non-empty `powers` value that is not a permission the request names, then the server MUST answer `400`.

**Reason:** As with a scope (`keys-and-oauth/approval-beyond-shown`), a form can only narrow the request, and a post asking for more than the page showed is refused whole. A permission is given only by the admin level, so a permission posted as a scope would pass the level the person chose.

**Tests:** `compliance/approval-screens.test.ts › refuses an admin level or a power the request did not name, or a permission posted as a scope, and grants nothing`.

### `keys-and-oauth/approval-admin-beyond-nothing`

If the server answers `400` to an approval as `keys-and-oauth/approval-admin-beyond` states, then the server MUST grant nothing.

**Tests:** `compliance/approval-screens.test.ts › refuses an admin level or a power the request did not name, or a permission posted as a scope, and grants nothing`.

### `keys-and-oauth/approval-held-shown`

While an app holds consent, the server MUST show on the consent screen and the device approval page what the app holds, apart from what the request newly asks for.

**Tests:** `compliance/approval-screens.test.ts › shows what the app holds apart from what it asks for, on both pages`.

### `keys-and-oauth/approval-levels-held`

While an app holds access to a type, the server MUST NOT offer, on the consent screen or the device approval page, a level for that type below the level the app holds.

**Reason:** Neither page lowers an app's access.

**Tests:** `compliance/approval-screens.test.ts › offers no level below what the app holds, on both pages`.

### `keys-and-oauth/approval-keep-held`

While an app holds the read of an item type or of the profile and not its write, and a request names the write of it, the server MUST offer, on the consent screen or the device approval page, the choice read only, which posts no scope, beside the choice read and edit.

**Reason:** The page offers no level below what the app holds, so without this choice a person who holds the read could not decline the write: the only choice left would be the write. Choosing the held read leaves the standing consent as it is and asks nothing new. It posts no scope even where the request names the read.

**Tests:** `compliance/approval-screens.test.ts › offers the held read beside the write, on both pages, for an item type's write asked while its read is held`, `› offers the held read beside the write, on both pages, for a type's write asked beside a wildcard read the app holds`, `› offers the held read beside the write, on both pages, for the profile's write asked while its read is held`.

### `keys-and-oauth/approval-never-lowers`

When a person approves on the consent screen or the device approval page, the server MUST keep every scope the app already holds.

**Reason:** The page shows what is held and cannot lower it, so a submission that omits a held scope does not lower it either. The token the approval makes carries what was chosen and the held scopes the request names.

**Tests:** `compliance/approval-screens.test.ts › keeps what the app holds when a narrower choice is approved on the consent screen`, `› keeps what the app holds when a narrower choice is approved on the device approval page`.

### `keys-and-oauth/approval-held-now`

When a person approves on the consent screen or the device approval page, the server MUST add to the approval only the scopes the request names that the app's standing consent covers when the approval commits.

**Reason:** The page posts the person's choices and the mechanisms, not the access the app holds, and an approval from a page drawn on other access grants nothing (`keys-and-oauth/approval-held-changed`). Disconnecting the app also ends a device code still waiting for an answer, so a screen left open has no code to approve.

**Tests:** `compliance/approval-screens.test.ts › adds the access the app still holds to what is approved on the consent screen`, `› adds the access the app still holds to what is approved on the device approval page`, `› refuses the device code of a screen left open once the app is disconnected, and grants nothing`.

### `keys-and-oauth/approval-write-read`

When an approval names a write scope for an item type and the request also names the read scope of that type, the server MUST issue the token for both.

**Reason:** A write includes the read, so "read and edit" gives a token the same scopes as before a level was one control.

**Tests:** `compliance/approval-screens.test.ts › issues the read a chosen write includes`.

### `keys-and-oauth/approval-beyond-shown`

If an approval posted from the consent screen, or from the device approval page for a device code the browser session confirmed on the check page, carries the `held` value the server sets for the access the app's standing consent holds when the approval commits, and names a scope the request did not name, then the server MUST answer `400`.

**Reason:** A form can only narrow the request. A post asking for more than the page showed is refused whole.

**Tests:** `compliance/approval-screens.test.ts › refuses a consent decision that names a scope the request did not, and grants nothing`, `› refuses a device approval that names a scope the code did not carry, and leaves the code pending`.

### `keys-and-oauth/approval-beyond-nothing`

If the server answers `400` to an approval as `keys-and-oauth/approval-beyond-shown` states, then the server MUST grant nothing.

**Reason:** Not even the scopes beside the extra one are granted.

**Tests:** `compliance/approval-screens.test.ts › refuses a consent decision that names a scope the request did not, and grants nothing`, `› refuses a device approval that names a scope the code did not carry, and leaves the code pending`.

### `keys-and-oauth/approval-all-data-types`

Where a request names the all-data scope `*:read` or `*:write`, or the content scope `content:read` or `content:write`, the server MUST offer on the consent screen and the device approval page the choice to choose types beside the levels the request names for that scope, and one control for each item type registered on the instance, except the types under the `system`, `marfa` and `app` roots and the types the app already holds in full.

**Reason:** Your items, including types added later, is one choice, and an owner who would give less chooses the types instead. Your content is all data but the `system`, `marfa` and `app` types, and it is what an app that names no scope is registered for (`keys-and-oauth/register-default-scope`), so its row offers the same types, and the owner of an app such as an MCP client can narrow it to some of them. A type under `system` or `marfa` holds the instance's own bookkeeping and is not data the person keeps, so it is never a choice, though all data reaches it. A type under `app` is an app's own machinery, which neither scope reaches (`keys-and-oauth/content-excludes-app`). A type the app holds in full is shown under what the app already holds (`keys-and-oauth/approval-held-shown`) and offered no control.

**Tests:** `compliance/approval-screens.test.ts › offers all data as one choice with the choice to choose types, and a control for each type, on both pages`, `› offers no choice of types for a request that does not name all data`, `› keeps the types an app holds when it asks again for all data, and shows them as held`, `› offers an app that names no scope the owner's content and links, read only beside read and edit or chosen types, and no permission`, `› offers content with the choice to choose types, at no level above the one asked, on both pages`.

### `keys-and-oauth/approval-types-levels`

The server MUST NOT offer, for a type chosen in place of all data or content, a level above the highest level the request names for that scope.

**Tests:** `compliance/approval-screens.test.ts › offers a type no higher than the level asked for all data`, `› offers content with the choice to choose types, at no level above the one asked, on both pages`.

### `keys-and-oauth/approval-types-grant`

When a person approves on the consent screen or the device approval page with types chosen on a row for all data or content, the server MUST issue a token that carries for that row exactly the types turned on under it, and not the row's own scope.

**Reason:** The reads `keys-and-oauth/approval-write-read` adds and the held scopes `keys-and-oauth/approval-held-now` adds come on top. The other row, where the request names both, gives what it is set to itself.

**Tests:** `compliance/approval-screens.test.ts › issues a token for exactly the types chosen, and not all data, on the consent screen`, `› issues a token for exactly the types chosen, and not all data, on the device approval page`, `› issues an app that names no scope a token for exactly the types chosen read only, which reads them, is refused the rest and writes nothing`, `› issues a token for exactly the types chosen in place of content, and not content, on the device approval page`, `› counts each list of types only under its own row, on both pages`.

### `keys-and-oauth/approval-types-unchosen`

When a person approves on the consent screen or the device approval page, the server MUST NOT read the types under a row for all data or content that the post does not set to choose types.

**Reason:** A page without a script posts every control, so the types under a row that was not set to choose them are posted too and mean nothing, even one that names a type deleted since the page was drawn. A request that names both all data and content has two such lists, and choosing types on one row says nothing about the other.

**Tests:** `compliance/approval-screens.test.ts › issues a token for all data and none of the type controls when types were not chosen`, `› counts each list of types only under its own row, on both pages`.

### `keys-and-oauth/approval-types-beyond`

If an approval posted from the consent screen, or from the device approval page for a device code the browser session confirmed on the check page, carries the `held` value the server sets for the access the app's standing consent holds when the approval commits, and names, among the types under a row that the post sets to choose types, a type the page did not offer under that row or a level above the highest the request names for that row's scope, then the server MUST answer `400`.

**Reason:** A form can only narrow the request: the write of a type is not covered by a request for `*:read` or `content:read`, and a `system`, `marfa` or `app` type or a permission is not a type the person was offered. The post is refused whole, as `keys-and-oauth/approval-beyond-shown` refuses one.

**Tests:** `compliance/approval-screens.test.ts › refuses a type the request does not reach, and grants nothing, on the consent screen`, `› refuses a type the request does not reach, and grants nothing, on the device approval page`, `› refuses a type that content read only does not reach, and grants nothing, on the consent screen`, `› counts each list of types only under its own row, on both pages`.

### `keys-and-oauth/approval-types-beyond-nothing`

If the server answers `400` to an approval as `keys-and-oauth/approval-types-beyond` states, then the server MUST grant nothing.

**Tests:** `compliance/approval-screens.test.ts › refuses a type the request does not reach, and grants nothing, on the consent screen`, `› refuses a type the request does not reach, and grants nothing, on the device approval page`, `› refuses a type that content read only does not reach, and grants nothing, on the consent screen`.

### `keys-and-oauth/approval-types-keep`

While an app holds scopes for item types and a request names all data or content, when a person approves on the consent screen or the device approval page, the server MUST keep the scopes the app holds for those types, whether the person kept that scope or chose types.

**Reason:** `keys-and-oauth/approval-never-lowers` holds when all data or content is the ask. A type the app holds in full is shown as held and offered no control, and one it holds in part is offered no level below the one it holds.

**Tests:** `compliance/approval-screens.test.ts › keeps the types an app holds when it asks again for all data, and shows them as held`, `› keeps the types an app holds on the device approval page when it asks again for all data`.

### `keys-and-oauth/approval-same-label`

When the consent screen or the device approval page shows an item type under a label that a row on the page for a different item type, or a row the page names itself, such as Profile or Links between items, also carries, the server MUST show the identifier of the type under its label.

**Reason:** An instance can register a type labeled like a shipped one, such as `core.task` and `aic.ticket.task` both labeled "Task", or like one of the page's own rows. Rows that read alike give the person nothing to choose between.

**Tests:** `compliance/approval-screens.test.ts › shows each of them with its identifier, and a type with a label of its own without one, on both pages`, `› gives a type the identifier when a page's own row shares its label, and that row none`.

### `keys-and-oauth/approval-same-label-described`

When the consent screen or the device approval page shows the identifier of an item type under the label of the type's control, the server MUST name that line as the control's description.

**Reason:** The label is the control's name, so a screen reader reads two such controls alike unless their description tells them apart.

**Tests:** `compliance/approval-screens.test.ts › describes the control of each of them by its identifier, and keeps the label as its name`.

### `keys-and-oauth/approval-own-label`

When the consent screen or the device approval page shows an item type under a label that no row on the page for a different item type, and no row the page names itself, carries, the server MUST NOT show the identifier of that type under its label.

**Reason:** A label that is its own needs no identifier, so the page stays as short as it was. One type can have two rows, such as a row of its own beside the list of types chosen in place of all data or content, or a row for what the app holds beside one for what it is asked, and two rows of one type are not a clash.

**Tests:** `compliance/approval-screens.test.ts › shows each of them with its identifier, and a type with a label of its own without one, on both pages`, `› shows no identifier where only one type of a label is on the page, though the instance has two`, `› shows no identifier under either row, because both are the same type`.

### `keys-and-oauth/approval-page-row-no-identifier`

When the consent screen or the device approval page shows a row it names itself, such as Profile or Links between items, the server MUST NOT show an item type's identifier under that row's title, though an item type has the same label.

**Reason:** The title of such a row is the name of what it is, and the identifier is how the types beside it are told apart from it.

**Tests:** `compliance/approval-screens.test.ts › gives a type the identifier when a page's own row shares its label, and that row none`.

### `keys-and-oauth/access-words`

The server MUST name the levels of access on the consent screen and the device approval page as "Read and Edit", "Read Only" and "No Access", and each permission by the title in `GLOSSARY.md`, "Access words".

**Reason:** Access reads the same wherever a person meets it: on these pages and in the CLI's output (`cli/access-words-cli`). The words are kept in `GLOSSARY.md`, one description of access in the server builds every page that shows it, and `ci/access-words.test.ts` holds the glossary's tables to the server's words and the CLI's, which no fixture here can reach.

**Tests:** `compliance/approval-screens.test.ts › offers a type asked at both levels as one control on both pages`, `› describes each permission in the same words on both pages`, `› says on the row and in the summary of the request that blobs.manage reads every file, on both pages`.

## A client's registration

### `keys-and-oauth/catch-up-signed-in`

When a signed-in person's authorization request names a scope the instance publishes to every client and the client is not registered for, the server MUST add that scope to the client's registration.

**Reason:** A client registered before the instance published a scope is not refused a scope it was never told it lacked.

**Tests:** `compliance/signed-in-apps.test.ts › is caught up to a published scope once a person is signed in, and the grant carries it`, `› keeps the published scope it was caught up to, so a request naming none carries it`.

### `keys-and-oauth/beyond-registration-offered`

When a signed-in person's authorization request names a scope the instance can grant and the client is not registered for, the server MUST offer that scope on the consent screen and grant it when the person accepts it.

**Reason:** An app that signs in again for a type the owner made after it registered, or for another app's data, asks for something its registration could not name, and the person's approval is what lets it in.

**Tests:** `compliance/signed-in-apps.test.ts › is offered the type on the consent screen, and is registered for it only once the person approves it`.

### `keys-and-oauth/beyond-registration-approved`

When a signed-in person approves on the consent screen a scope the client is not registered for, the server MUST add that scope to the client's registration.

**Reason:** The registration is what a request naming no scope asks for, so what a person approves reaches the client's later requests.

**Tests:** `compliance/signed-in-apps.test.ts › is offered the type on the consent screen, and is registered for it only once the person approves it`.

### `keys-and-oauth/beyond-registration-unchanged`

When a signed-in person's authorization request names a scope the client is not registered for and the instance does not publish to every client, the server MUST NOT add that scope to the client's registration before the person approves it.

**Reason:** Anybody can make the request's link, so only the person's approval widens what the client's later requests ask for.

**Tests:** `compliance/signed-in-apps.test.ts › is offered the type on the consent screen, and is registered for it only once the person approves it`.

### `keys-and-oauth/catch-up-nobody`

When an authorization request from nobody signed in names a scope the client is not registered for, the server MUST send the browser to `/auth/sign-in` with the request, every scope it named included, as `return_to`.

**Reason:** The request runs again once the person signs in, and is caught up then.

**Tests:** `compliance/signed-in-apps.test.ts › is registered at the scope it asked for, which an authorize from nobody signed in leaves as it was`.

### `keys-and-oauth/catch-up-nobody-unchanged`

When an authorization request from nobody signed in names a scope the client is not registered for, the server MUST leave the client's registration as it was.

**Reason:** Without the person, anybody holding a client's public id and a registered callback could widen what that client's next consent screen offers.

**Tests:** `compliance/signed-in-apps.test.ts › is registered at the scope it asked for, which an authorize from nobody signed in leaves as it was`.

### `keys-and-oauth/catch-up-prompt-none`

When an authorization request naming `prompt=none` from nobody signed in names a scope the client is not registered for, the server MUST leave the registration as it was.

**Tests:** `compliance/signed-in-apps.test.ts › is answered login_required under prompt=none from nobody signed in, and is not caught up`.

## The code exchange

### `keys-and-oauth/code-exchange`

When an app exchanges a code at `POST /oauth/token` with the verifier that matches its challenge, while the grant the code was issued under stands, the server MUST answer `200` with a bearer `access_token`.

**Tests:** `compliance/oauth-authorize.test.ts › exchanges a code once, and refuses it again with invalid_grant`, `› sends the code to the private-use redirect URI the app registered, which the app exchanges there`.

### `keys-and-oauth/code-grant-revoked`

If an app exchanges a code after the grant it was issued under was revoked, then the server MUST answer `400 invalid_grant`.

**Reason:** With `offline_access` a code yields a refresh token that rotates without end, so a code that outlived its grant would turn a revocation back into a standing grant.

**Tests:** `compliance/auth-grants.test.ts › is refused invalid_grant when exchanged after the grant was revoked`.

### `keys-and-oauth/code-once`

If an app exchanges a code a second time, then the server MUST answer `400 invalid_grant`.

**Tests:** `compliance/oauth-authorize.test.ts › exchanges a code once, and refuses it again with invalid_grant`.

### `keys-and-oauth/code-verifier`

If an app exchanges a code with a verifier that does not match its challenge, then the server MUST answer `400 invalid_grant`.

**Reason:** RFC 7636 asks for `invalid_grant`, and a `401` is the answer RFC 6749 keeps for a client that failed to authenticate.

**Tests:** `compliance/oauth-authorize.test.ts › refuses a code verifier that does not match the challenge 400 invalid_grant, and issues no token`.

### `keys-and-oauth/code-verifier-missing`

If an app exchanges a code issued with a challenge and sends no verifier, then the server MUST answer `400 invalid_request`.

**Tests:** `compliance/oauth-authorize.test.ts › refuses a code issued with a challenge and exchanged with no verifier 400 invalid_request`.

### `keys-and-oauth/code-needs-browser`

If an app exchanges a code after the browser session that approved it has ended, then the server MUST answer `400 invalid_request`.

**Reason:** A code is the browser's own step in an approval, and a browser that has ended cannot finish one.

**Tests:** `compliance/browser-sessions.test.ts › refuses an authorization code once the browser that approved it has ended, and accepts one whose browser lives`.

### `keys-and-oauth/token-no-client`

If a request to `POST /oauth/token` carries no proof of the client, then the server MUST answer `400 invalid_request`.

**Tests:** `compliance/oauth.test.ts › refuses a token request with no proof of the client`.

### `keys-and-oauth/token-unsupported-grant`

If a request to `POST /oauth/token` names a grant type the server does not serve, then the server MUST answer `400 unsupported_grant_type`.

**Tests:** `compliance/oauth.test.ts › refuses a grant type it does not support`.

### `keys-and-oauth/token-client-grant`

If a request to `POST /oauth/token` names a grant type the client's registration does not allow, where a registration naming `authorization_code` allows `refresh_token`, then the server MUST answer `400 unauthorized_client`.

**Tests:** `compliance/oauth-authorize.test.ts › answers a token request for a grant the app is not registered for 400 unauthorized_client`.

### `keys-and-oauth/client-credential-refused`

If a request to `POST /oauth/token`, `POST /oauth/device-authorization` or `POST /oauth/revoke` carries an `Authorization` header, or a `client_secret`, `client_assertion` or `client_assertion_type` field, empty or not, then the server MUST answer `401 invalid_client`, whatever else the request holds or lacks.

**Reason:** Every client is public and proves itself with its code verifier or its device code, so a credential of the client's own is one no registered client holds, and each door refuses it the same way.

**Tests:** `compliance/oauth-client-auth-methods.test.ts › refuses a client that presents a credential of its own 401 invalid_client, at the device code, token and revocation doors`, `› refuses a client credential before it judges what the request lacks, at the device code, token and revocation doors`.

## Refresh tokens

### `keys-and-oauth/refresh-offline`

When the server issues tokens to a client whose `grant_types` name `refresh_token` or `authorization_code`, for an authorization that asked for `offline_access`, the server MUST issue a refresh token beside the access token.

**Reason:** `grant_types` names the grants a client uses at the token endpoint (RFC 7591), so a client may exchange a refresh token only where it names `refresh_token`, or names `authorization_code` and refreshes what that grant issues.

**Tests:** `compliance/oauth-tokens.test.ts › are issued only to an authorization that asked for offline_access`, `compliance/device-offline-access.test.ts › answers offline_access a refresh token, which exchanges, for a client registered for the refresh grant`, `› answers offline_access a refresh token, which exchanges, for a client registered for the code grant and not the refresh grant`.

### `keys-and-oauth/refresh-online-none`

When the server issues tokens for an authorization that did not ask for `offline_access`, the server MUST NOT issue a refresh token.

**Tests:** `compliance/oauth-tokens.test.ts › are issued only to an authorization that asked for offline_access`.

### `keys-and-oauth/refresh-rotates`

When an app exchanges a live refresh token that `mcp/settings-step-up-refresh` does not refuse, the server MUST answer `200` with a new refresh token and an access token for the same scopes.

**Tests:** `compliance/oauth-tokens.test.ts › rotate: a refresh answers a new refresh token and an access token that works`.

### `keys-and-oauth/refresh-replay`

If an app exchanges a refresh token that an earlier refresh already rotated, then the server MUST answer `400 invalid_grant`.

**Tests:** `compliance/oauth-tokens.test.ts › refuse a replayed refresh token invalid_grant, and end every token of its chain`.

### `keys-and-oauth/refresh-replay-chain`

When the server refuses a replayed refresh token, the server MUST end every access token and refresh token issued in that token's chain.

**Reason:** A replay means two parties hold one chain, and the server cannot tell which of them is the app.

**Tests:** `compliance/oauth-tokens.test.ts › refuse a replayed refresh token invalid_grant, and end every token of its chain`.

### `keys-and-oauth/refresh-unknown`

If an app exchanges a refresh token the server never issued, then the server MUST answer `400 invalid_grant`.

**Reason:** A terminal refusal stops a client that would retry a server error without end.

**Tests:** `compliance/oauth-tokens.test.ts › refuse a refresh token the server never issued invalid_grant`.

## The resource parameter

An app names as `resource` (RFC 8707) the server it will call: this server's origin, or one of its MCP endpoints, the origin followed by exactly `/mcp` or `/mcp/admin`.

### `keys-and-oauth/resource-this-server`

When a token request names this server's origin as `resource`, with or without a trailing slash, the server MUST issue an access token this server accepts.

**Tests:** `compliance/oauth-tokens.test.ts › is accepted when it names this server, and the token works here`.

### `keys-and-oauth/resource-case`

When a token request names this server's origin or one of its MCP endpoints with the scheme or host in other letter case, the server MUST issue an access token this server accepts.

**Reason:** RFC 3986 section 6.2.2.1: a URI's scheme and host compare without case, while its path compares exactly, so `/MCP` names no MCP endpoint.

**Tests:** `compliance/oauth-tokens.test.ts › is accepted when the scheme and host are in capitals`.

### `keys-and-oauth/resource-mcp`

When an authorization request and the token request that redeems its code each name one of this server's MCP endpoints as `resource`, the server MUST issue an access token this server accepts.

**Tests:** `compliance/oauth-tokens.test.ts › is accepted at authorization and at the token request when it names an MCP endpoint, and the token works here`.

### `keys-and-oauth/resource-other-server`

If a token request names as `resource` anything other than this server's origin or one of its MCP endpoints, such as another server, `/mcp/`, `/MCP` or `/mcp/other`, then the server MUST answer `400 invalid_target`.

**Tests:** `compliance/oauth-tokens.test.ts › is refused invalid_target when it names another server`.

### `keys-and-oauth/resource-one-audience`

When the server issues an access token, the server MUST accept that token at its API and at each MCP endpoint it serves, whichever of its resources the token request named as `resource`.

**Reason:** The API and the MCP endpoints are addresses of one protected resource, and an MCP endpoint calls the API with the token it was sent.

**Tests:** `compliance/oauth-tokens.test.ts › accepts a token at the API and at /mcp, whichever of the server's resources it was issued for`.

### `keys-and-oauth/access-token-lifetime`

When the server issues an access token, the server MUST answer `expires_in` of 3600.

**Reason:** An app refreshes, or asks again, within the hour, so a token that leaks is good for an hour at most.

**Tests:** `compliance/sign-in-door-limits.test.ts › issues an access token that lasts an hour`.

### `keys-and-oauth/resource-one-value`

If a token request names `resource` more than once, then the server MUST answer `400 invalid_target`.

**Reason:** Every token the server issues is accepted at all of its resources (`keys-and-oauth/resource-one-audience`), so a second value would ask for nothing the first does not give.

**Tests:** `compliance/oauth-tokens.test.ts › is refused invalid_target when a token request names more than one`.

### `keys-and-oauth/resource-authorize-refused`

Where the redirect URI is on the loopback or in a private-use scheme, or the signed-in person's standing consent to the app covers it, if an authorization request names as `resource` anything other than this server's origin or one of its MCP endpoints, with a redirect URI the client registered or its client ID metadata document lists, then the server MUST send the browser to that redirect URI with `error=invalid_target`, the request's `state` and no code.

**Tests:** `compliance/oauth-tokens.test.ts › is refused at authorization to the redirect URI the app registered, with the request's state`.

### `keys-and-oauth/resource-authorize-unregistered`

If an authorization request names as `resource` anything other than this server's origin or one of its MCP endpoints, with a redirect URI the client neither registered nor lists in its client ID metadata document, then the server MUST answer `400 invalid_target` without a redirect.

**Reason:** RFC 6749 section 4.1.2.1: a redirect URI the client did not register is never sent an answer.

**Tests:** `compliance/oauth-tokens.test.ts › is refused at authorization 400 invalid_target when the redirect URI is not one the app registered`.

## The MCP endpoints' challenges

### `keys-and-oauth/mcp-challenge-credential`

If a request to an MCP endpoint the server serves carries no credential the server accepts, then the server MUST answer `401 unauthorized` with `WWW-Authenticate: Bearer resource_metadata="<url>"`, naming the URL of that endpoint's protected resource metadata.

**Reason:** RFC 9728 section 5.1: the challenge is how an MCP client finds where to sign in.

**Tests:** `compliance/mcp.test.ts › answers a request without a credential with 401 and a Bearer challenge naming the endpoint's resource metadata`.

### `keys-and-oauth/mcp-challenge-scope`

If a tool call to an MCP endpoint the server serves carries an app's access token, and the API refuses the call before the call changes anything for a scope the token lacks and an app can be granted, then the server MUST answer `403` with a `WWW-Authenticate` Bearer challenge holding `error="insufficient_scope"`, that scope as `scope` (the refusal's `details.required_scope` where it names one, else the scope of the type, edge type or extension namespace its `details.grant` names) and the endpoint's `resource_metadata`.

**Reason:** RFC 6750 section 3.1: the challenge names what to ask for, so an MCP client can ask the person for more without starting over. A call that already changed something is answered with the tool's error instead (`keys-and-oauth/mcp-challenge-after-write`). An API key is not issued through sign-in, so it has no sign-in to step up, and a refusal to one stays the tool's error.

**Tests:** `compliance/oauth-tokens.test.ts › challenges a tool call the token lacks a scope for with 403 insufficient_scope, naming the scope and the endpoint's metadata`, `compliance/oauth-tokens.test.ts › asks an app holding metadata.types:write alone for the namespace wildcard covering the new name, and registers it for an app holding both`, `compliance/mcp-scripted.test.ts › challenges an app's repeated save that wrote nothing when its attach lacks a scope, and answers the tool's error when the save wrote`, `compliance/app-data.test.ts › deletes it with marfa_app_data and marfa_end_sign_in for a sign-in with app.*:write, and asks one without app.* for the scope it lacks`.

### `keys-and-oauth/mcp-challenge-after-write`

If a tool call to an MCP endpoint the server serves carries an app's access token, and the API refuses a part of the call for a scope the token lacks after the call changed something, then the server MUST answer with the tool's error and no `insufficient_scope` challenge.

**Reason:** calling the tool again once the person grants the scope would repeat the change the call already made.

**Tests:** `compliance/mcp-scripted.test.ts › challenges an app's repeated save that wrote nothing when its attach lacks a scope, and answers the tool's error when the save wrote`.

### `keys-and-oauth/mcp-challenge-app-vendor`

If a tool call to an MCP endpoint the server serves registers a new type `app.<vendor>.<name>` for a token that lacks a scope to write it, where the token's app holds the vendor or no one holds it, then the server MUST name `app.<vendor>.*:write` in the challenge's `scope`.

**Reason:** An app is asked for its own vendor's namespace, which can be granted before anything is registered there, and never for every vendor's types.

**Tests:** `compliance/oauth-tokens.test.ts › asks for the vendor's own namespace for a new type under it, whether or not one is registered there, and registers it once approved`.

### `keys-and-oauth/mcp-challenge-vendor-held`

If a tool call to an MCP endpoint the server serves registers a new type `app.<vendor>.<name>` where the owner or an app other than the token's holds the vendor, then the server MUST answer with the tool's error and no `insufficient_scope` challenge, whatever scopes the token holds.

**Reason:** no scope lets an app register under a vendor another holds (`types/app-vendor-claimed-refused`); only the owner gives a vendor to an app, so asking the person for a scope would not let the call succeed.

**Tests:** `compliance/oauth-tokens.test.ts › answers a name under a vendor held for the owner with the tool's error, not a challenge, whatever the scope`.

### `keys-and-oauth/mcp-challenge-unregistered`

If a tool call to an MCP endpoint the server serves carries an app's access token, and the API refuses the call for a scope no app can be granted, such as the scope of a type or edge type nothing registered, then the server MUST answer with the tool's error and no `insufficient_scope` challenge.

**Reason:** the API asks for the grant before it looks the name up, so a misspelled type would otherwise ask the person to approve access to a name no write can use, and the call would fail again once they did.

**Tests:** `compliance/oauth-tokens.test.ts › answers a tool call naming a type nothing registered with the tool's error, not a challenge`, `compliance/oauth-tokens.test.ts › answers a name in a namespace nothing grants with the tool's error, not a challenge`.

## Revocation

### `keys-and-oauth/revoke-answer-ok`

When `POST /oauth/revoke` names a token the server holds, the server MUST answer `200`.

**Tests:** `compliance/oauth-tokens.test.ts › of an access token ends it at once`, `› of a refresh token ends the app's grant: its tokens, its listing and the person's consent`, `› of another app's refresh token, an unknown one or a malformed one answers 200 and changes nothing`.

### `keys-and-oauth/revoke-access-token`

When an app revokes an access token at `POST /oauth/revoke`, the server MUST refuse that token `401 unauthorized` from then on.

**Tests:** `compliance/oauth-tokens.test.ts › of an access token ends it at once`.

### `keys-and-oauth/revoke-access-token-keeps-grant`

When an app revokes an access token at `POST /oauth/revoke`, the server MUST keep the grant, its other access tokens, its refresh chains and its webhook subscriptions.

**Reason:** An app that cannot keep its tokens revokes only an access token, because another sign-in may share the client, and the revocation of a refresh token ends the grant for every sign-in (`keys-and-oauth/revoke-refresh-token`).

**Tests:** `compliance/app-widening.test.ts › keeps the grant, its other access tokens, its refresh chains and its subscriptions`.

### `keys-and-oauth/revoke-refresh-token`

When an app revokes at `POST /oauth/revoke` its newest refresh token, one no refresh has rotated, while that token's chain has not ended and the token has not expired, the server MUST end the app's grant: its tokens, its entry in `GET /grants` and the person's consent.

**Reason:** RFC 7009 is the one way an app says "disconnect me", and an app that used it was still connected while the grant's records stood.

**Tests:** `compliance/oauth-tokens.test.ts › of a refresh token ends the app's grant: its tokens, its listing and the person's consent`, `› of the newest refresh token after a rotation ends the app's grant`.

### `keys-and-oauth/revoke-rotated-refresh-token`

When an app revokes at `POST /oauth/revoke` a refresh token the server issued to that app, whether or not a refresh rotated it, while that token's chain has not ended and the token has not expired, the server MUST end the app's grant: its tokens, its newest refresh token, its entry in `GET /grants` and the person's consent.

**Reason:** An app signs out with the refresh token it last stored, which need not be the newest one its chain holds.

**Tests:** `compliance/oauth-tokens.test.ts › of a refresh token a refresh already rotated ends the app's grant and its newest refresh token`, `› of the newest refresh token after a rotation ends the app's grant`, `› of another app's refresh token, an unknown one or a malformed one answers 200 and changes nothing`.

### `keys-and-oauth/revoke-ended-or-expired`

When an app revokes at `POST /oauth/revoke` a refresh token whose chain has ended, or one past its own expiry, the server MUST leave the app's grant, its other tokens and its entry in `GET /grants` as they stand.

**Reason:** A grant keeps its ID when the person approves the app again and can hold several chains, so a token that may belong to a finished chain must not end a chain that lives.

**Tests:** `compliance/oauth-tokens.test.ts › of a refresh token from before the person revoked the grant and approved the app again leaves the new approval`, `› of a refresh token whose chain a replay ended leaves the grant and its other sign-ins`, `› of a refresh token past its own expiry leaves the grant and its live sign-in`.

### `keys-and-oauth/revoke-unknown-token`

When a revocation names a token the server does not hold, never issued, already revoked or already gone, the server MUST answer `200` as RFC 7009 has it, whatever `token_type_hint` says.

**Tests:** `compliance/oauth.test.ts › answers 200 to revoking a token it does not hold, and 400 to a revocation naming no token`, `compliance/oauth-tokens.test.ts › of an access token ends it at once`, `› of another app's refresh token, an unknown one or a malformed one answers 200 and changes nothing`.

### `keys-and-oauth/revoke-other-client-token`

When an app revokes at `POST /oauth/revoke` a refresh token the server issued to another client, the server MUST leave that token and its grant unchanged.

**Tests:** `compliance/oauth-tokens.test.ts › of another app's refresh token, an unknown one or a malformed one answers 200 and changes nothing`.

### `keys-and-oauth/revoke-unknown-client`

If `POST /oauth/revoke` names a token and a `client_id` the server does not hold, then the server MUST answer `401 invalid_client`.

**Reason:** A public client learns that a server it signed in to no longer knows it, as after a reset, restore or replacement, before it sends a person to an authorization page that cannot return to it. A client the server holds, naming a value that is no token, is answered `200` (`keys-and-oauth/revoke-unknown-token`), so the two answers tell the cases apart without ending anything.

**Tests:** `compliance/app-widening.test.ts › is answered 401 invalid_client at a revocation, which ends and changes nothing`.

### `keys-and-oauth/revoke-unknown-client-keeps`

If `POST /oauth/revoke` names a token and a `client_id` the server does not hold, then the server MUST leave every token, grant and consent as they stand.

**Tests:** `compliance/app-widening.test.ts › is answered 401 invalid_client at a revocation, which ends and changes nothing`.

### `keys-and-oauth/revoke-no-token`

If a revocation names no token, then the server MUST answer `400 invalid_request`.

**Tests:** `compliance/oauth.test.ts › answers 200 to revoking a token it does not hold, and 400 to a revocation naming no token`.

## Grants

`grants.manage` lists and revokes the apps a person approved.

### `keys-and-oauth/grants-list`

When a caller holding `grants.manage` sends `GET /grants`, the server MUST answer every app the person approved, each with its `id`, `kind`, `client_id`, `scopes`, `status` and `granted_at`, in one page whose `next_cursor` is `null`.

**Tests:** `compliance/auth-grants.test.ts › lists each app the person approved, with its client, scopes and status, in one page`.

### `keys-and-oauth/app-vendors-list`

When the owner's browser session, or a caller holding `grants.manage`, sends `GET /app-vendors`, the server MUST answer each vendor an app or the owner holds, with its `vendor`, the `client_id` of the client it was last given to or `null` while the owner holds it, the `software_id` it is bound to or `null` where it is bound to none, and `claimed_at`, in one page whose `next_cursor` is `null`.

**Tests:** `compliance/app-vendors.test.ts › gives the vendor to the app that registered the first type under it`, `› moves the vendor to the app named, which then reaches its items in place of the app that held it`, `› holds a vendor two apps made types under for the owner, refuses it to either app, and gives it to the app the owner names`, `› lists and moves vendors for the owner's browser session`, `› shares the vendor with a second client of the same software_id once the owner approves it, which then reads its items and replaces its types`.

### `keys-and-oauth/app-vendor-move`

When the owner's browser session, or the local command or a key the owner made holding `grants.manage`, sends `PUT /app-vendors/{vendor}` with the `client_id` of an app registered on the instance, the server MUST give the vendor to that app in place of whoever held it, and answer `200` with the vendor as it now reads.

**Reason:** an app that registers no `software_id` gets a new identity each time it registers, and the owner moves its vendor to it so the app keeps reaching what it kept. The vendor is bound to the named client as `types/app-vendor-identity` says. A browser session holds no permission of its own, so it acts here as the owner.

**Tests:** `compliance/app-vendors.test.ts › moves the vendor to the app named, which then reaches its items in place of the app that held it`, `› lists and moves vendors for the owner's browser session`, `› moves a vendor for a browser session only once it signed in within fifteen minutes, and for a key holding grants.manage whatever the time`.

### `keys-and-oauth/app-vendor-move-recent`

If the owner's browser session that signed in more than fifteen minutes ago sends `PUT /app-vendors/{vendor}`, then the server MUST answer the refusal `authentication/recent-refusal` states and leave the vendor with whoever holds it.

**Reason:** giving a vendor to an app hands it what another app keeps for itself, so a browser session does it only as the owner approving an app does (`keys-and-oauth/consent-recent-needed`). A key or the local command holding `grants.manage` was given that power on purpose, and moves a vendor at any time.

**Tests:** `compliance/app-vendors.test.ts › moves a vendor for a browser session only once it signed in within fifteen minutes, and for a key holding grants.manage whatever the time`.

### `keys-and-oauth/app-vendor-move-takes`

When `PUT /app-vendors/{vendor}` binds a vendor to another identity than it had, the server MUST take the vendor from every client that held it other than the one named.

**Tests:** `compliance/app-vendors.test.ts › takes the vendor from every client of the app it moves from, and leaves the other clients of the app it already holds`, `› moves the vendor to the app named, which then reaches its items in place of the app that held it`.

### `keys-and-oauth/app-vendor-move-same-app`

When `PUT /app-vendors/{vendor}` names a client that registered the `software_id` the vendor is already bound to, the server MUST leave the vendor with the other clients that held it.

**Tests:** `compliance/app-vendors.test.ts › takes the vendor from every client of the app it moves from, and leaves the other clients of the app it already holds`.

### `keys-and-oauth/app-vendor-move-permission`

If a credential without `grants.manage` sends `GET /app-vendors` or `PUT /app-vendors/{vendor}`, then the server MUST answer `403 forbidden` with `details.required_scope` `grants.manage`.

**Tests:** `compliance/app-vendors.test.ts › refuses a credential without grants.manage with 403 forbidden naming it`.

### `keys-and-oauth/app-vendor-move-owner-only`

If an app's sign-in or a key an app made sends `PUT /app-vendors/{vendor}`, then the server MUST answer `403 forbidden` and leave the vendor with whoever holds it, whatever permissions the credential holds.

**Reason:** giving a vendor to an app hands it what another app keeps for itself, which only the owner may approve.

**Tests:** `compliance/app-vendors.test.ts › refuses to give a vendor to an app's sign-in or a key an app made, whatever it holds`, `› treats an owner's key minted through an app as the app's: refused a vendor move, and kept from other apps' data the app's grant no longer names`.

### `keys-and-oauth/app-vendor-move-unknown-maker`

If a key of unknown maker (`keys-and-oauth/unknown-maker`) sends `PUT /app-vendors/{vendor}`, then the server MUST answer `403 forbidden` and leave the vendor with whoever holds it, whatever permissions the key holds.

**Reason:** no record says the key is the owner's, and only the owner gives a vendor to an app. A new key the owner mints moves vendors.

**Tests:** `compliance/upgrade-unknown-maker.test.ts › is refused a vendor move whatever permissions it holds, and the vendor stays with its holder`.

### `keys-and-oauth/app-vendor-move-unknown-client`

If `PUT /app-vendors/{vendor}` names a `client_id` no app registered on the instance, then the server MUST answer `404 not_found` and leave the vendor with the app that holds it.

**Tests:** `compliance/app-vendors.test.ts › refuses a client no app registered with 404 not_found, a name that is no vendor and a missing client_id with 400`.

### `keys-and-oauth/app-vendor-move-refused`

If `PUT /app-vendors/{vendor}` names a vendor that is not an `app.<vendor>` namespace, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/app-vendors.test.ts › refuses a client no app registered with 404 not_found, a name that is no vendor and a missing client_id with 400`.

### `keys-and-oauth/grants-page-fields`

When `GET /grants` lists a grant, the server MUST give it `client_name`, the name the app registered or `null`, and `origins`, the origin of each redirect URI a web client registered, empty for a native client.

**Tests:** `compliance/web-page-origin.test.ts › names the page's origin on the consent screen and in the grants listing`, `› reads the origin as scheme, host and port, whatever path, port or trailing slash the redirect URI carries`, `› allows no origin for a native app's redirect URI`.

### `keys-and-oauth/grants-kind`

When `GET /grants` lists a grant, the server MUST report `kind` as `cli` for a client registered with the `software_id` `so.marfa.cli`, otherwise `web` for a client with approved web origins, otherwise `app`.

**Reason:** The `marfa` command line registers that `software_id` (RFC 7591 section 2). Its grant and its name do not tell it from another program that signs in with the device grant, so a client with another `software_id`, or none, is an app, device grant or not. Any client can send any `software_id`, so the kind labels the app for the owner and decides no access. This classifies the registered app without changing its stored connection kind or its owner's sign-in category.

**Tests:** `compliance/auth-grants.test.ts › classifies registered native, web, command line and other device apps`.

### `keys-and-oauth/grant-narrow-permission`

When a credential holding `grants.manage` sends `PATCH /grants/{id}` naming a live grant of another app with `scopes` that `keys-and-oauth/grant-narrow-ceiling` admits, the server MUST narrow the grant to those scopes.

**Tests:** `compliance/owner-tasks.test.ts › lets an app holding grants.manage narrow another app's grant`.

### `keys-and-oauth/grant-narrow-ceiling`

When the owner sends `PATCH /grants/{id}` with `scopes` and `expected_scopes`, the server MUST refuse `403 forbidden` if the resulting type, link, metadata, profile or permission scope set exceeds the live grant's effective access.

**Reason:** Removing an overriding entry can widen a wildcard, so the comparison is of effective access rather than literal membership.

**Tests:** `compliance/auth-grants.test.ts › narrows access, ends overbroad tokens, refuses widening and stale choices, and asks before restoring access`, `› revokes the keys an app made that hold more than its narrowed access, a key's descendant included, and keeps the rest`.

### `keys-and-oauth/grant-narrow-stale`

If `expected_scopes` at `PATCH /grants/{id}` differs from the live consent or projected grant's scopes when the update commits, then the server MUST refuse `409 conflict` without changing access.

**Tests:** `compliance/auth-grants.test.ts › narrows access, ends overbroad tokens, refuses widening and stale choices, and asks before restoring access`, `› revokes the keys an app made that hold more than its narrowed access, a key's descendant included, and keeps the rest`.

### `keys-and-oauth/grant-narrow-commit`

If the server cannot write the audit entry of a narrowing of a live grant by `PATCH /grants/{id}`, then the server MUST answer `500` and leave the grant's scopes, its tokens, its pending codes and the keys the app minted as they were.

**Tests:** `compliance/auth-grants.test.ts › rolls back narrowed access, tokens and keys when its audit cannot be written`.

### `keys-and-oauth/grant-narrow-tokens`

When `PATCH /grants/{id}` reduces a grant, the server MUST end access tokens and refresh chains whose scopes exceed the resulting grant, along with outstanding authorization and device codes.

**Reason:** Covered token chains remain usable; a chain that ends must authorize again at the remaining access, and increasing it requires fresh approval.

**Tests:** `compliance/auth-grants.test.ts › preserves covered token chains and withdraws overbroad chains and pending codes`, `compliance/auth-grants.test.ts › narrows access, ends overbroad tokens, refuses widening and stale choices, and asks before restoring access`.

### `keys-and-oauth/grant-narrow-keys`

When `PATCH /grants/{id}` reduces a grant, the server MUST revoke in the same write every live key whose `oauth_client_id` names the app and whose permissions or type, link, metadata or profile access reach beyond what the resulting scopes grant, each judged with the app's own vendors and the reduced grant applied as `keys-and-oauth/app-reaches-own-vendor`, `keys-and-oauth/app-key-own-vendor` and `keys-and-oauth/app-key-other-app-data` state.

**Reason:** A key an app made holds no more than the app's access when it was made, so the owner who reduces that access takes it from the app's keys as from its tokens (`keys-and-oauth/grant-narrow-tokens`). A key is judged by what it reaches, as a token's scopes are, and a key whose reach of other apps' data the reduction already takes away is not beyond it.

**Tests:** `compliance/auth-grants.test.ts › revokes the keys an app made that hold more than its narrowed access, a key's descendant included, and keeps the rest`, `› judges an app's keys by the access each reaches, as its tokens are judged`, `compliance/app-vendors.test.ts › keeps a key an app made, narrowed to what the app's narrowed grant reaches, when the owner narrows the grant`.

### `keys-and-oauth/grant-narrow-keeps-keys`

When `PATCH /grants/{id}` reduces a grant, the server MUST leave working every key the app minted, and every key those keys minted, whose access the resulting scopes cover, whether or not the key that minted it was revoked.

**Reason:** Such a key holds nothing the owner took away. A key minted by a key is judged by its own access, as `keys-and-oauth/grant-revoke-keys` takes a descendant by the app rather than by its maker.

**Tests:** `compliance/auth-grants.test.ts › revokes the keys an app made that hold more than its narrowed access, a key's descendant included, and keeps the rest`, `› judges an app's keys by the access each reaches, as its tokens are judged`, `› revokes no key when the narrowing names the scopes the grant holds`.

### `keys-and-oauth/grant-narrow-owner-key`

When `PATCH /grants/{id}` reduces a grant, the server MUST leave working every key the app minted with `owner_key: true`, whatever it holds.

**Reason:** An owner's key is the owner's, not the app's, so taking access from the app takes none from it.

**Tests:** `compliance/owner-keys.test.ts › keeps an owner's key working when its app's grant is narrowed, and then revoked with its keys`.

### `keys-and-oauth/grant-narrow-keys-audit`

When `PATCH /grants/{id}` reduces a grant, the server MUST record `revoked_keys`, the number of keys `keys-and-oauth/grant-narrow-keys` revoked, in the `details` of the narrowing's `auth.grant.narrowed` audit entry.

**Tests:** `compliance/auth-grants.test.ts › revokes the keys an app made that hold more than its narrowed access, a key's descendant included, and keeps the rest`.

### `keys-and-oauth/grant-narrow-keys-revoked`

When `PATCH /grants/{id}` revokes a key under `keys-and-oauth/grant-narrow-keys`, the server MUST record a `key.revoke` audit entry with `resource_id` naming the key.

**Tests:** `compliance/auth-grants.test.ts › revokes the keys an app made that hold more than its narrowed access, a key's descendant included, and keeps the rest`.

### `keys-and-oauth/grant-narrow-answer`

When `PATCH /grants/{id}` succeeds, the server MUST answer `200` with the resulting `scopes` and `revoked_keys`, the number of keys `keys-and-oauth/grant-narrow-keys` revoked.

**Tests:** `compliance/auth-grants.test.ts › narrows access, ends overbroad tokens, refuses widening and stale choices, and asks before restoring access`, `› revokes the keys an app made that hold more than its narrowed access, a key's descendant included, and keeps the rest`, `› revokes no key when the narrowing names the scopes the grant holds`.

### `keys-and-oauth/grant-narrow-missing`

If `PATCH /grants/{id}` names no live app grant of the owner, then the server MUST answer `404 grant_not_found`.

**Tests:** `compliance/auth-grants.test.ts › refuses a narrowing to a credential without grants.manage, and reports an unknown grant`.

### `keys-and-oauth/grants-permission`

If a caller without `grants.manage` lists, narrows or revokes grants, then the server MUST answer `403 forbidden` with `details.required_scope` naming `grants.manage`.

**Reason:** A key is an app's own credential and a grant is another app's, so a credential trusted to rotate a key is not one that may revoke every other app.

**Tests:** `compliance/auth-grants.test.ts › refuses a caller without grants.manage 403, naming it, and a request with no credential 401`, `› refuses a caller without grants.manage 403 whatever query it sends, at both doors`, `compliance/owner-tasks.test.ts › refuses each owner task to a key that lacks its permission, naming the permission`, `compliance/auth-grants.test.ts › refuses a narrowing to a credential without grants.manage, and reports an unknown grant`.

### `keys-and-oauth/grants-no-credential`

If a request with no credential sends `GET /grants`, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/auth-grants.test.ts › refuses a caller without grants.manage 403, naming it, and a request with no credential 401`.

### `keys-and-oauth/grants-items-read`

While a credential does not hold `grants.manage`, the server MUST answer every operation that reads items, edges or events as it answers a credential whose type map does not reach `system.connection`, whatever the credential's type map grants.

**Reason:** A `system.connection` item is an app the owner approved, with its `client_id` and the scopes it holds, which is what `GET /grants` lists, so it is read with the permission that listing takes (`keys-and-oauth/grants-permission`).

**Tests:** `compliance/auth-grants.test.ts › shows a system.connection item at no door to a credential without grants.manage, though it reads every type`, `› shows an app's system.connection items only where it holds grants.manage, whatever data scope it holds`.

### `keys-and-oauth/grants-items-type-refused`

If a credential without `grants.manage` names `system.connection` as a type an item listing reads, then the server MUST answer `403 forbidden` with `details.required_scope` naming `grants.manage`.

**Reason:** A type map could not open the listing, so the refusal names the permission that does.

**Tests:** `compliance/auth-grants.test.ts › refuses a listing of system.connection to a credential without grants.manage, naming the permission`.

### `keys-and-oauth/grant-revoke-answer`

When a caller holding `grants.manage` revokes a grant at `DELETE /grants/{id}`, the server MUST answer `200` with `{"ok": true}`.

**Tests:** `compliance/auth-grants.test.ts › ends the app's tokens and the person's consent, and leaves the keys it minted working`, `compliance/oauth-refusals.test.ts › answers 404 grant_not_found for an id that is no app's grant, and revokes one that is`.

### `keys-and-oauth/grant-revoke-ends-grant`

When a grant is revoked at `DELETE /grants/{id}`, the server MUST end it: refuse the app's tokens `401 unauthorized`, stop listing the grant and show the consent screen to the app's next authorization request.

**Tests:** `compliance/auth-grants.test.ts › ends the app's tokens and the person's consent, and leaves the keys it minted working`.

### `keys-and-oauth/grant-revoke-keeps-keys`

When a grant is revoked without `revoke_keys`, the server MUST leave every key the app minted, and every key those keys minted, working.

**Reason:** Revoking a grant disconnects the app, and the caller of this operation has nobody to ask whether the keys it made should go too, so `revoke_keys` says so (`keys-and-oauth/grant-revoke-keys`).

**Tests:** `compliance/auth-grants.test.ts › ends the app's tokens and the person's consent, and leaves the keys it minted working`.

### `keys-and-oauth/refresh-revoke-keeps-keys`

When an app revokes its refresh token at `POST /oauth/revoke`, the server MUST leave every key the app minted, and every key those keys minted, working.

**Reason:** An app that disconnects itself says nothing about the keys it handed out, and those keys may serve someone else by now.

**Tests:** `compliance/auth-grants.test.ts › leaves the keys an app minted working when the app revokes its refresh token`.

### `keys-and-oauth/grant-retire-keeps-keys`

When the inactivity retirement retires a grant, the server MUST leave every key the app minted, and every key those keys minted, working.

**Reason:** The retirement measures the app's own use, and a key the app minted is used on its own account, so the app going quiet says nothing about the key.

**Tests:** `compliance/auth-grants.test.ts › leaves the keys an idle app minted working when the inactivity retirement retires its grant`.

### `keys-and-oauth/grant-revoke-keys`

When a grant is revoked with `revoke_keys` set to `true`, the server MUST revoke in the same write every key whose `oauth_client_id` names the app, whatever the caller's reach.

**Reason:** A key an app minted is held to the app's grant, so taking those keys with the grant reaches no further than revoking the grant does.

**Tests:** `compliance/auth-grants.test.ts › with revoke_keys=true also revokes every key the app minted, a key's descendant included`, `compliance/owner-keys.test.ts › keeps an owner's key working when its app's grant is narrowed, and then revoked with its keys`.

### `keys-and-oauth/grant-revoke-owner-key`

When a grant is revoked with `revoke_keys` set to `true`, the server MUST leave working every key the app minted with `owner_key: true`.

**Tests:** `compliance/owner-keys.test.ts › keeps an owner's key working when its app's grant is narrowed, and then revoked with its keys`.

### `keys-and-oauth/revoke-keys-unreadable`

If `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries a `revoke_keys` value other than `true` or `false`, or names `revoke_keys` more than once, then the server MUST answer `400 validation_error` and end nothing.

**Reason:** An app's keys end only when the caller says so in the one spelling the contract states, so a mistyped flag such as `1` or `yes`, or two values that disagree, never answers success while the keys still work.

**Tests:** `compliance/auth-grants.test.ts › refuses a revoke_keys that is neither true nor false, or is named twice, 400, and leaves the grant and the keys working`, `compliance/owner-sign-ins.test.ts › refuses a revoke_keys that is neither true nor false, or is named twice, 400, and leaves the app and its keys working`.

### `keys-and-oauth/grant-unknown`

If `DELETE /grants/{id}` names an id that is no app's grant, then the server MUST answer `404 grant_not_found`.

**Tests:** `compliance/oauth-refusals.test.ts › answers 404 grant_not_found for an id that is no app's grant, and revokes one that is`.

### `keys-and-oauth/app-rate-window`

Where the limiter is on, the server MUST count every request a signed-in app makes for one person in one window, whichever access token it carries.

**Reason:** Refreshing a token does not start a fresh window.

**Tests:** `compliance/app-rate-window.test.ts › is limited by its grant, so a refreshed token shares the window of the one before it`.

## An app's own data

An app keeps its own data under the `app.<vendor>` namespaces it holds: the types registered there and their items, which listings leave out unless asked. The owner lists that data by the namespace and removes it, and can remove it in the write that ends the app. A key or an app's sign-in does the same as far as its permissions and its type map reach. A removal purges the data rather than moving it to the trash, so only a backup or an export taken before brings it back.

### `keys-and-oauth/grants-vendors`

When `GET /grants` lists a grant, the server MUST give it `vendors`, each `app.<vendor>` namespace the app holds.

**Tests:** `compliance/app-data.test.ts › names each app's vendors in GET /grants and each holder's name in GET /app-vendors`, `cli/app-data.test.ts › ends an app with its data with apps revoke --remove-data, and keeps it without`.

### `keys-and-oauth/app-vendors-client-name`

When `GET /app-vendors` or `PUT /app-vendors/{vendor}` answers a vendor, the server MUST give it `client_name`, the name the app that holds it registered, or `null` while the owner holds it or the app registered none.

**Tests:** `compliance/app-data.test.ts › names each app's vendors in GET /grants and each holder's name in GET /app-vendors`.

### `keys-and-oauth/app-data-list`

When the owner's browser session, the local command or a caller holding `grants.manage` sends `GET /app-vendors/{vendor}/data` for a vendor an app or the owner holds, the server MUST answer the `vendor`, the `client_id` of the app that holds it or `null`, under `types` each type registered under the vendor or held by an item whose type is under it, with how many of its items are `active`, `archived` and `trashed`, and under `data` a page of the items whose type is under the vendor, in every state, each with its `state`, `web_url` and `app_url`.

**Reason:** an app's data is hidden from ordinary listings, so the owner needs one place that shows everything an app keeps, the trash included, before deciding to remove it.

**Tests:** `compliance/app-data.test.ts › lists the named vendor's types with counts by state and its items in every state, and nothing of another vendor`, `› pages a vendor's items with next_cursor`, `› lists and removes the items of a type deleted with force=true under the vendor`, `› lists and deletes a vendor's data for the owner's browser session, and refuses a delete without this instance's origin`, `cli/app-data.test.ts › lists an app's data and deletes it in pages until none is left, and refuses the delete without --confirm PURGE`.

### `keys-and-oauth/app-data-list-names`

When the owner's browser session sends `GET /app-vendors/{vendor}/data`, the server MUST name each item as `types/item-name-part` and `types/item-name-binned-host` state for a credential that may read every type.

**Reason:** the session holds no type map, and the owner tells an app's comments and attached files apart by the items they belong to.

**Tests:** `compliance/app-data.test.ts › names a part after its host for the owner's browser session and a key that reads the host's type, and never for a key that does not`.

### `keys-and-oauth/app-data-list-one-vendor`

When `GET /app-vendors/{vendor}/data` answers, the server MUST NOT list a type or an item of another vendor.

**Tests:** `compliance/app-data.test.ts › lists the named vendor's types with counts by state and its items in every state, and nothing of another vendor`.

### `keys-and-oauth/app-data-recent`

If the owner's browser session that signed in more than fifteen minutes ago sends `GET /app-vendors/{vendor}/data` or `DELETE /app-vendors/{vendor}/data`, then the server MUST answer the refusal `authentication/recent-refusal` states and remove nothing.

**Reason:** the listing names the items an app keeps and the removal purges them, so a browser session reaches either only with a sign-in from the last fifteen minutes (`authentication/session-pages-only`). `GET /app-vendors` names only the vendors and the apps that hold them, and answers a session of any age.

**Tests:** `compliance/app-data.test.ts › lists and deletes a vendor's data for a browser session only once it signed in within fifteen minutes`.

### `keys-and-oauth/app-data-unknown-vendor`

If `GET /app-vendors/{vendor}/data` or `DELETE /app-vendors/{vendor}/data` names a vendor no app or owner holds, then the server MUST answer `404 not_found`.

**Tests:** `compliance/app-data.test.ts › answers 404 not_found for a vendor nobody holds and 400 for a name that is no vendor`.

### `keys-and-oauth/app-data-not-vendor`

If `GET /app-vendors/{vendor}/data` or `DELETE /app-vendors/{vendor}/data` names a vendor that is not an `app.<vendor>` namespace, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/app-data.test.ts › answers 404 not_found for a vendor nobody holds and 400 for a name that is no vendor`.

### `keys-and-oauth/app-data-permission`

If a credential without `grants.manage` sends `GET /app-vendors/{vendor}/data` or `DELETE /app-vendors/{vendor}/data`, then the server MUST answer `403 forbidden` with `details.required_scope` `grants.manage`.

**Tests:** `compliance/app-data.test.ts › refuses a credential without grants.manage with 403 naming it, and a removal without items.purge with 403 naming that`.

### `keys-and-oauth/app-data-remove-permission`

If a credential holding `grants.manage` but not `items.purge` sends `DELETE /app-vendors/{vendor}/data`, then the server MUST answer `403 forbidden` with `details.required_scope` `items.purge` and remove nothing.

**Reason:** the removal purges items, which `items.purge` guards everywhere else, and reading what an app keeps needs no more than seeing which apps hold which vendors.

**Tests:** `compliance/app-data.test.ts › refuses a credential without grants.manage with 403 naming it, and a removal without items.purge with 403 naming that`.

### `keys-and-oauth/app-data-any-vendor`

When an app's sign-in or a key an app made sends `GET /app-vendors/{vendor}/data` or `DELETE /app-vendors/{vendor}/data`, or ends an app with `remove_data` set to `true`, the server MUST decide by the permissions and the type map the credential holds at that request, whichever app or the owner holds the vendor.

**Reason:** the owner approves access to every app's own data, or to one app's by name, on the approval page, and what was approved works at every operation. A sign-in without it reaches only its own app's data (`keys-and-oauth/content-excludes-app`).

**Tests:** `compliance/app-data.test.ts › lists and removes the data of its own vendors`, `› lists another app's data with app.*:read, and removes it with app.*:write`, `› reaches the one app's data its approval names, and no other app's`, `› takes another app's data from a key an app made once the app's grant is narrowed or ended`, `› ends another app with its data for a sign-in with app.*:write at both doors, and ends nothing for one without it`, `› deletes it with marfa_app_data and marfa_end_sign_in for a sign-in with app.*:write, and asks one without app.* for the scope it lacks`, `cli/app-data.test.ts › lists and deletes another app's data with a sign-in approved for every app's own data, and says which access one without it lacks`.

### `keys-and-oauth/app-data-empty-vendor`

While no type is registered under a vendor and no item's type is under it, the server MUST take the level a credential's type map gives `<vendor>.*` as its level on every type under the vendor.

**Reason:** with no type to judge, a credential that reaches none of the vendor's data would otherwise be let through once that data was gone. A map that names only single types under the vendor gives `<vendor>.*` nothing, so it reaches the vendor while those types are there and not after.

**Tests:** `compliance/app-data.test.ts › judges a key by its level on every type under a vendor once no type is registered or held there`, `› refuses a sign-in with *:write or content:write and no app.*, while the vendor holds data and once it holds none`, `› refuses remove_data to a sign-in without app.* for an app whose vendor holds nothing, and ends that app without it`.

### `keys-and-oauth/app-data-refusal-words`

If the server answers `403 type_not_permitted` to a request that lists or removes a vendor's data or ends an app with `remove_data` set to `true`, then the server MUST give in `error.message` the missing level on `<vendor>.*` in access words, followed by its scope in parentheses and by what gets it: signing in again asking for it for an app's sign-in, and using a key that holds it for a key.

**Reason:** the words are those the owner reads on the approval page (`GLOSSARY.md`, Access words), as a refused mint gives them (`keys-and-oauth/mint-ceiling-words`).

**Tests:** `compliance/app-data.test.ts › refuses a sign-in with *:write or content:write and no app.*, while the vendor holds data and once it holds none`, `› refuses a key whose map does not reach the vendor's types its list, its removal and remove_data, and changes nothing`, `cli/app-data.test.ts › lists and deletes another app's data with a sign-in approved for every app's own data, and says which access one without it lacks`.

### `keys-and-oauth/app-data-list-type-map`

If a key or an app's sign-in whose type map does not give read on every type under a vendor sends `GET /app-vendors/{vendor}/data`, then the server MUST answer `403 type_not_permitted` with `details.grant` naming `<vendor>.*`, and name none of the vendor's types.

**Reason:** an app's data is items like any other, so a credential lists them only as far as its type map reads them.

**Tests:** `compliance/app-data.test.ts › refuses a key whose map does not reach the vendor's types its list, its removal and remove_data, and changes nothing`.

### `keys-and-oauth/app-data-remove-type-map`

If a key or an app's sign-in whose type map does not give write on every type under a vendor sends `DELETE /app-vendors/{vendor}/data`, or ends the app that holds the vendor with `remove_data` set to `true`, then the server MUST answer `403 type_not_permitted` and remove and end nothing.

**Reason:** a purge needs write on the item's type (`items/purge-type-write`), and removing a vendor's data is a purge of its items.

**Tests:** `compliance/app-data.test.ts › refuses a key whose map does not reach the vendor's types its list, its removal and remove_data, and changes nothing`, `› refuses a key whose map reads but cannot write the vendor's types its removal and remove_data, and changes nothing`.

### `keys-and-oauth/app-data-end-shared`

When `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` sets `remove_data` to `true` for a client whose vendor another client holds, the server MUST remove the vendor's data and end the client's sign-in, whatever sign-in or key of the other client still uses the data.

**Reason:** the data is the owner's to remove. What else uses it is named in a preview (`mcp/end-sign-in-data-users`) and in the answer (`keys-and-oauth/app-data-end-users`), so the owner confirms knowing it rather than being refused.

**Tests:** `compliance/app-vendors.test.ts › removes a vendor's data while ending a sign-in with remove_data, naming each other sign-in and key that used it`, `› previews ending one of two sign-ins that hold a vendor with its data, naming the other and its key, then removes the data`.

### `keys-and-oauth/app-data-end-users`

When `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` ends an app with `remove_data` set to `true`, the server MUST answer under `data` each vendor the app holds, with its `vendor` and, under `still_used_by`, each other client holding it that has a standing sign-in or a live key reading the vendor's data, with the `client_id`, the `name`, `signed_in` and the number of those `keys`.

**Reason:** those clients are the same app signed in again or on another computer, which finds the data gone.

**Tests:** `compliance/app-vendors.test.ts › removes a vendor's data while ending a sign-in with remove_data, naming each other sign-in and key that used it`.

### `keys-and-oauth/app-data-remove-schema-write`

If a key or an app's sign-in without `schema.write` sends `DELETE /app-vendors/{vendor}/data` while a type is registered under the vendor, or ends the app that holds the vendor with `remove_data` set to `true`, then the server MUST answer `403 forbidden` with `details.required_scope` `schema.write` before it removes any item.

**Reason:** the removal deletes the vendor's types in the call that empties it, and deleting a type needs `schema.write`. Refusing the first call, not the last, means a credential never removes the items and then finds it cannot finish.

**Tests:** `compliance/app-data.test.ts › refuses a removal that would delete types to a key without schema.write before it removes anything`, `› refuses remove_data at DELETE /grants/{id} to a key without schema.write, and ends nothing`.

### `keys-and-oauth/app-data-unknown-maker`

If a key of unknown maker (`keys-and-oauth/unknown-maker`) sends `GET /app-vendors/{vendor}/data` or `DELETE /app-vendors/{vendor}/data` for a vendor an app holds, then the server MUST answer `403 forbidden` and remove nothing.

**Tests:** `compliance/upgrade-unknown-maker.test.ts › is refused the list and the removal of an app's vendor data, and removes nothing`.

### `keys-and-oauth/app-data-remove`

When a caller holding `items.purge`, with the owner's browser session, the local command or `grants.manage`, sends `DELETE /app-vendors/{vendor}/data`, the server MUST purge in one write up to 1,000 of the oldest items whose type is under the vendor, registered or not, in every state, the trash included, and answer `removed_items`, `removed_types` and `remaining_items`.

**Reason:** the items purge rather than go to the trash because the vendor's types go with them, and a type cannot be removed while an item of it, trashed or not, remains. Only a backup or an export taken before brings the data back, which is why the command line asks for `--confirm PURGE` and names `marfa backups run`. A page of 1,000 keeps one write short, so other requests are not held up.

**Tests:** `compliance/app-data.test.ts › removes every item of the vendor in every state, then its types children first, and leaves the vendor with its app`, `› removes more than 1,000 items over several calls, its types going in the call that empties it`, `› lists and removes the items of a type deleted with force=true under the vendor`, `› lists and deletes a vendor's data for the owner's browser session, and refuses a delete without this instance's origin`, `cli/app-data.test.ts › lists an app's data and deletes it in pages until none is left, and refuses the delete without --confirm PURGE`.

### `keys-and-oauth/app-data-remove-types`

When `DELETE /app-vendors/{vendor}/data` leaves no item of the vendor, the server MUST delete in the same write every type registered under the vendor, each before the type it inherits from, so that `GET /types` no longer lists them.

**Tests:** `compliance/app-data.test.ts › removes every item of the vendor in every state, then its types children first, and leaves the vendor with its app`, `› removes more than 1,000 items over several calls, its types going in the call that empties it`.

### `keys-and-oauth/app-data-remove-pages`

While a vendor holds items after a `DELETE /app-vendors/{vendor}/data`, the server MUST keep every type registered under it.

**Tests:** `compliance/app-data.test.ts › removes more than 1,000 items over several calls, its types going in the call that empties it`.

### `keys-and-oauth/app-data-keeps-vendor`

When `DELETE /app-vendors/{vendor}/data` removes a vendor's data, the server MUST leave the vendor with the app or the owner that held it.

**Tests:** `compliance/app-data.test.ts › removes every item of the vendor in every state, then its types children first, and leaves the vendor with its app`.

### `keys-and-oauth/app-data-keeps-others`

When `DELETE /app-vendors/{vendor}/data` removes a vendor's data, the server MUST keep every item and type outside the vendor, the items and types of an app whose grant names the vendor included.

**Tests:** `compliance/app-data.test.ts › removes every item of the vendor in every state, then its types children first, and leaves the vendor with its app`, `› removes what another app wrote under the vendor through a grant that names it, and leaves that app's own vendor`.

### `keys-and-oauth/app-data-keeps-linked`

When a removal of a vendor's data purges an item that an item outside the vendor has an edge to or from, the server MUST keep the other item and delete only the edge.

**Reason:** the removal takes exactly the vendor's items. An owner's note about an app's item is the owner's, and a part outside the vendor does not go with an app item as it would with a purge from the trash.

**Tests:** `compliance/app-data.test.ts › keeps a person's item that links to an app item, and drops only the edge`.

### `keys-and-oauth/app-data-type-in-use`

If a folder, view, webhook or table column outside a vendor names one of its types, then the server MUST answer `DELETE /app-vendors/{vendor}/data` with `409 type_in_use` and remove nothing.

**Tests:** `compliance/app-data.test.ts › refuses with 409 type_in_use and removes nothing while another credential's webhook names one of its types`, `› refuses with 409 type_in_use while a table item outside the vendor has a column naming one of its types`.

### `keys-and-oauth/app-data-own-table-column`

When a table column that names one of a vendor's types belongs to a type under the vendor or to an item of one, the server MUST NOT refuse `DELETE /app-vendors/{vendor}/data` for that column, whoever sends it.

**Reason:** the column goes with the vendor's data, so it names nothing that remains.

**Tests:** `compliance/app-data.test.ts › removes a vendor whose own table item has a column naming one of its types, for the local command, a key and the browser session`, `› refuses with 409 type_in_use while a table item outside the vendor has a column naming one of its types`.

### `keys-and-oauth/app-data-drops-app-webhooks`

When a removal of a vendor's data deletes its types, the server MUST delete in the same write each webhook that the app holding the vendor, or a key that app made, made with a `type_filter` naming one of them.

**Tests:** `compliance/app-data.test.ts › drops a webhook the app made naming one of its types with its data`.

### `keys-and-oauth/app-data-remove-again`

When `DELETE /app-vendors/{vendor}/data` names a vendor whose data is already removed, the server MUST answer `removed_items`, `removed_types` and `remaining_items` as `0`.

**Tests:** `compliance/app-data.test.ts › answers zero counts for a second removal`.

### `keys-and-oauth/grant-revoke-keeps-data`

When an app is ended at `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` without `remove_data`, the server MUST keep every item and type of the vendors the app holds, and leave each vendor with the app.

**Reason:** ending an app disconnects it, and its data stays unless the caller says so, as its keys stay without `revoke_keys` (`keys-and-oauth/grant-revoke-keeps-keys`).

**Tests:** `compliance/app-data.test.ts › keeps the app's data and types when its grant is revoked without remove_data`, `cli/app-data.test.ts › ends an app with its data with apps revoke --remove-data, and keeps it without`.

### `keys-and-oauth/grant-revoke-remove-data`

When an app is ended at `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` with `remove_data` set to `true`, the server MUST remove in the same write every item and type of every vendor the app holds, as `DELETE /app-vendors/{vendor}/data` removes them.

**Reason:** an owner who disconnects an app for good often wants what it kept gone too, and one write means the app is never ended with its data half removed. The data purges, so only a backup or an export taken before brings it back.

**Tests:** `compliance/app-data.test.ts › removes the app's data in the write that ends its grant with remove_data, and leaves another app's and the owner's vendors`, `› ends the app's keys and removes its data with remove_data and revoke_keys together`, `› ends an app with its data at DELETE /owner/sign-ins/{id} with remove_data, and refuses remove_data for a sign-in that is no app`, `cli/app-data.test.ts › ends an app with its data with apps revoke --remove-data, and keeps it without`.

### `keys-and-oauth/remove-data-own-columns`

When a table column that names a type under one vendor an app holds belongs to a type under another vendor it holds, or to an item of one, the server MUST NOT refuse ending the app with `remove_data` set to `true` for that column.

**Reason:** the column goes with the app's data in the same write, so it names nothing that remains.

**Tests:** `compliance/app-data.test.ts › ends an app with remove_data while a table column under one of its vendors names a type under another`.

### `keys-and-oauth/remove-data-keeps-others`

When an app is ended with `remove_data` set to `true`, the server MUST keep every item and type of the vendors another app or the owner holds.

**Tests:** `compliance/app-data.test.ts › removes the app's data in the write that ends its grant with remove_data, and leaves another app's and the owner's vendors`.

### `keys-and-oauth/remove-data-unreadable`

If `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries a `remove_data` value other than `true` or `false`, or names `remove_data` more than once, then the server MUST answer `400 validation_error` and end nothing.

**Tests:** `compliance/app-data.test.ts › refuses a remove_data that is neither true nor false, or is named twice, 400, and ends nothing`.

### `keys-and-oauth/remove-data-permission`

If a credential without `items.purge` sends `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` with `remove_data` set to `true`, then the server MUST answer `403 forbidden` with `details.required_scope` `items.purge` and end nothing.

**Tests:** `compliance/app-data.test.ts › refuses remove_data to a credential without items.purge with 403 naming it, and ends nothing`.

### `keys-and-oauth/remove-data-cap`

If an app ended with `remove_data` set to `true` holds more than 1,000 items under its vendors, then the server MUST answer `400 bulk_cap_exceeded` with `details.cap` `1000` and end nothing.

**Reason:** ending an app and removing its data is one write, which stays short. The owner removes a larger app's data first with `DELETE /app-vendors/{vendor}/data`, which takes it in pages.

**Tests:** `compliance/app-data.test.ts › refuses a disconnect with remove_data while the app holds more than 1,000 items, and leaves the grant standing`.

### `keys-and-oauth/remove-data-not-app`

If `DELETE /owner/sign-ins/{id}` sets `remove_data` to `true` and the ID names a browser or a key, then the server MUST answer `400 validation_error` and end nothing.

**Tests:** `compliance/app-data.test.ts › ends an app with its data at DELETE /owner/sign-ins/{id} with remove_data, and refuses remove_data for a sign-in that is no app`.

### `keys-and-oauth/end-dry-run`

When `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries `dry_run` set to `true`, the server MUST answer `200` with `kind`, `sign_in` and a `confirm`, and for an app also `scopes`, `webhooks`, `token_chains`, `ends_this_connection`, and `keys` where `revoke_keys` is `true` or `keys_kept` where it is not.

**Reason:** an owner sees what ending would end before it ends, as `marfa_end_sign_in` shows a person (`mcp/end-sign-in-preview`), at the HTTP routes and in the command line.

**Tests:** `compliance/app-data.test.ts › answers what ending the app with remove_data would delete at both doors and changes nothing, where the same call without dry_run deletes it`, `compliance/app-data.test.ts › answers what marfa_end_sign_in previews for the same app, with and without revoke_keys, and names an app with no data`.

### `keys-and-oauth/end-dry-run-writes-nothing`

When `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries `dry_run` set to `true`, the server MUST end nothing, delete nothing, and write no audit entry and no event.

**Tests:** `compliance/app-data.test.ts › answers what ending the app with remove_data would delete at both doors and changes nothing, where the same call without dry_run deletes it`, `compliance/app-vendors.test.ts › previews ending one of two sign-ins that hold a vendor at both doors as marfa_end_sign_in does, naming the other and its key, and ends nothing`.

### `keys-and-oauth/end-dry-run-data`

When `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries `dry_run` set to `true` and `remove_data` set to `true` for an app, the server MUST answer under `data` each vendor the app holds, with its `vendor`, its `types` with their items counted by state, the number of its `items`, under `links` the number of links between its items and items outside the namespaces being deleted that the removal deletes (`keys-and-oauth/app-data-keeps-linked`) and, under `still_used_by`, the clients `keys-and-oauth/app-data-end-users` names.

**Reason:** the owner agrees to a removal for good knowing what goes, which links to other items go with it, and which other sign-ins of the app find it gone.

**Tests:** `compliance/app-data.test.ts › answers what ending the app with remove_data would delete at both doors and changes nothing, where the same call without dry_run deletes it`, `compliance/app-vendors.test.ts › previews ending one of two sign-ins that hold a vendor at both doors as marfa_end_sign_in does, naming the other and its key, and ends nothing`, `compliance/app-data.test.ts › counts the links between the app's items and other items in the dry run, and refuses a confirm given before one was made or removed`.

### `keys-and-oauth/end-dry-run-webhooks-dropped`

When `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries `dry_run` set to `true` and `remove_data` set to `true` for an app, the server MUST answer under `webhooks_dropped` each webhook the removal deletes (`keys-and-oauth/app-data-drops-app-webhooks`), whichever key or app made it, with its `id`, `url`, `events`, `type_filter` and `active`.

**Reason:** the removal deletes webhooks that the app's own `webhooks` do not list, such as one a key the app made registered, so the owner sees every webhook that goes before agreeing.

**Tests:** `compliance/app-data.test.ts › names a webhook one of the app's keys made on the app's types, and refuses a confirm given before it`.

### `keys-and-oauth/end-dry-run-key`

When `DELETE /owner/sign-ins/{id}` carries `dry_run` set to `true` and the ID names a browser or a key, the server MUST answer `200` with `kind` `browser` or `key`, its `sign_in` and a `confirm`.

**Reason:** each route finds what it names as its call without `dry_run` does, so a browser or a key is previewed where it is ended.

**Tests:** `compliance/app-data.test.ts › refuses a dry run as the call itself is refused, and previews a browser and a key at the door that ends them`.

### `keys-and-oauth/end-dry-run-grants-only`

When `DELETE /grants/{id}` carries `dry_run` set to `true` and the ID names a browser or a key, the server MUST answer `404 grant_not_found`.

**Tests:** `compliance/app-data.test.ts › refuses a dry run as the call itself is refused, and previews a browser and a key at the door that ends them`.

### `keys-and-oauth/end-dry-run-refuses`

If `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries `dry_run` set to `true` and the same call without it would be refused, then the server MUST refuse it with the same status, code and message, which include `403` without the route's permission, without `items.purge` or `schema.write` and for a type map that does not give write on every type, and `400 bulk_cap_exceeded` with `details.cap` `1000`.

**Reason:** a dry run that answers where the call would be refused promises what it cannot do.

**Tests:** `compliance/app-data.test.ts › refuses a dry run as the call itself is refused, and previews a browser and a key at the door that ends them`, `compliance/app-data.test.ts › refuses a dry run with remove_data while the app holds more than 1,000 items, and ends nothing`.

### `keys-and-oauth/end-refusal-order`

If ending an app with `remove_data` set to `true` would be refused for more than one reason, then the server MUST refuse it with the same one at `DELETE /grants/{id}` and `DELETE /owner/sign-ins/{id}` with `dry_run`, without `confirm` and with it, and in a `marfa_end_sign_in` preview: `400 bulk_cap_exceeded` for more than 1,000 items before `409 type_in_use` or `409 type_has_subtypes`.

**Reason:** a dry run that refuses for another reason than the call does sends the owner to fix what the call would not have refused.

**Tests:** `compliance/app-data.test.ts › refuses at one point whatever the door: the cap first, then the type another credential's webhook names`.

### `keys-and-oauth/end-dry-run-mcp`

When `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries `dry_run` set to `true` for an app, the server MUST answer the `kind`, `sign_in`, `scopes`, `webhooks`, `webhooks_dropped`, `keys` or `keys_kept`, `data`, `token_chains` and `ends_this_connection` that a `marfa_end_sign_in` preview gives the same credential for the same ID, `revoke_keys` and `remove_data`.

**Reason:** the three doors read one thing, so a person and a script see the same answer.

**Tests:** `compliance/app-data.test.ts › answers what marfa_end_sign_in previews for the same app, with and without revoke_keys, and names an app with no data`, `compliance/app-vendors.test.ts › previews ending one of two sign-ins that hold a vendor at both doors as marfa_end_sign_in does, naming the other and its key, and ends nothing`.

### `keys-and-oauth/end-confirm`

When `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries a `confirm` that a dry run gave and what that dry run showed still holds, with the same `revoke_keys` and `remove_data`, the server MUST end the app as the call without `confirm` does.

**Tests:** `compliance/app-data.test.ts › ends the app and removes its data with the confirm its dry run gave, and ends nothing once an item was added or the call asks for more`.

### `keys-and-oauth/end-confirm-stale`

If `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries a `confirm` and an item, webhook, key or scope the dry run showed, a webhook it named under `webhooks_dropped`, or a link it counted under `data`, has changed, was added or was removed, or `still_used_by` differs, or `revoke_keys` or `remove_data` differs from the dry run's, then the server MUST answer `409 confirmation_stale` and end nothing.

**Reason:** a confirmation shown for a few items must not delete more written in between, and a confirm for an end that kept the data must not delete it.

**Tests:** `compliance/app-data.test.ts › ends the app and removes its data with the confirm its dry run gave, and ends nothing once an item was added or the call asks for more`, `compliance/app-data.test.ts › names a webhook one of the app's keys made on the app's types, and refuses a confirm given before it`, `compliance/app-data.test.ts › counts the links between the app's items and other items in the dry run, and refuses a confirm given before one was made or removed`.

### `keys-and-oauth/end-dry-run-unreadable`

If `DELETE /grants/{id}` or `DELETE /owner/sign-ins/{id}` carries `dry_run` set to a value other than `true` or `false`, names `dry_run` or `confirm` more than once, carries an empty `confirm`, or carries `confirm` with `dry_run` set to `true`, then the server MUST answer `400 validation_error` and end nothing.

**Tests:** `compliance/app-data.test.ts › refuses a dry run with a confirm or a dry_run that is neither true nor false or is named twice, 400, and ends nothing`.

## Web pages

A web page connects as an app does, registered as a web client, whose redirect URIs registration holds to `https` off the loopback. The owner's approval is what lets the page's address call the instance from a browser. These rules cover the `Access-Control-Allow-Origin` header the server answers a request that carries an `Origin`; what the page may then do is what its credential holds.

### `keys-and-oauth/page-origin-allowed`

When a request carries an `Origin` that is the origin of a redirect URI of a web client to which `GET /grants` lists a grant at the moment the server receives the request, the server MUST answer it, a preflight that `keys-and-oauth/preflight-takes` answers included, with `Access-Control-Allow-Origin` naming that origin, even when the request itself ends the last such grant.

**Reason:** The address is the one the page registered and the approval page showed, never the `Origin` a browser reports, because registration takes no credential and only the owner's approval makes an address trusted. It lasts as long as some listed grant names it, so two pages on one address keep it until the last is disconnected. A request is judged by the grants as it arrives, so the answer to the request that disconnects the last one still carries the header, where a browser that found it missing would report a network error for a disconnect that succeeded, and the next request does not.

**Tests:** `compliance/web-page-origin.test.ts › allows a page's origin once the owner approves it, on a preflight and on a request`, `› lets the page exchange its code at the token endpoint from its own origin, with no credentials allowed`, `› allows each origin of a page registered on two, once the owner approves it`, `› keeps allowing the page on a reload, which a standing consent answers with a code`, `› keeps allowing the page across a restart`, `› keeps an origin two pages share until the last of them is disconnected`, `› answers the request that disconnects a page's last grant with its origin allowed, and the next request without`, `› keeps an origin approved twice until its one grant is disconnected`, `› names the page's origin on the device approval page, and allows it once approved there`, `compliance/web-page-register.test.ts › completes the flow from a page that was never registered: discover, register, approve, exchange and read`.

### `keys-and-oauth/page-origin-refused`

If a request to an operation that `keys-and-oauth/discovery-every-origin` and `keys-and-oauth/register-every-origin` do not name carries an `Origin` that `cors_origins` does not name and that is the origin of no redirect URI of a web client to which `GET /grants` lists a grant at the moment the server receives the request, then the server MUST answer it, a preflight included, without `Access-Control-Allow-Origin`.

**Reason:** Nothing is allowed until the owner approves it: a page not yet approved, one the owner denied or disconnected, a native app's redirect URI, which is where a program on a device listens rather than a page, and a page on the loopback, which is no more the owner's than one elsewhere, are all refused. Taking the setting or the grant away takes effect on the next request.

**Tests:** `compliance/web-page-origin.test.ts › refuses a page's origin before approval, after a denial, and for another origin`, `› allows a page's origin once the owner approves it, on a preflight and on a request`, `› keeps allowing the page across a restart`, `› keeps an origin two pages share until the last of them is disconnected`, `› keeps an origin approved twice until its one grant is disconnected`, `› allows no origin for a native app's redirect URI`, `› allows a configured origin, and refuses an unapproved one beside it`, `› refuses a loopback origin that nothing names, and allows one cors_origins names`, `› takes an origin off the next request once cors_origins stops naming it`, `› names the page's origin on the device approval page, and allows it once approved there`, `compliance/web-page-register.test.ts › still refuses that origin on a data operation and at the token endpoint before approval`.

### `keys-and-oauth/origin-no-credentials`

The server MUST NOT answer any request with `Access-Control-Allow-Credentials`.

**Reason:** A page on an allowed origin reads only what the credential it sends reaches, never an answer to a request the owner's cookie rode on.

**Tests:** `compliance/web-page-origin.test.ts › lets the page exchange its code at the token endpoint from its own origin, with no credentials allowed`.

### `keys-and-oauth/discovery-every-origin`

When a request carries an `Origin`, the server MUST answer `GET /.well-known/oauth-authorization-server`, `GET /.well-known/oauth-protected-resource` and the protected resource metadata of each MCP endpoint, `GET /.well-known/oauth-protected-resource/mcp` and `/mcp/admin`, with `Access-Control-Allow-Origin: *`.

**Reason:** A page that is not yet approved has to find the endpoints before it can ask for approval, and these documents take no credential and say nothing that belongs to the owner.

**Tests:** `compliance/web-page-register.test.ts › answers the discovery documents and registration to any origin, with every origin allowed and no credentials`, `› completes the flow from a page that was never registered: discover, register, approve, exchange and read`.

### `keys-and-oauth/register-every-origin`

When a request to `POST /oauth/register` carries an `Origin`, the server MUST answer it with `Access-Control-Allow-Origin: *`.

**Reason:** A page registers itself from the browser before it opens the approval window, so registration answers every origin; a browser lets no page read an answer that carries `*` to a request sent with cookies.

**Tests:** `compliance/web-page-register.test.ts › answers the discovery documents and registration to any origin, with every origin allowed and no credentials`, `› completes the flow from a page that was never registered: discover, register, approve, exchange and read`.

### `keys-and-oauth/register-preflight`

When a preflight from any origin asks to send `POST` to `/oauth/register`, the server MUST answer it with `Access-Control-Allow-Origin: *`, `POST` as the only allowed method and `Content-Type` as the only allowed header.

**Tests:** `compliance/web-page-register.test.ts › allows a preflight for registration with POST and Content-Type, and nothing more`.

### `keys-and-oauth/page-origin-serialized`

The server MUST take the origin of a redirect URI as its scheme, its host in lowercase and its port, leaving out the scheme's default port and ignoring the path, the query and a trailing slash.

**Tests:** `compliance/web-page-origin.test.ts › reads the origin as scheme, host and port, whatever path, port or trailing slash the redirect URI carries`.

### `keys-and-oauth/origin-configured`

When a request carries an `Origin` that `cors_origins` names, the server MUST answer it, a preflight that `keys-and-oauth/preflight-takes` answers included, with `Access-Control-Allow-Origin` naming that origin.

**Tests:** `compliance/web-page-origin.test.ts › allows a configured origin, and refuses an unapproved one beside it`, `› refuses a loopback origin that nothing names, and allows one cors_origins names`, `› takes an origin off the next request once cors_origins stops naming it`, `compliance/contract-header.test.ts › sends its contract version on a preflight from an origin the instance allows`.

### `keys-and-oauth/preflight-takes`

When a preflight from an origin that `keys-and-oauth/page-origin-allowed` or `keys-and-oauth/origin-configured` allows asks to send a method that an operation at its path takes, `HEAD` counting wherever `GET` is taken, and names as request headers only header names, the server MUST answer it `204` with `Access-Control-Allow-Origin` naming that origin, `Access-Control-Allow-Methods` naming each method an operation at that path takes and `Access-Control-Allow-Headers` naming the request headers it asked to send.

**Reason:** A browser sends nothing it was not told it may, so a preflight that lists a method nobody takes at the path would promise a request that can only fail. Which request headers a page may send is the credential's business, not the origin's, so the headers asked are the headers allowed.

**Tests:** `compliance/web-page-origin.test.ts › answers a preflight for a method an operation at its path takes, naming the methods and headers`, `› refuses a preflight for a method no operation at its path takes, for a path none serves, and for a header that is no name`, `compliance/contract-header.test.ts › allows a request header naming the contract in a preflight from an origin the instance allows`.

### `keys-and-oauth/origin-exact`

If a request to an operation that `keys-and-oauth/discovery-every-origin` and `keys-and-oauth/register-every-origin` do not name carries an `Origin` that is not written as a browser writes an origin, with the scheme and host in lowercase, the default port left out and no path, `null` included, or carries more than one `Origin` header, then the server MUST answer it, a preflight included, without `Access-Control-Allow-Origin`, whatever `cors_origins` names and the grants list.

**Reason:** A browser writes the origin of the page it runs, so an origin written another way came from a program that guessed, and answering a guess would hand an address the owner approved to anyone who spells it. `null` is the origin of a sandboxed frame and of a local file, which any page can make.

**Tests:** `compliance/web-page-origin.test.ts › judges an origin only as a browser writes it, and no origin where a request names two`.

### `keys-and-oauth/origin-vary`

The server MUST name `Origin` in the `Vary` header of every answer to a request it reads, a refusal and a preflight included, except an answer at `/oauth/authorize`, `/auth/consent` or `/auth/device/consent`.

**Reason:** Whether an answer carries `Access-Control-Allow-Origin`, and which origin it names, depends on the request's `Origin`, so a cache that serves one page's answer to another page would hand it the first page's allowance or take the second's away. The three pages that approve an app carry no cross-origin header (RFC 9700 section 2.6) and so depend on no origin.

**Tests:** `compliance/web-page-origin.test.ts › names Origin in Vary on every answer, and a preflight's request headers in Vary on its answer`.

### `keys-and-oauth/preflight-vary`

When a request is a preflight, the server MUST name `Origin`, `Access-Control-Request-Method` and `Access-Control-Request-Headers` in the `Vary` header of its answer.

**Reason:** The answer to a preflight depends on all three: whether the origin is allowed, whether the path takes the method, and which headers are allowed back.

**Tests:** `compliance/web-page-origin.test.ts › names Origin in Vary on every answer, and a preflight's request headers in Vary on its answer`.

### `keys-and-oauth/no-origin-no-cors`

If a request carries no `Origin`, then the server MUST NOT answer it with any header that begins `Access-Control-`.

**Reason:** A request without an `Origin` is no browser's cross-origin request, so an allowance in its answer would be one nothing asked for, and a cache would keep it for the page that did.

**Tests:** `compliance/web-page-origin.test.ts › answers no cross-origin header to a request that names no origin`.

## The device grant

### `keys-and-oauth/device-code-issued`

When a client asks `POST /oauth/device-authorization` for a scope it may be granted, the server MUST answer `200` with a `device_code`, a `user_code`, a `verification_uri` and `verification_uri_complete` at `/auth/device`, `expires_in` of 600 and `interval` of 5.

**Tests:** `compliance/device-grant.test.ts › is issued with its codes, where to enter it, ten minutes to live and a five-second interval`.

### `keys-and-oauth/device-code-client-grant`

If `POST /oauth/device-authorization` comes from a client whose registration does not name the device grant, then the server MUST answer `400 unauthorized_client`.

**Tests:** `compliance/oauth-authorize.test.ts › answers a device code request from an app not registered for the device grant 400 unauthorized_client`.

### `keys-and-oauth/device-unknown-client`

If `POST /oauth/device-authorization` names a `client_id` that is not a URL and that the server does not hold, then the server MUST answer `400 invalid_client`.

**Reason:** A public client learns that a server it signed in to no longer knows it before it asks a person to approve a code the server cannot match to a client.

**Tests:** `compliance/app-widening.test.ts › is answered 400 invalid_client at a device code request, where a registered client is issued a code`.

### `keys-and-oauth/device-scope-required`

When a device authorization request omits `scope` or names no scope after whitespace is removed, the server MUST refuse it with HTTP 400 and `invalid_scope`, with an `error_description` telling the client to name the scopes to request.

**Reason:** A code with no requested scope cannot produce an approved grant. Refusing initiation prevents a consent screen from offering an approval that cannot issue a token.

**Tests:** `compliance/device-grant.test.ts › is refused 400 invalid_scope when no scopes are named`.

### `keys-and-oauth/device-code-at-rest`

The server MUST NOT write a device code it issued, as the code itself, to the database file it keeps its data in, or to the file beside it that holds the writes not yet moved into the database file.

**Reason:** Whoever presents the code once the person approves is handed the tokens, so a copy of the database file and of the file beside it must not be enough to present it. Access and refresh tokens are written the same way.

**Tests:** `compliance/device-grant.test.ts › is held by the server as something other than the code it issued, and still polls`.

### `keys-and-oauth/device-unpublished-scope`

If a client asks `POST /oauth/device-authorization` for a scope the instance cannot grant, then the server MUST answer `400 invalid_scope`.

**Tests:** `compliance/device-grant.test.ts › is refused 400 invalid_scope for a scope the instance cannot grant`, `compliance/extension-scopes.test.ts › refuses a device code request that names one`, `compliance/oauth-authorize.test.ts › is offered on a device code for app.<vendor>.*, with or without a type or a registration for it, and refused for a name that is no vendor`.

### `keys-and-oauth/device-permission-scope-closed`

If a client asks `POST /oauth/device-authorization` for a scope under one of the permission roots that is not a permission name, `<root>.*:read`, `<root>.*:write` and `connectors.host` included, then the server MUST answer `400 invalid_scope`.

**Reason:** The roots are reserved for the permissions, so a scope under one that no permission names asks for a power that does not exist, and cannot name a type. `connectors.host` is given only to a connector host's key.

**Tests:** `compliance/device-grant.test.ts › is refused 400 invalid_scope for a scope under a permission root that is not a permission, and issued for each permission`.

### `keys-and-oauth/device-offline-no-refresh`

If a client whose `grant_types` name neither `refresh_token` nor `authorization_code` asks `POST /oauth/device-authorization` for `offline_access`, then the server MUST answer `400 invalid_scope`.

**Reason:** The client could never exchange a refresh token, and an access token alone would leave it to sign the person in again with no way to know why.

**Tests:** `compliance/device-grant.test.ts › is refused 400 invalid_scope for offline_access when its client may not refresh`.

### `keys-and-oauth/device-published-scope`

When a client asks `POST /oauth/device-authorization` for a scope the instance can grant and the client is not registered for, the server MUST issue the code.

**Reason:** A client registered before the instance published a scope, before the owner made a type, or without naming another app's data can still be approved for it.

**Tests:** `compliance/signed-in-apps.test.ts › is issued a code for a published scope it is not registered for, and its registration is as it was`, `compliance/signed-in-apps.test.ts › is issued a device code for the type, and is registered for it only once the person approves it`.

### `keys-and-oauth/device-no-catch-up`

When a client asks `POST /oauth/device-authorization` for a scope the client is not registered for, the server MUST leave the client's registration as it was.

**Reason:** Nobody is signed in when a device asks, and a client's public id is all the request needs, so a change here would let a stranger widen what the client's later approval screens offer.

**Tests:** `compliance/signed-in-apps.test.ts › is issued a code for a published scope it is not registered for, and its registration is as it was`.

### `keys-and-oauth/device-pending`

When a client polls `POST /oauth/token` with a device code nobody has decided, as the code's first poll or at least the interval after its last poll that was not answered `slow_down`, the server MUST answer `400 authorization_pending`.

**Tests:** `compliance/device-grant.test.ts › answers authorization_pending to a poll of a code nobody has decided`, `› answers a poll an interval after the last one not told to slow down, whatever was polled between`, `compliance/signed-in-apps.test.ts › is issued a code for a published scope it is not registered for, and its registration is as it was`.

### `keys-and-oauth/device-slow-down`

If a client polls with a device code sooner than the interval after its last poll that was not answered `slow_down`, and the server's clock has not been set back past that poll, then the server MUST answer `400 slow_down`.

**Reason:** a poll that came too soon learns nothing and leaves nothing, so it does not make the client's next one wait longer.

**Tests:** `compliance/device-grant.test.ts › answers slow_down to a poll sooner than the interval after the previous one`, `› answers a poll an interval after the last one not told to slow down, whatever was polled between`.

### `keys-and-oauth/device-denied`

When a client polls with a device code the person denied, the server MUST answer `400 access_denied`.

**Tests:** `compliance/device-grant.test.ts › answers access_denied to a poll of a code the person denied`.

### `keys-and-oauth/device-nothing-denies`

Where a device code names a scope other than `offline_access` that the app's standing consent does not cover, when a person approves it with none of those scopes chosen, the server MUST deny the code, so that the next poll of it is answered `400 access_denied`.

**Reason:** The same rule as `keys-and-oauth/consent-nothing-denies`, so a request is answered the same way on either page.

**Tests:** `compliance/approval-screens.test.ts › denies a device code approved with nothing chosen`, `› denies a device code approved with everything newly asked turned off by an app that already holds access, on the device approval page`, `› approves a request that names only offline_access, which offers nothing to turn off`.

### `keys-and-oauth/device-expired`

When a client polls with a device code that the server still holds, that is not spent, that expired less than ten minutes before and that no earlier poll found expired, the server MUST answer `400 expired_token` and end the code, so that the next poll of it is answered `400 invalid_grant`.

**Reason:** A spent code is answered `400 invalid_grant` first, whether or not it has expired. The first poll after expiry is the one answer a device needs. Ending the code there means a server clock that later moves backwards cannot make an approved code that expired exchangeable again, which a code kept until cleanup would allow.

**Tests:** `compliance/device-grant.test.ts › answers expired_token to the first poll of a code past its expiry and invalid_grant to the next`.

### `keys-and-oauth/repeated-parameter`

When a request to `/oauth/authorize`, `/oauth/device-authorization`, `/oauth/token` or `/oauth/revoke` repeats a parameter other than `resource`, the server MUST answer `400 invalid_request` before acting on the request, unless an earlier check of the request already refuses it.

**Reason:** OAuth reports repeated parameters as `invalid_request` (RFC 6749 section 5.2 and RFC 7009 section 2.2.1). RFC 8707 section 2 permits multiple `resource` parameters on authorization and token requests, and `keys-and-oauth/resource-one-value` sets Marfa's limit at the token endpoint.

**Tests:** `compliance/device-grant.test.ts › refuses a repeated parameter at the device request as invalid_request`, `compliance/oauth-tokens.test.ts › refuses a repeated parameter at the token and revocation doors as invalid_request`, `compliance/oauth-authorize.test.ts › refuses a repeated parameter at authorization as invalid_request`.

### `keys-and-oauth/device-code-removed`

When the `credential-cleanup` job runs, the server MUST remove each device code that expired ten minutes or more before.

**Reason:** A device code request takes no credential. `keys-and-oauth/device-code-unentered-bound` limits how many unentered codes the server keeps, and this rule removes codes still in storage ten minutes after expiry.

**Tests:** `compliance/credential-cleanup.test.ts › removes a device code ten minutes after it expires, and not before`.

### `keys-and-oauth/device-code-unentered-bound`

When the server stores a device code while it holds 1000 other device codes that no owner has confirmed on the check page and that nobody has decided, the server MUST, in the same write, remove the one of those 1000 it stored first.

**Reason:** A device code request takes no credential, and the limit for one address (`keys-and-oauth/device-code-address-limit`) does not bound what many addresses send. Refusing requests past a count for every address together would also refuse the owner's `marfa login`, so the oldest code nobody has confirmed makes room instead, and a code the owner has confirmed is never removed this way. A removed code is answered as a code the server never issued: a poll gets `400 invalid_grant`, and the check page does not know its user code.

**Tests:** `compliance/sign-in-door-limits.test.ts › keeps at most 1000 device codes nobody has confirmed, removing the oldest, and keeps a confirmed one`.

### `keys-and-oauth/device-approved`

When a client polls with a device code a person approved, as the code's first poll since or at least the interval after its last poll that was not answered `slow_down`, while the grant the approval made stands, the server MUST answer `200` with an access token for the scopes the person approved.

**Tests:** `compliance/device-grant.test.ts › answers the first poll after the approval, an interval after the last, with an access token for the approved scopes`.

### `keys-and-oauth/device-grant-revoked`

If a client polls with a device code a person approved after the grant the approval made was revoked, then the server MUST answer `400 invalid_grant`.

**Tests:** `compliance/device-grant.test.ts › answers invalid_grant to a poll after the person's grant was revoked between the approval and the poll`.

### `keys-and-oauth/device-spent`

If a client polls with a device code an earlier poll exchanged for an access token, then the server MUST answer `400 invalid_grant`, whatever the time since its previous poll.

**Tests:** `compliance/device-grant.test.ts › answers invalid_grant to a poll of a code a token was already issued for`.

### `keys-and-oauth/device-approval-catch-up`

When a signed-in person approves a device code, the server MUST add to the client's registration the approved scopes it does not hold, and no others, before the device's exchange.

**Reason:** The registration is what a request naming no scope asks for, so what a person approves on a device reaches the client's later requests as an approval in a browser does.

**Tests:** `compliance/signed-in-apps.test.ts › is registered only for what the person approved, which a narrower approval leaves out`, `› is registered for the published scope once the person approves it, and the token carries it`, `› is issued a device code for the type, and is registered for it only once the person approves it`.

### `keys-and-oauth/device-recent-needed`

If a browser session that signed in more than fifteen minutes ago approves a device code with a scope the app's standing consent does not cover, a scope that only reads and `offline_access` included, approves a code whose approval would share a vendor the client does not hold (`keys-and-oauth/app-vendor-same-app`), or approves a code whose approval would approve a redirect URI the owner has not approved for the app, then the server MUST answer `403` with `X-Error-Code` `forbidden` and leave the code pending.

**Reason:** As `keys-and-oauth/consent-recent-needed`, for the device approval page.

**Tests:** `compliance/recent-sign-in-consent.test.ts › refuses a session that signed in more than fifteen minutes ago 403 for a permission, and a fresh session approves the same code`, `› refuses a session that signed in more than fifteen minutes ago 403 for a write, and a fresh session approves the same code`, `› refuses a session that signed in more than fifteen minutes ago 403 for scopes that only read, and a fresh session approves the same code`, `› refuses a browser that approves a device code on a screen left open past fifteen minutes 403, whatever it asks for, and leaves the code pending`, `› shows a device code the app holds that would share a vendor with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed`, `› shows a device code the app holds whose approval would approve a redirect its metadata document added since with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, leaving the code pending, and approves it once confirmed`.

### `keys-and-oauth/device-recent-json`

If a request that `keys-and-oauth/device-recent-needed` refuses does not ask for HTML as `errors/html-page` reads `Accept`, then the server MUST answer the refusal `authentication/recent-refusal` states.

**Reason:** As `keys-and-oauth/consent-recent-json`, for the device approval page.

**Tests:** `compliance/recent-sign-in-consent.test.ts › refuses a browser that approves a device code on a screen left open past fifteen minutes 403, whatever it asks for, and leaves the code pending`.

### `keys-and-oauth/device-recent-page`

If a request that `keys-and-oauth/device-recent-needed` refuses asks for HTML as `errors/html-page` reads `Accept`, then the server MUST answer a page whose Sign In link asks for the sign-in form with `prompt=login` and, after a sign-in, returns the browser to the check page of the same code.

**Reason:** The check page comes first because a code is compared by the browser session that approves it.

**Tests:** `compliance/recent-sign-in-consent.test.ts › offers a device approval posted without script from an old sign-in a Sign In link that returns to the same code, which the owner then approves`.

### `keys-and-oauth/device-recent-held`

When a browser session that signed in more than fifteen minutes ago approves a device code requested without `max_age` with only scopes the app's standing consent covers, whose approval would share no vendor and approve no redirect URI the owner has not approved for the app, the server MUST approve the code.

**Tests:** `compliance/recent-sign-in-consent.test.ts › approves from a session that signed in more than fifteen minutes ago a permission the app was approved for before`, `› approves a device code the app holds that would share a vendor from a fresh session, then one that shares nothing new from an older session with no question`, `compliance/step-up.test.ts › sends a browser that signed in longer ago than max_age to sign in again before it approves the code, and the token the code then issues passes the step-up check`.

### `keys-and-oauth/device-page-confirm`

When a signed-in owner opens `/auth/device/consent` for a code the same browser session confirmed on the check page, requested without `max_age`, whose request names a scope the app's standing consent does not cover, whose approval would share a vendor the client does not hold (`keys-and-oauth/app-vendor-same-app`) or whose approval would approve a redirect URI the owner has not approved for the app, the server MUST answer `200` with the approval screen holding the "Confirm it's you" dialog, whatever the age of the session.

**Tests:** `compliance/recent-sign-in-consent.test.ts › shows a session that signed in more than fifteen minutes ago a request for access the app does not hold, reads included, with the way to confirm it's them`, `› shows a device code the app holds that would share a vendor with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, and approves it once confirmed`, `› shows a device code the app holds whose approval would approve a redirect its metadata document added since with the way to confirm it's them, refuses it 403 from a session that signed in more than fifteen minutes ago, leaving the code pending, and approves it once confirmed`.

### `keys-and-oauth/device-page-held`

When a browser session that signed in more than fifteen minutes ago opens `/auth/device/consent` for a code it confirmed on the check page, requested without `max_age`, whose scopes the app's standing consent covers and whose approval would share no vendor and approve no redirect URI the owner has not approved for the app, the server MUST answer `200` with the approval screen holding no "Confirm it's you" dialog.

**Tests:** `compliance/recent-sign-in-consent.test.ts › shows a session that signed in more than fifteen minutes ago a request the app's standing consent covers, with no question`, `› approves a device code the app holds that would share a vendor from a fresh session, then one that shares nothing new from an older session with no question`.

### `keys-and-oauth/device-client-gone`

If a signed-in person opens the device approval page for a pending code their browser session confirmed on the check page, whose client is no longer registered, then the server MUST answer `400 invalid_client`.

**Tests:** `compliance/oauth-refusals.test.ts › answers 400 invalid_client for a pending code whose client is no longer registered`.

### `keys-and-oauth/device-max-age-invalid`

If `POST /oauth/device-authorization` names a `max_age` that is not a whole number of seconds written in digits alone, or is more than 9223372036854775 seconds, then the server MUST answer `400 invalid_request`.

**Tests:** `compliance/step-up.test.ts › refuses a max_age that is not a whole number of seconds or is too large with 400 invalid_request`.

### `keys-and-oauth/device-max-age-pending`

Where a device code was requested with `max_age`, if a browser session that began more than `max_age` seconds before the code was requested posts a decision on it, then the server MUST leave the code pending.

**Tests:** `compliance/step-up.test.ts › sends a browser that signed in longer ago than max_age to sign in again before it approves the code, and the token the code then issues passes the step-up check`.

## The device check step

A link can carry a code someone else's device shows, so the owner compares the code with the device on the check page before the approval page opens for it. A confirmation holds for one code and one browser session.

### `keys-and-oauth/device-check-link`

When `GET /auth/device` carries a `user_code` and no `error`, the server MUST redirect the browser to `/auth/device/check` with the same `user_code`.

**Reason:** RFC 8628 section 5.4: `verification_uri_complete` carries the code, and anyone can send the owner a link carrying the code of a device they hold, so a link reaches the step that asks the owner to compare and never the approval page.

**Tests:** `compliance/device-grant.test.ts › sends a link carrying the code to the check step, which shows the code to compare`.

### `keys-and-oauth/device-check-page`

While the owner's device code lookups are within their limits (`keys-and-oauth/device-lookup-owner-limit`, `keys-and-oauth/device-lookup-owner-instance-limit`), when a signed-in owner whose browser session meets the code's `max_age` (`keys-and-oauth/device-max-age-sign-in`) and its app's renewal (`mcp/settings-step-up-renewal`) opens `/auth/device/check` with the `user_code` of a pending device code, the server MUST answer `200` with a page that shows the code and asks the owner to confirm it matches the code on the device.

**Tests:** `compliance/device-grant.test.ts › sends a link carrying the code to the check step, which shows the code to compare`.

### `keys-and-oauth/device-check-confirm`

While the owner's device code lookups are within their limits (`keys-and-oauth/device-lookup-owner-limit`, `keys-and-oauth/device-lookup-owner-instance-limit`), when a signed-in owner whose browser session meets the code's `max_age` (`keys-and-oauth/device-max-age-sign-in`) and its app's renewal (`mcp/settings-step-up-renewal`) posts `POST /auth/device/check` with the `user_code` of a pending device code, the server MUST redirect the browser to `/auth/device/consent` with the same `user_code`.

**Tests:** `compliance/device-grant.test.ts › opens the approval page only for the code the owner confirmed, in the browser that confirmed it`.

### `keys-and-oauth/device-entry-to-check`

While the caller's device code lookups are within their limits (`keys-and-oauth/device-lookup-address-limit`, `keys-and-oauth/device-lookup-instance-limit`, `keys-and-oauth/device-lookup-owner-limit`, `keys-and-oauth/device-lookup-owner-instance-limit`), when `POST /auth/device` receives the `user_code` of a pending device code, the server MUST redirect the browser to `/auth/device/check` with the same `user_code`.

**Tests:** `compliance/device-grant.test.ts › sends a typed code to the check step`.

### `keys-and-oauth/device-check-signed-out`

When a browser with no owner session opens `/auth/device/check`, the server MUST send it to `/auth/sign-in` with a `return_to` of the check page for the same `user_code`.

**Tests:** `compliance/device-grant.test.ts › sends a browser with no session to sign in, and back to the check step`.

### `keys-and-oauth/device-check-unknown`

While the owner's device code lookups are within their limits (`keys-and-oauth/device-lookup-owner-limit`, `keys-and-oauth/device-lookup-owner-instance-limit`), if a signed-in owner opens or posts `/auth/device/check` with a `user_code` the server never issued or has removed, then the server MUST redirect the browser to `/auth/device` with `error=invalid_code`.

**Tests:** `compliance/device-grant.test.ts › sends a code it does not know back to the entry page as wrong, and a code it holds as expired as expired`.

### `keys-and-oauth/device-check-expired`

While the owner's device code lookups are within their limits (`keys-and-oauth/device-lookup-owner-limit`, `keys-and-oauth/device-lookup-owner-instance-limit`), if a signed-in owner opens or posts `/auth/device/check` with the `user_code` of a device code the server holds as expired, then the server MUST redirect the browser to `/auth/device` with `error=expired_code`.

**Tests:** `compliance/device-grant.test.ts › sends a code it does not know back to the entry page as wrong, and a code it holds as expired as expired`.

### `keys-and-oauth/device-consent-unchecked`

If a signed-in owner opens `/auth/device/consent` for a code their browser session has not confirmed on the check page, then the server MUST redirect the browser to `/auth/device/check` with the same `user_code`.

**Reason:** The approval page opens only once the owner has compared the code, so a link to it cannot skip the check. A confirmation is held by the server for the one code and the one browser session that made it, so confirming one code opens no other, and neither a link nor a page can carry a confirmation to another browser.

**Tests:** `compliance/device-grant.test.ts › opens the approval page only for the code the owner confirmed, in the browser that confirmed it`.

### `keys-and-oauth/device-decision-unchecked`

If a signed-in owner posts a decision to `POST /auth/device/consent` on a code their browser session has not confirmed on the check page, then the server MUST redirect the browser to `/auth/device/check` with the same `user_code`.

**Reason:** A form someone else wrote, or a decision posted without the approval page, cannot approve a code the owner did not compare. A confirmation holds only for its own code and its own browser session (`keys-and-oauth/device-consent-unchecked`).

**Tests:** `compliance/device-grant.test.ts › opens the approval page only for the code the owner confirmed, in the browser that confirmed it`.

### `keys-and-oauth/device-decision-unchecked-pending`

If a signed-in owner posts a decision to `POST /auth/device/consent` on a pending device code their browser session has not confirmed on the check page, then the server MUST leave the code pending.

**Tests:** `compliance/device-grant.test.ts › opens the approval page only for the code the owner confirmed, in the browser that confirmed it`, `› ends a browser's confirmation when another browser session confirms the same code`.

### `keys-and-oauth/device-check-replaced`

When a signed-in owner confirms a device code on the check page, the server MUST end every confirmation of that code by another browser session.

**Reason:** One browser session at a time holds a code's confirmation, so the approval page opens only in the browser that compared the code last.

**Tests:** `compliance/device-grant.test.ts › ends a browser's confirmation when another browser session confirms the same code`.

### `keys-and-oauth/device-check-confirm-again`

When the owner confirms it's them in a browser session that has confirmed a device code on the check page, the server MUST keep that confirmation for the browser session that confirming it's them opens.

**Reason:** Confirming it's them on the approval page replaces the browser session, and the owner should not have to compare the code again.

**Tests:** `compliance/device-grant.test.ts › keeps a confirmed code when the owner confirms it's them`.

### `keys-and-oauth/device-max-age-sign-in`

While the owner's device code lookups are within their limits (`keys-and-oauth/device-lookup-owner-limit`, `keys-and-oauth/device-lookup-owner-instance-limit`), where a device code was requested with `max_age`, if a browser session that began more than `max_age` seconds before the code was requested opens `/auth/device/check` for the pending code or posts to it, then the server MUST send the browser to `/auth/sign-in` with `prompt=login` and a `return_to` of the code's check page.

**Reason:** OpenID Connect Core section 3.1.2.1 and RFC 9470 section 4, with the device authorization request as the authorization request: a device asks for a fresh sign-in this way to meet `keys-and-oauth/step-up-challenge`. `max_age=0` asks for a sign-in made after the code was requested. Such a session cannot confirm the code, so the approval page sends it to the check page (`keys-and-oauth/device-consent-unchecked`).

**Tests:** `compliance/step-up.test.ts › sends a browser that signed in longer ago than max_age to sign in again before it approves the code, and the token the code then issues passes the step-up check`, `› sends a browser that signed in before the code was asked for to sign in again under max_age=0, and approves from a sign-in made after it`.

## The sign-in surface

### `keys-and-oauth/browser-origin`

If `POST /auth/sign-in`, `POST /auth/device`, `POST /auth/device/check`, `POST /auth/device/consent` or `POST /auth/consent` receives a form whose `Origin`, or `Referer` where it carries no `Origin`, is not the issuer's origin, then the server MUST answer `403 forbidden` before it reads the form, whether that origin is one `cors_origins` names, another of the instance's `addresses`, an approved web page's origin or `null`.

**Reason:** A form posted under the owner's cookie acts as the owner, and the owner signs in only at the sign-in address. `cors_origins` and an approval let a web page call the instance with the credential it holds, never with the owner's browser session.

**Tests:** `compliance/sign-in-surface.test.ts › refuses a form post from an origin it does not trust, on every browser door`, `compliance/web-page-origin.test.ts › trusts only the sign-in address on the browser forms and at sign-in, refusing a configured origin, another address and an approved page`.

### `keys-and-oauth/browser-no-origin`

When a form post to `POST /auth/device`, `POST /auth/device/check`, `POST /auth/device/consent` or `POST /auth/consent` carries neither `Origin` nor `Referer`, the server MUST answer it as that operation answers a form rather than refuse it for its origin.

**Tests:** `compliance/sign-in-surface.test.ts › refuses a form post from an origin it does not trust, on every browser door`.

### `keys-and-oauth/return-to-elsewhere`

When the sign-in page or the sign-in form receives a `return_to` that a browser would resolve to another origin, or to a path a browser reads as another host, the server MUST use `/` in its place.

**Tests:** `compliance/sign-in-surface.test.ts › sends a signed-in browser only to a path on the instance`.

### `keys-and-oauth/return-to-kept`

When the sign-in form receives a `return_to` that resolves to a path on the instance, the server MUST redirect to its path, query and fragment.

**Tests:** `compliance/sign-in-surface.test.ts › sends a signed-in browser only to a path on the instance`.

### `keys-and-oauth/sign-in-address-limit`

If one address has made ten counted password sign-in attempts at one username in fifteen minutes, then the server MUST refuse its next attempt at that username with the redirect `keys-and-oauth/sign-in-form-limit` states, before it judges the password.

**Reason:** The refusal comes before the password is judged, so it cannot tell anyone whether the password was right.

**Tests:** `compliance/sign-in-surface.test.ts › holds one address to ten attempts at one username, and leaves the owner signing in from another`.

### `keys-and-oauth/sign-in-address-usernames-limit`

If one address has made thirty counted password sign-in attempts in fifteen minutes, at any usernames, then the server MUST refuse its next attempt at any username with the redirect `keys-and-oauth/sign-in-form-limit` states, before it judges the password.

**Reason:** An address cannot spread its attempts over many usernames, and the count is the same whether or not a username is the owner's (`keys-and-oauth/sign-in-limits-alike`).

**Tests:** `compliance/sign-in-door-limits.test.ts › answers password sign-ins at any username alike, the owner's among them, until the address's limit refuses them all`.

### `keys-and-oauth/sign-in-form-limit`

If a password sign-in limit or the queue `keys-and-oauth/sign-in-decoy-queue` names refuses the sign-in form's attempt, then the server MUST redirect `302` to `/auth/sign-in` with `error=too_many_attempts`.

**Tests:** `compliance/sign-in-surface.test.ts › holds one address to ten attempts at one username, and leaves the owner signing in from another`, `compliance/sign-in-queue.test.ts › refuses a sign-in with a wait once the queue of waiting checks is full, at any username, and answers one alone as wrong credentials`.

### `keys-and-oauth/sign-in-form-limit-cookie`

If a password sign-in limit refuses the sign-in form's attempt, then the server MUST set no session cookie.

**Tests:** `compliance/sign-in-surface.test.ts › holds one address to ten attempts at one username, and leaves the owner signing in from another`.

### `keys-and-oauth/sign-in-form-limit-wait`

If a password sign-in limit refuses the sign-in form's attempt, then the server MUST redirect with `retry_after_seconds` holding the whole seconds, from 1 to 86400, until another attempt will be allowed, which is the latest end among the sign-in limits that are spent.

**Reason:** The sign-in page tells the owner how long to wait. The address limit and the limit every address shares end at different times, and an address that has spent both is refused again at the end of the shorter wait.

**Tests:** `compliance/sign-in-surface.test.ts › holds one address to ten attempts at one username, and leaves the owner signing in from another`, `compliance/sign-in-limits.test.ts › holds every address together to a hundred attempts in an hour, counting none an address made past its own limit`.

### `keys-and-oauth/sign-in-form-queue-wait`

If the queue `keys-and-oauth/sign-in-decoy-queue` names refuses the sign-in form's attempt, then the server MUST redirect with a `retry_after_seconds` of at least 1.

**Reason:** No limit is spent, so the wait is not the end of one: a full queue clears as the checks it holds finish, and the page still tells the owner to wait before trying again.

**Tests:** `compliance/sign-in-queue.test.ts › refuses a sign-in with a wait once the queue of waiting checks is full, at any username, and answers one alone as wrong credentials`.

### `keys-and-oauth/sign-in-lockout-page`

While an instance has an owner, when `GET /auth/sign-in` carries `error=too_many_attempts` and a `retry_after_seconds` of whole seconds from 1 to 86400, the server MUST answer a page that states the wait in whole minutes, rounded up.

**Reason:** A fixed number of minutes would be wrong for one of the two limits. Where the owner has a passkey, the page says it still signs in, because a password lock does not close it (`authentication/passkey-password-lock`, `authentication/passkey-wait-line`).

**Tests:** `compliance/sign-in-surface.test.ts › tells a locked-out person how long to wait, in whole minutes rounded up, and names no passkey when the owner has none`.

### `keys-and-oauth/sign-in-only-wrong-counted`

When a password sign-in attempt, or a password sent to `POST /auth/confirm`, proves to be the right password and signs the owner in or confirms the session, the server MUST leave it counted in none of the password sign-in limits.

**Reason:** Only wrong passwords are counted, so the owner's own sign-ins and confirmations spend nothing. Each attempt is counted when it arrives and taken back once its password proves right, so attempts sent together are all held to the limits.

**Tests:** `compliance/sign-in-limits.test.ts › counts only wrong passwords, so the owner's own sign-ins and confirmations spend nothing`.

### `keys-and-oauth/sign-in-account-limit`

If every address together has made a hundred counted password sign-in attempts in an hour without a known device cookie, at any usernames, then the server MUST refuse the next such attempt from any address with the redirect `keys-and-oauth/sign-in-form-limit` states, unless the owner's share (`keys-and-oauth/sign-in-owners-share`) signs it in.

**Reason:** An attempt one address makes past its own limit is not counted here, so one guessing address cannot fill it. The count is the same whatever username an attempt names (`keys-and-oauth/sign-in-limits-alike`), and a known device (`keys-and-oauth/sign-in-known-device`) and a passkey still sign the owner in while it is spent.

**Tests:** `compliance/sign-in-limits.test.ts › holds every address together to a hundred attempts in an hour, counting none an address made past its own limit`, `› holds attempts at every username together to the same hundred, and the owner's right password still signs in`.

### `keys-and-oauth/sign-in-owners-share`

While the limit every address shares (`keys-and-oauth/sign-in-account-limit`) is spent, when a password sign-in without a known device cookie names the owner's username and the right password, and fewer than a hundred attempts at the owner's username without a known device cookie have been counted in the hour, the server MUST sign the owner in.

**Reason:** The owner's right password keeps a share of its own, so the owner can sign in from a new browser while the limit every address shares is spent. While that limit is spent, an attempt that cannot sign the owner in has no password checked: it waits in its username's own queue (`keys-and-oauth/sign-in-decoy-queue`) as long as a checked attempt does and is answered as a wrong password is, so it takes no place from an attempt at the owner's username.

**Tests:** `compliance/sign-in-limits.test.ts › holds attempts at every username together to the same hundred, and the owner's right password still signs in`.

### `keys-and-oauth/sign-in-owners-username-limit`

If a hundred passwords for the owner without a known device cookie have been counted in an hour, counting password sign-in attempts at the owner's username and passwords sent to `POST /auth/confirm`, `POST /auth/owner/password` and `PUT /owner/password`, then the server MUST answer and count the next password sign-in attempt at the owner's username without a known device cookie that has the right password as it answers and counts the same attempt with a wrong password.

**Reason:** Every password tried for the owner from a browser the server does not know stays within one hundred an hour, whichever door it comes by (`authentication/password-credential-limit`). A password past that count is not checked, and is answered, counted and recorded as a wrong one, so neither the answer nor a later answer shows whether it was right.

**Tests:** `compliance/sign-in-limits.test.ts › answers the owner's right password as a wrong one once a hundred attempts at the owner's username are counted in an hour`, `› counts the owner's right password as a wrong one once a hundred attempts at the owner's username are counted in an hour`, `compliance/owner-password.test.ts › counts the passwords the doors that need the owner's credential judge in the hundred an hour at the owner's username`.

### `keys-and-oauth/sign-in-device-cookie`

When a password sign-in, a password sent to `POST /auth/confirm` or a password change at `POST /auth/owner/password` succeeds, the server MUST set a device cookie, named `__Host-marfa_device` over HTTPS and `marfa_device` on this machine, with `HttpOnly`, `SameSite=Lax` and a `Max-Age` of 400 days, that holds only a random id, the time it was set and a signature from the instance's secret.

**Reason:** The cookie marks a browser the right password has signed in from, and names no person.

**Tests:** `compliance/sign-in-limits.test.ts › keeps a known device signing in while strangers are limited`, `› forgets every other known device when the password is changed`.

### `keys-and-oauth/sign-in-known-device`

While the limit on attempts without a known device cookie (`keys-and-oauth/sign-in-account-limit`) is spent, when a password sign-in carries a device cookie the server set for the current credentials within the last 400 days, the server MUST NOT refuse the attempt for that limit.

**Reason:** A known device keeps signing in while strangers are limited, so that limit cannot hold the owner out.

**Tests:** `compliance/sign-in-limits.test.ts › keeps a known device signing in while strangers are limited`.

### `keys-and-oauth/sign-in-known-device-limit`

If one device cookie has made ten counted password sign-in attempts in fifteen minutes, then the server MUST refuse its next attempt with the redirect `keys-and-oauth/sign-in-form-limit` states, before it judges the password.

**Tests:** `compliance/sign-in-limits.test.ts › holds a known device to ten wrong passwords across addresses`.

### `keys-and-oauth/sign-in-known-devices-limit`

If every device cookie together has made a hundred counted password sign-in attempts in an hour, then the server MUST refuse the next attempt that carries a device cookie with the redirect `keys-and-oauth/sign-in-form-limit` states, before it judges the password.

**Reason:** A device cookie only lifts the limit without a known device cookie for a browser the password signed in from, so many cookies together are held to the same hundred as every address without one.

**Tests:** `compliance/sign-in-limits.test.ts › holds every known device together to a hundred wrong passwords an hour`.

### `keys-and-oauth/sign-in-device-reset`

When the owner's password is recovered or changed, the server MUST count each later password sign-in that carries a device cookie set before the recovery or the change as one with no device cookie.

**Reason:** A device cookie is signed for the owner's credentials as they stand, and a recovery or a change renews them, so a recovery leaves no browser known and a change leaves known only the browser that made it (`keys-and-oauth/sign-in-device-cookie`).

**Tests:** `compliance/sign-in-limits.test.ts › forgets every known device when the password is recovered`, `› forgets every other known device when the password is changed`.

### `keys-and-oauth/sign-in-unknown-device`

If a password sign-in carries a device cookie the server did not sign, or set more than 400 days ago, then the server MUST count the attempt as one with no device cookie.

**Tests:** `compliance/sign-in-limits.test.ts › keeps a known device signing in while strangers are limited`.

### `keys-and-oauth/device-cookie-not-a-session`

If a request carries a device cookie and no session, then the server MUST answer it as a request with no credential.

**Reason:** The device cookie only changes how sign-in attempts are counted, and proves nothing about who sent the request.

**Tests:** `compliance/sign-in-limits.test.ts › keeps a known device signing in while strangers are limited`.

### `keys-and-oauth/sign-in-other-address`

When one address is held to its sign-in limit, the server MUST still answer a sign-in from another address on the password.

**Tests:** `compliance/sign-in-surface.test.ts › holds one address to ten attempts at one username, and leaves the owner signing in from another`.

### `keys-and-oauth/address-ipv6`

The server MUST count an IPv6 address by its /64 for the password sign-in limits.

**Tests:** `compliance/sign-in-limits.test.ts › counts an IPv6 address as its /64`.

### `keys-and-oauth/sign-in-limits-alike`

When a password sign-in that carries no known device cookie names a username that is not the owner's, the server MUST answer it with the redirect, its `error` and its `retry_after_seconds` included, that it would answer the same attempt at the owner's username with a wrong password.

**Reason:** A wrong username and a wrong password are both answered with `error=invalid_credentials`, so no limit may tell them apart and say which username holds the account, before or after the owner changes the password.

**Tests:** `compliance/sign-in-door-limits.test.ts › answers password sign-ins at any username alike, the owner's among them, until the address's limit refuses them all`, `compliance/sign-in-limits.test.ts › answers an address that spent its attempts at two usernames alike after the password is changed`.

### `keys-and-oauth/sign-in-username-malformed`

When a password sign-in names a username that no owner can have, such as the owner's email address, a name with a space or a name of 65 characters, the server MUST answer, count and record it as it answers, counts and records the same attempt at a username that is not the owner's.

**Reason:** Telling a malformed username from a wrong one would tell a person typing the owner's email into the field that it is no username here, and would show a client which names to try.

**Tests:** `compliance/sign-in-limits.test.ts › answers a name that cannot be a username, and the owner's email, as a wrong username, and counts each at its address`.

### `keys-and-oauth/sign-in-username-trimmed`

When a password sign-in names the owner's username in capital letters or with spaces at each end, and sends the right password, the server MUST sign the owner in.

**Reason:** A username is stored and matched in lowercase and trimmed, so a phone's capitalization or a pasted space does not lock the owner out.

**Tests:** `compliance/sign-in-limits.test.ts › answers a name that cannot be a username, and the owner's email, as a wrong username, and counts each at its address`.

### `keys-and-oauth/sign-in-decoy-queue`

If the queue a password sign-in that carries no known device cookie waits in for its password check is full, then the server MUST refuse the sign-in with the redirect `keys-and-oauth/sign-in-form-limit` states, whatever username it names.

**Reason:** Such sign-ins share one queue while the limit every address shares (`keys-and-oauth/sign-in-account-limit`) has room, and after that each username has a queue of its own of the same size. A sign-in at a username with no account still does the work of a password check. Each turn in these queues, whether its password is checked or not, lasts and is answered at the same length of time from when it began, longer than a check almost always takes, or when its check ends if that is later. So neither its time nor its queue tells it from a wrong password, and sign-ins at other usernames take no place from the owner's. The owner's own checks, from a known device or a browser session, wait in a queue of their own, so these can never hold them up. A client relies on the queue being bounded and on the refusal, not on its size.

**Tests:** `compliance/sign-in-queue.test.ts › refuses a sign-in with a wait once the queue of waiting checks is full, at any username, and answers one alone as wrong credentials`, `› refuses sign-ins at one username with a wait past the hour every address shares, and turns away at once those its queue has no place for`.

### `keys-and-oauth/register-address-limit`

Where `rate_limit_enabled` is `true`, if one address has sent ten `POST /oauth/register` requests in a minute, then the server MUST answer its next one `429` with `Retry-After`.

**Reason:** Registration needs no credential, and each one stores a client.

**Tests:** `compliance/sign-in-door-limits.test.ts › answers the eleventh client registration from one address in a minute 429`.

### `keys-and-oauth/device-code-address-limit`

Where `rate_limit_enabled` is `true`, if one address has sent thirty `POST /oauth/device-authorization` requests in a minute, then the server MUST answer its next one `429` with `Retry-After`.

**Reason:** A device code request needs no credential, and each one stores a code a person may be asked to type.

**Tests:** `compliance/sign-in-door-limits.test.ts › answers the thirty-first device code from one address in a minute 429`.

### `keys-and-oauth/client-document-limits`

If one address has made ten requests in a minute without the owner's live browser session that fetch a client ID metadata document, or every address together thirty, then the server MUST NOT fetch the document for the next such request.

**Reason:** Each request makes the server fetch from an address the caller names, so the count holds what one caller can make the server send.

**Tests:** `compliance/client-document-limits.test.ts › holds one address to ten fetches a minute and every address together to thirty`.

### `keys-and-oauth/client-document-owner-share`

While the client document limits (`keys-and-oauth/client-document-limits`) are spent, when an authorization request that carries the owner's live browser session names a client ID metadata document the server has no fresh copy of, the server MUST fetch the document.

**Reason:** The owner's own requests have a share of fetches of their own, so an app the owner is connecting is read while the limits every address shares are spent.

**Tests:** `compliance/client-document-limits.test.ts › fetches for the owner's signed-in request while strangers keep every address's fetches spent`.

### `keys-and-oauth/client-document-owner-limit`

If authorization requests that carry the owner's live browser session have made ten fetches of client ID metadata documents in a minute, then the server MUST NOT fetch the document for the next such request.

**Reason:** The owner's share adds at most ten fetches a minute to the thirty callers without a session can make the server send.

**Tests:** `compliance/client-document-limits.test.ts › holds the owner's signed-in requests to ten fetches a minute of their own`.

### `keys-and-oauth/client-document-limit-answer`

If a client document limit keeps the server from fetching a client's metadata document, then the server MUST answer the request as it would with the copy it keeps of that client, or, with none kept, refuse it with `temporarily_unavailable`, except where `keys-and-oauth/client-document-sign-in-first` applies.

**Tests:** `compliance/client-document-limits.test.ts › holds one address to ten fetches a minute and every address together to thirty`.

### `keys-and-oauth/client-document-sign-in-first`

If a client document limit keeps the server from fetching a client's metadata document for an authorization request that carries no browser session and does not ask for `prompt=none`, and the server keeps no copy of that client, then the server MUST redirect the browser to the sign-in page with the authorization request as its `return_to`.

**Reason:** Once the owner signs in, the same request carries the session and uses the owner's own share of fetches (`keys-and-oauth/client-document-owner-share`). A fetch that fails because the client's host does not answer, or because every fetch is already running, is no limit: signing in would not change it, so the request is refused with `temporarily_unavailable` instead.

**Tests:** `compliance/client-document-limits.test.ts › sends a signed-out browser to sign in first, and the request then fetches with the owner's share`, `› answers a signed-out browser as before when the client's host does not answer or every fetch is in use`.

### `keys-and-oauth/device-lookup-address-limit`

If one address has made ten device code lookups on the entry form without the owner's live browser session in fifteen minutes, then the server MUST redirect its next lookup without that authority with `error=too_many_attempts` before the code is looked up.

**Tests:** `compliance/sign-in-surface.test.ts › limits anonymous device code entry per address and the owner's checks per owner`.

### `keys-and-oauth/device-lookup-wait`

If a device code lookup is refused by a device lookup limit, then the server MUST redirect with `retry_after_seconds` holding the whole seconds, from 1 to 86400, until another lookup will be allowed, which is the latest end among the device lookup limits that are spent.

**Reason:** The anonymous address limit, the anonymous instance limit and the two owner limits each end at their own time, and a lookup refused by one can meet another that is spent for longer, so the page can say how long to wait only if the redirect names the later end.

**Tests:** `compliance/sign-in-surface.test.ts › limits anonymous device code entry per address and the owner's checks per owner`, `compliance/device-owner-limits.test.ts › shares ten lookups across owner sessions, addresses and routes`, `compliance/sign-in-limits.test.ts › names the later end when a lookup meets a spent address limit and a spent instance limit`.

### `keys-and-oauth/device-lookup-page`

When `GET /auth/device` carries `error=too_many_attempts` and a `retry_after_seconds` of whole seconds from 1 to 86400, the server MUST answer a page that states the wait in whole minutes, rounded up.

**Tests:** `compliance/sign-in-surface.test.ts › tells a person who has tried too many device codes how long to wait, in whole minutes rounded up`.

### `keys-and-oauth/device-code-not-right`

When `GET /auth/device` carries `error=invalid_code`, the server MUST answer a page saying the code isn't right or has expired, and to check the device.

**Reason:** The server removes a device code once it has expired, when the device next asks for a token, so a code that has expired and been removed reads as one the server never issued. The page cannot tell the two apart, so it names both.

**Tests:** `compliance/sign-in-surface.test.ts › says an unknown code as wrong or expired, and a code the server holds as expired as expired`.

### `keys-and-oauth/device-code-expired`

When `GET /auth/device` carries `error=expired_code`, the server MUST answer a page saying the code has expired and to start again on the device.

**Reason:** Checking what was typed cannot put an expired code right, so the page sends the person back to the device and not to the keyboard. The server answers this only while it still holds the expired code. A code can also end while the person claims a new instance on the way to approving it.

**Tests:** `compliance/sign-in-surface.test.ts › says an unknown code as wrong or expired, and a code the server holds as expired as expired`, `compliance/claim-from-app.test.ts › says to start again on the device when the device code ended during setup`.

### `keys-and-oauth/device-code-lifetime`

The server MUST say, on the page where a device code is typed, that a code lasts 10 minutes, the `expires_in` of 600 it issues them with.

**Tests:** `compliance/sign-in-surface.test.ts › says how long codes last`.

### `keys-and-oauth/device-page-code`

When `GET /auth/device` carries a `user_code` and an `error`, the server MUST answer a page whose code field holds the `user_code`.

**Reason:** The person sees what they typed beside what was wrong with it. A `user_code` with no `error` goes to the check step instead (`keys-and-oauth/device-check-link`).

**Tests:** `compliance/sign-in-door-limits.test.ts › fills the device page's code field with the user_code it is sent back with`.

### `keys-and-oauth/device-lookup-instance-limit`

If every address together has made a hundred counted device code lookups without the owner's live browser session in fifteen minutes, then the server MUST redirect the next lookup without that authority from any address with `error=too_many_attempts` before the code is looked up.

**Reason:** A sweep tries each code once, so a count per code never fires. A lookup one address makes past its own limit is not counted here.

**Tests:** `compliance/sign-in-limits.test.ts › hold every address together to a hundred in fifteen minutes, counting none an address made past its own limit`.

### `keys-and-oauth/device-lookup-owner-lane`

When a caller with a verified, live browser session of the claimed owner looks a device code up on the entry form, the check page or its confirmation, the server MUST count the lookup in an owner lane independent of the anonymous address and instance limits.

**Reason:** Anonymous callers cannot close the owner's device approval path by spending its address or instance allowance.

**Tests:** `compliance/device-owner-limits.test.ts › admits owner entry and checks and exchanges the grant after anonymous address and aggregate exhaustion`.

### `keys-and-oauth/device-lookup-owner-limit`

If the claimed owner has made ten counted device code lookups in fifteen minutes, across browser sessions, addresses, the entry form, the check page and its confirmation, then the server MUST redirect the owner's next lookup with `error=too_many_attempts` before the code is looked up.

**Tests:** `compliance/device-owner-limits.test.ts › shares ten lookups across owner sessions, addresses and routes`.

### `keys-and-oauth/device-lookup-owner-instance-limit`

If the owner lane has made a hundred counted device code lookups in fifteen minutes, excluding lookups refused by the owner's own limit, then the server MUST redirect the next owner lookup with `error=too_many_attempts` before the code is looked up.

**Reason:** Both lanes have a collective bound, even though one claimed owner reaches the per-owner bound first.

**Tests:** `compliance/device-owner-limits.test.ts › holds the owner lane aggregate to its limit and resets its fifteen-minute window`.

### `keys-and-oauth/device-lookup-owner-proof`

If a device code lookup carries only an unverified, expired or revoked owner cookie, an ordinary key or an OAuth access token, including a bearer beside a live owner cookie, then the server MUST NOT count it in the owner lane.

**Tests:** `compliance/device-owner-limits.test.ts › keeps a %s cookie in the anonymous lane`, `› admits owner entry and checks and exchanges the grant after anonymous address and aggregate exhaustion`.

### `keys-and-oauth/device-lookup-owner-concurrent`

When concurrent device code lookups use the owner's live browser session, the server MUST admit no more lookups than remain in the owner's fifteen-minute allowance.

**Tests:** `compliance/device-owner-limits.test.ts › shares ten lookups across owner sessions, addresses and routes`.

### `keys-and-oauth/device-lookup-owner-window`

When an owner's device code lookup window or the owner lane's collective window reaches fifteen minutes, the server MUST count its next lookup in a fresh window.

**Tests:** `compliance/device-owner-limits.test.ts › shares ten lookups across owner sessions, addresses and routes`, `› holds the owner lane aggregate to its limit and resets its fifteen-minute window`.

## Password sign-in

`POST /auth/sign-in` takes only the sign-in page's form, which it answers with a redirect.

### `keys-and-oauth/password-sign-in-answer`

When `POST /auth/sign-in` sends, as the sign-in page's form, the owner's `username` and `password` and signs the owner in, the server MUST answer `302` and set the owner's session cookie, `HttpOnly` and `SameSite=Lax`.

**Reason:** The session it opens is listed at `GET /owner/sign-ins`.

**Tests:** `compliance/sign-in-surface.test.ts › answers a password sign-in sent as the form with a redirect, and its session cookie`.

### `keys-and-oauth/password-sign-in-form-only`

If `POST /auth/sign-in` sends a body that is not the sign-in page's form, then the server MUST answer `400 validation_error`.

**Reason:** The owner's password is taken only from the page's form, so a JSON body is refused as any body a form door does not take is.

**Tests:** `compliance/sign-in-surface.test.ts › refuses a password sign-in sent as anything but the form, and signs in with the form`.

### `keys-and-oauth/password-sign-in-form-only-cookie`

If `POST /auth/sign-in` sends a body that is not the sign-in page's form, then the server MUST set no cookie.

**Tests:** `compliance/sign-in-surface.test.ts › refuses a password sign-in sent as anything but the form, and signs in with the form`.

### `keys-and-oauth/password-sign-in-refused`

If the sign-in form names a username or a password that is wrong, then the server MUST redirect `302` to `/auth/sign-in` with `error=invalid_credentials`.

**Tests:** `compliance/sign-in-surface.test.ts › answers a wrong password with a redirect that names invalid_credentials, and sets no cookie`.

### `keys-and-oauth/session-cookie-name`

Where the sign-in address is plain HTTP on this machine, the server MUST name the owner's session cookie `marfa_session`.

**Reason:** A browser takes a `__Host-` cookie only over HTTPS.

**Tests:** `compliance/sign-in-surface.test.ts › answers a password sign-in sent as the form with a redirect, and its session cookie`.

### `keys-and-oauth/session-cookie-https`

Where the sign-in address is HTTPS, the server MUST set the owner's session cookie as `__Host-marfa_session`, with `Secure`, `Path=/` and no `Domain`.

**Reason:** The prefix binds the cookie to the instance's host, so no other host under the same domain can set or read it.

**Tests:** `compliance/session-cookie-https.test.ts › is __Host-marfa_session, Secure, on path / and with no Domain`.

### `keys-and-oauth/session-renewal-not-on-error`

If the server answers a request that would renew a browser session with a `5xx` status, then the server MUST NOT send the renewal cookie.

**Reason:** The request may not have done what it set out to do, and a renewal on it would keep a session alive on the strength of a failure.

**Tests:** `compliance/owner-sign-ins.test.ts › records a use and sends no cookie with a 5xx answer, and sends it once the same request answers`.

### `keys-and-oauth/session-cookie-other-name`

If a request carries a live browser session's token under a cookie name other than the one the sign-in address calls for, then the server MUST answer the request as one that carries no session.

**Tests:** `compliance/session-cookie-https.test.ts › signs no one in when its token comes under the name a plain HTTP address uses`.

### `keys-and-oauth/sign-in-unsaid-origin`

If `POST /auth/sign-in` or `POST /auth/passkeys/sign-in` carries neither `Origin` nor `Referer`, then the server MUST answer `403 forbidden`.

**Reason:** A door that opens a browser session takes a post only from a page it trusts, so a post that does not say where it came from is refused.

**Tests:** `compliance/sign-in-surface.test.ts › refuses a sign-in that says neither Origin nor Referer, and sets no cookie`, `compliance/passkeys.test.ts › refuses a passkey sign-in that says neither Origin nor Referer, and opens no session`.

### `keys-and-oauth/sign-out-answer`

When `POST /auth/sign-out` ends the browser session for a request with no `Accept` that names `text/html` ahead of any `application/json`, the server MUST answer `200` with only `{"ok": true}`.

**Tests:** `compliance/sign-in-surface.test.ts › answers a sign-out with only ok, and ends the session cookie`.

### `keys-and-oauth/sign-out-page`

When `POST /auth/sign-out` ends the browser session for a request whose `Accept` names `text/html` and does not name `application/json` before it, the server MUST answer `200` with an HTML page that says the owner is signed out and links to `/auth/sign-in`.

**Reason:** The sign-out button is a form that works without script, and a browser shows what the form is answered with.

**Tests:** `compliance/sign-in-surface.test.ts › answers a sign-out from a page with a page that says so, and ends the session cookie`.

### `keys-and-oauth/library-origin`

If `POST /auth/sign-in` or `POST /auth/passkeys/sign-in/options` carries an `Origin` that is not the issuer's origin, then the server MUST answer `403`, whether that origin is one `cors_origins` names, another of the instance's `addresses` or an approved web page's origin.

**Reason:** A sign-in sets the owner's session cookie, so it trusts only the sign-in address, and no setting or approval widens that.

**Tests:** `compliance/web-page-origin.test.ts › trusts only the sign-in address on the browser forms and at sign-in, refusing a configured origin, another address and an approved page`.

## What the sign-in pages say

### `keys-and-oauth/app-verified`

Where an app's client ID is the `https` address of a client ID metadata document at a domain name, every redirect URI in the server's copy of that document is `https` on the client ID's origin, and the server fetched that copy within the last 24 hours, when the consent screen, the sign-in page or the setup code page names the app and the request that page leads to uses one of those redirect URIs, the server MUST mark it with the words `Verified website: ` and the client ID's host, an internationalized name in its `xn--` form, followed by a colon and the port where the port is not 443.

**Reason:** Whoever publishes on that website published this name and receives the answer to the request. The mark does not say which program on the owner's computer asked, nor that the website is one person's.

**Tests:** `compliance/unverified-apps.test.ts › is verified for its website on the consent page and the sign-in page when its document and every redirect are on that website`, `› loses the mark once its document was fetched more than a day ago and its website no longer answers`, `compliance/claim-from-app.test.ts › names an app verified for its website when its document and every redirect are on that website`.

### `keys-and-oauth/app-verified-redirects`

If the server's copy of an app's client ID metadata document lists a redirect URI that is not `https` on the client ID's origin, port included, then the server MUST NOT mark the app as verified.

**Reason:** Any program on a computer can take an answer sent to the loopback or to a private-use scheme, and another host or port can belong to someone else.

**Tests:** `compliance/unverified-apps.test.ts › is unverified when its document also lists a redirect %s`.

### `keys-and-oauth/app-verified-old-copy`

If the server fetched its copy of an app's client ID metadata document more than 24 hours ago, then the server MUST NOT mark the app as verified.

**Reason:** An app keeps working from an old copy while its website does not answer, but the copy no longer shows what the website publishes, or whose it is.

**Tests:** `compliance/unverified-apps.test.ts › loses the mark once its document was fetched more than a day ago and its website no longer answers`.

### `keys-and-oauth/app-mark-apart`

When a page marks an app as verified or unverified, the server MUST show the mark on a line of its own that holds no part of the app's name.

**Reason:** An app picks its own name, which can hold the words of the mark.

**Tests:** `compliance/unverified-apps.test.ts › cannot write the mark itself, whatever name it picks`.

### `keys-and-oauth/app-sends-back`

When the consent screen, the sign-in page or the setup code page marks an app as unverified, the server MUST say beside the mark where the request's own redirect URI sends the person: an app on this device for one on the loopback or in a private-use scheme, and otherwise the redirect URI's host, followed by a colon and the port where the port is not 443.

**Reason:** An app can list a website it has nothing to do with, so only the redirect URI this request uses says who receives the answer.

**Tests:** `compliance/unverified-apps.test.ts › is said to send the person where this request goes, not to a website it also lists`, `› is marked unverified on the consent page, with where the request sends the person`, `› is marked unverified on the sign-in page, with where the request sends the person`, `compliance/claim-from-app.test.ts › names an unverified app with where it sends the person back to, an app on this device included`.

### `keys-and-oauth/app-other-places`

When the consent screen or the device approval page marks as unverified a native app that has a client ID metadata document or is registered for the authorization code grant, the server MUST name on it, apart from the mark, each place other than where the request's own redirect URI sends the person that a redirect URI the app registered sends them to, in the form `keys-and-oauth/app-sends-back` gives a place.

**Reason:** An approval covers every redirect URI the app registered (`keys-and-oauth/consent-new-redirect`), so a place left out could receive a later answer without the owner having seen it. An app that registered itself without the authorization code grant can never ask to be answered at one, but a document can add the grant later, under the same approval. A web client's are all named by `keys-and-oauth/consent-names-page` and `keys-and-oauth/device-names-page`.

**Tests:** `compliance/unverified-apps.test.ts › is said to have every other place its approval covers, each once, on the consent page and the device approval page`, `› is said to have no place on the device approval page when it registered itself without the authorization code grant`.

### `keys-and-oauth/app-verified-not-reviewed`

When the consent screen marks an app as verified, the server MUST say on it that the app's name comes from the website and that Marfa has not reviewed the app.

**Tests:** `compliance/unverified-apps.test.ts › is verified for its website on the consent page and the sign-in page when its document and every redirect are on that website`.

### `keys-and-oauth/caution-consent`

When the consent screen names an app that `keys-and-oauth/app-verified` does not mark as verified, the server MUST mark it with the words `Unverified: any app can use this name.`

**Reason:** Registration needs no credential, so any program can pick any name.

**Tests:** `compliance/unverified-apps.test.ts › is marked unverified on the consent page, with where the request sends the person`, `› is unverified when it registered itself, though every redirect is on one website`, `› is unverified when its document also lists a redirect %s`.

### `keys-and-oauth/caution-device`

When the device approval page names an app, the server MUST mark it with the words `Unverified: any app can use this name.`, whether or not another page marks the same app as verified.

**Reason:** A device code has no redirect URI, so nothing shows who receives the access, and the device flow is where a code from a stranger is likeliest to be typed in.

**Tests:** `compliance/unverified-apps.test.ts › is marked unverified on the device approval page, an app its website verifies on the consent page included`.

### `keys-and-oauth/consent-names-page`

When the consent screen offers access to a web client, the server MUST name on it the origin of each redirect URI the client registered, written without its `https://` scheme where it has one.

**Reason:** Approving the page allows those addresses, so the owner confirms the address and not only the name the page chose.

**Tests:** `compliance/web-page-origin.test.ts › names the page's origin on the consent screen and in the grants listing`, `› names both origins of a page registered on two, on the consent screen and the device approval page`.

### `keys-and-oauth/device-names-page`

When the device approval page offers access to a web client, the server MUST name on it the origin of each redirect URI the client registered, written without its `https://` scheme where it has one.

**Reason:** Approving a web client on this page allows its addresses as approving it on the consent screen does.

**Tests:** `compliance/web-page-origin.test.ts › names the page's origin on the device approval page, and allows it once approved there`, `› names both origins of a page registered on two, on the consent screen and the device approval page`.

### `keys-and-oauth/sign-in-username-kept`

While an instance has an owner, when a sign-in through the form fails, the server MUST redirect the browser to the sign-in page carrying the typed username.

**Tests:** `compliance/sign-in-surface.test.ts › returns the typed username after a wrong password, and never the password`.

### `keys-and-oauth/sign-in-prompt-kept`

While an instance has an owner, when a sign-in with a password or a passkey fails on a sign-in page opened with `prompt=login`, the server MUST send the browser back to the sign-in page with `prompt=login`.

**Reason:** A browser that holds a session is otherwise told that it is signed in, with no form and no word of the failure.

**Tests:** `compliance/sign-in-surface.test.ts › keeps asking for the password after a wrong one where a signed-in browser was asked to sign in again`, `compliance/page-script.decision.test.ts › keeps the page asking for a sign-in where it was asked for again`.

### `keys-and-oauth/sign-in-username-shown`

While an instance has an owner, when the sign-in page is opened carrying a username, the server MUST show that username in the username field.

**Tests:** `compliance/sign-in-surface.test.ts › returns the typed username after a wrong password, and never the password`.

### `keys-and-oauth/sign-in-no-password`

The server MUST NOT carry a typed password in the sign-in form's redirect or show it on the sign-in page.

**Reason:** A password in an address is kept in history and in logs.

**Tests:** `compliance/sign-in-surface.test.ts › returns the typed username after a wrong password, and never the password`.

### `keys-and-oauth/sign-in-names-app`

While an instance has an owner, when the `return_to` of the sign-in page is an authorization request the instance signed, whose window is open, the server MUST name on it the app that request is for, and again on the page a failed sign-in leads to.

**Reason:** A person signing in for an app should be able to see which app it is.

**Tests:** `compliance/sign-in-surface.test.ts › names the app an authorization sent the person for, and no app for a link edited after signing`, `compliance/unverified-apps.test.ts › is named on the sign-in page, and again after a wrong password, only for the request the person goes on to`.

### `keys-and-oauth/sign-in-app-elsewhere`

If the address of the sign-in page carries an authorization request the instance signed anywhere but in `return_to`, then the server MUST NOT name that request's app for it.

**Reason:** `return_to` is where the browser goes once the person signs in, so the app named is the one the person goes on to.

**Tests:** `compliance/unverified-apps.test.ts › is named on the sign-in page, and again after a wrong password, only for the request the person goes on to`.

### `keys-and-oauth/sign-in-unverified-mark`

When the sign-in page names an app that `keys-and-oauth/app-verified` does not mark as verified, the server MUST mark it with the words `Unverified: any app can use this name.`

**Reason:** The name is as unvetted on the page before the sign-in as on the page after it, and the mark says so where the person reads the name.

**Tests:** `compliance/sign-in-surface.test.ts › names the app an authorization sent the person for, and no app for a link edited after signing`, `compliance/unverified-apps.test.ts › is marked unverified on the sign-in page, with where the request sends the person`, `› is unverified when it registered itself, though every redirect is on one website`.

### `keys-and-oauth/sign-in-unsigned-no-app`

If the `return_to` of the sign-in page is not an authorization request the instance signed, one edited after it was signed or carrying no signature included, then the server MUST name no app.

**Reason:** The name is whatever the app registered under, so one taken from an unsigned request would put a stranger's words on a page the real instance serves.

**Tests:** `compliance/sign-in-surface.test.ts › names the app an authorization sent the person for, and no app for a link edited after signing`, `compliance/unverified-apps.test.ts › is named on the sign-in page, and again after a wrong password, only for the request the person goes on to`.

### `keys-and-oauth/signed-in-page`

When a person who holds a session opens `GET /auth/sign-in` without `prompt=login` and no authorization sent them, the server MUST answer a page saying they are signed in, holding no sign-in form.

**Tests:** `compliance/sign-in-surface.test.ts › tells a person who is signed in so, and shows the form to one an authorization sent to sign in again`.

### `keys-and-oauth/forgot-password-page`

When a browser opens `GET /auth/forgot-password`, with or without a session, the server MUST answer a page with `200` that names both ways to reset the owner's password: the `marfa owner recover` command, and `MARFA_OWNER_RECOVERY` set before a restart.

**Reason:** A person who has lost the password cannot sign in, so the page they reach from the sign-in page cannot ask for one.

**Tests:** `compliance/sign-in-surface.test.ts › answers a page that says how to reset the owner's password, without a sign-in and without printing the private socket's path`.

### `keys-and-oauth/forgot-password-no-path`

The server MUST NOT print the path of its private socket on `GET /auth/forgot-password`.

**Reason:** The page is public, and the path says where on the machine the instance's private door is.

**Tests:** `compliance/sign-in-surface.test.ts › answers a page that says how to reset the owner's password, without a sign-in and without printing the private socket's path`.

### `keys-and-oauth/sign-in-recovered-notice`

When `GET /auth/sign-in` carries the `marfa_recovered` cookie, holds no live session and sends no authorization, the server MUST say on the page that the password has been changed.

**Reason:** The person came to the sign-in page from a recovery, and should know the new password is the one to use.

**Tests:** `compliance/remote-claim.test.ts › recovers the owner on the setup page: the code opens a new password form, which ends every browser session and keeps keys and apps`.

### `keys-and-oauth/sign-in-recovered-signed-in`

When `GET /auth/sign-in` carries the `marfa_recovered` cookie and holds a live session, and sends no authorization, the server MUST answer the page that says the person is signed in, not the notice that the password has been changed.

**Reason:** A person who is signed in has no password to sign in with, so the notice has nothing to tell them.

**Tests:** `compliance/remote-claim.test.ts › recovers the owner on the setup page: the code opens a new password form, which ends every browser session and keeps keys and apps`.

### `keys-and-oauth/sign-in-recovered-once`

When `GET /auth/sign-in` carries the `marfa_recovered` cookie, the server MUST end that cookie in its answer, whatever page it answers.

**Reason:** The notice tells of one recovery, once, so a later visit to the page does not repeat it.

**Tests:** `compliance/remote-claim.test.ts › recovers the owner on the setup page: the code opens a new password form, which ends every browser session and keeps keys and apps`.

### `keys-and-oauth/sign-in-recovered-no-query`

If `GET /auth/sign-in` carries `recovered=true` in its query and no `marfa_recovered` cookie, then the server MUST NOT say on the page that the password has been changed.

**Reason:** A link anyone can type must not tell a person their password was changed, as an instance that has never had a recovery would then say so.

**Tests:** `compliance/remote-claim.test.ts › recovers the owner on the setup page: the code opens a new password form, which ends every browser session and keeps keys and apps`.

### `keys-and-oauth/recovery-form-sign-in`

When a browser's recovery form sets a new password, the server MUST answer `303` to `/auth/sign-in`.

**Reason:** Every browser session ended with the old password, so the next step is to sign in.

**Tests:** `compliance/remote-claim.test.ts › recovers the owner on the setup page: the code opens a new password form, which ends every browser session and keeps keys and apps`.

### `keys-and-oauth/recovery-form-notice-cookie`

When a browser's recovery form sets a new password, the server MUST set the `marfa_recovered` cookie in the same answer, as an `HttpOnly` cookie with `SameSite=Strict`, `Path=/auth/sign-in` and a `Max-Age` of no more than 120 seconds.

**Reason:** The cookie is what lets the sign-in page tell of a recovery that has happened, and it lasts only as long as the redirect needs.

**Tests:** `compliance/remote-claim.test.ts › recovers the owner on the setup page: the code opens a new password form, which ends every browser session and keeps keys and apps`.

### `keys-and-oauth/recovery-no-notice-cookie`

If a recovery is refused, or is sent as JSON, then the server MUST NOT set the `marfa_recovered` cookie.

**Tests:** `compliance/remote-claim.test.ts › refuses a recovery form whose two passwords differ or are not repeated, with both password fields empty, and keeps the password and the setup session for another try`, `› leaves after a recovery by code the state the private socket's recovery leaves`.

### `keys-and-oauth/code-forms-reach-server`

The server MUST draw the sign-in form of `GET /auth/sign-in`, and the setup code form and the recovery code form of `GET /setup`, with `novalidate` and with each of their fields still `required`.

**Reason:** A browser stops a form with an empty required field before it is sent, so the server's own line and its marks on the empty fields would never be seen.

**Tests:** `compliance/sign-in-surface.test.ts › marks only the fields a sign-in form was sent without, and lets the form reach the server empty`, `compliance/remote-claim.test.ts › is twenty-five letters and digits in five groups of five, is claimed with however a person types it, and is printed with a link that works once`, `› recovers the owner on the setup page: the code opens a new password form, which ends every browser session and keeps keys and apps`.

### `keys-and-oauth/sign-in-missing-marked`

If a form post to `POST /auth/sign-in` leaves the username empty after trimming, or leaves the password empty, then the server MUST answer `302` to a sign-in page that marks as invalid only the fields the form left empty.

**Reason:** A person who typed a password and a blank username is told to fix the username, not to retype what they got right.

**Tests:** `compliance/sign-in-surface.test.ts › marks only the fields a sign-in form was sent without, and lets the form reach the server empty`.

### `keys-and-oauth/signed-in-reauth`

When a person who holds a session opens `GET /auth/sign-in` and an authorization sent them, the server MUST answer the sign-in form.

**Reason:** The provider sends a signed-in person to sign in again when an app asks for a fresh sign-in, and only a new session satisfies it.

**Tests:** `compliance/sign-in-surface.test.ts › tells a person who is signed in so, and shows the form to one an authorization sent to sign in again`.

### `keys-and-oauth/sign-in-page-reprompt`

When a browser with a live session opens `/auth/sign-in` with `prompt=login`, the server MUST show the sign-in form.

**Reason:** An app can ask for a new sign-in with `prompt=login`, and only a new session satisfies it, so the page cannot answer that the person is already signed in.

**Tests:** `compliance/recent-sign-in-consent.test.ts › shows the sign-in form to a browser that holds a session and opens the sign-in page with prompt=login`.

### `keys-and-oauth/link-unverified`

If the consent screen receives an authorization whose signature the instance did not make, or that was edited after it was signed, then the server MUST answer `400` with the page saying the request could not be verified, not that it has expired.

**Tests:** `compliance/sign-in-surface.test.ts › tells a link edited after it was signed that it is invalid, not that it has expired`.

### `keys-and-oauth/link-expired`

If the consent screen receives an authorization the instance signed whose window has closed, then the server MUST answer the page saying the request has expired.

**Tests:** `compliance/sign-in-surface.test.ts › tells a link whose window has closed that the request has expired`.

### `keys-and-oauth/same-words`

The server MUST label each scope of a grant, reading only or reading and writing, in the same words on the consent screen and on the device approval page.

**Reason:** A person approving access reads it once and should recognize it wherever else they meet it.

**Tests:** `compliance/unverified-apps.test.ts › is named in the same words on the consent page and the device approval page, reach included`.

### `keys-and-oauth/reach-line`

When the consent screen or the device approval page offers a grant reaching types not yet registered, the server MUST state on its row, in the same words on both, that it grows, naming the types it covers today.

**Reason:** A grant that grows as types are added is larger than it reads, and the fact cannot depend on which page a person approved it on.

**Tests:** `compliance/unverified-apps.test.ts › is named in the same words on the consent page and the device approval page, reach included`.

### `keys-and-oauth/reach-line-one-type`

When the consent screen or the device approval page offers a grant of one type, the server MUST NOT state a reach beyond that type.

**Tests:** `compliance/unverified-apps.test.ts › is named in the same words on the consent page and the device approval page, reach included`.

## The owner's sign-ins

A sign-in is one way the owner's Marfa can be reached: a browser session of the owner, an app the owner approved, or a live key. The owner lists every sign-in at `GET /owner/sign-ins`, renames an app or a key at `PATCH /owner/sign-ins/{id}`, and ends any one at `DELETE /owner/sign-ins/{id}`, with a credential that holds `sign_ins.manage` or through the private local command.

### `keys-and-oauth/sign-ins-list`

When a caller holding `sign_ins.manage` asks `GET /owner/sign-ins`, the server MUST answer `200` with every live browser session of the owner with `kind` `browser`, every live app grant of the owner with `kind` `app`, and every live key with `kind` `key`.

**Tests:** `compliance/owner-sign-ins.test.ts › lists every live browser session of the owner`, `› lists every app and key beside the browsers, each with a name, a kind and its last use`, `› lists, renames and ends a sign-in through the local command`, `compliance/owner-tasks.test.ts › lets a key holding sign_ins.manage list and rename another key's sign-in`.

### `keys-and-oauth/sign-ins-fields`

When `GET /owner/sign-ins` answers, the server MUST give each sign-in its `id`, `kind`, `name`, `created_at`, `last_used_at`, `expires_at`, `client_ip`, `user_agent` and `minted_by`, and no other field.

**Tests:** `compliance/owner-sign-ins.test.ts › lists every live browser session of the owner`, `› lists every app and key beside the browsers, each with a name, a kind and its last use`.

### `keys-and-oauth/sign-ins-app-expiry`

When `GET /owner/sign-ins` lists an app, the server MUST give `expires_at` as its `last_used_at`, or `granted_at` if never used, plus the instance's grant inactivity days (`grant_inactivity_days`, 365 unless set), or `null` when that is zero.

**Reason:** This is the inactivity boundary; the retirement sweep ends the grant after the boundary is passed.

**Tests:** `compliance/auth-grants.test.ts › reports the inactivity boundary from last use or approval on the app sign-in`.

### `keys-and-oauth/sign-ins-order`

When `GET /owner/sign-ins` answers, the server MUST list the sign-ins oldest `created_at` first, across every kind.

**Tests:** `compliance/owner-sign-ins.test.ts › lists every app and key beside the browsers, each with a name, a kind and its last use`.

### `keys-and-oauth/sign-ins-browser-name`

When `GET /owner/sign-ins` lists a browser session, the server MUST give it the `name` its `user_agent` reads as, the browser and the operating system, such as `Safari on macOS`.

**Tests:** `compliance/owner-sign-ins.test.ts › names a browser from the browser it reports`.

### `keys-and-oauth/sign-ins-app-name`

When `GET /owner/sign-ins` lists an app, the server MUST give it the `name` the owner gave it at `PATCH /owner/sign-ins/{id}`, or, where the owner gave none, the `client_name` the app registered with.

**Reason:** Each install of an app registers on its own, so the name it registers with can say which machine it is on. The owner's name for an app is kept on the app's `system.connection` item, which a credential reads only with `grants.manage` (`keys-and-oauth/grants-items-read`).

**Tests:** `compliance/owner-sign-ins.test.ts › lists every app and key beside the browsers, each with a name, a kind and its last use`, `› gives an app the owner's own name, which the listing shows`.

### `keys-and-oauth/sign-ins-key-name`

When `GET /owner/sign-ins` lists a key, the server MUST give it its `label` as its `name`.

**Reason:** A key holding `keys.mint` can change the label of a key within its reach at `PATCH /keys/{id}`, and an app holding it chooses the labels of the keys it mints, so a key's name is what its minter last chose.

**Tests:** `compliance/owner-sign-ins.test.ts › lists every app and key beside the browsers, each with a name, a kind and its last use`.

### `keys-and-oauth/sign-ins-unprintable-name`

If the name a sign-in would be listed by at `GET /owner/sign-ins` holds a control character or a bidirectional formatting character, or is longer than 200 characters, then the server MUST give the sign-in the next name in its order instead: for an app, its registered `client_name`, then its client ID; for a key, its `id`.

**Reason:** Whoever registers an app or mints a key chooses its name, and a name shown in a terminal or a page must not move the cursor, erase a line or reorder the text after it to pass for another sign-in.

**Tests:** `compliance/owner-sign-ins.test.ts › names an app by its client id when its registered name holds control characters`, `› names a key by its id when its label holds a bidirectional override or is too long`.

### `keys-and-oauth/sign-ins-minted-by`

When `GET /owner/sign-ins` lists a key whose `oauth_client_id` names an app while that app is a live sign-in of the owner, the server MUST give the key a `minted_by` of the app's sign-in `id`, and every other sign-in a `minted_by` of `null`.

**Tests:** `compliance/owner-sign-ins.test.ts › names the app that minted a key while the app is signed in`.

### `keys-and-oauth/sign-ins-last-used`

When `GET /owner/sign-ins` lists an app or a key with a recorded use, the server MUST give it the time of a recorded use as its `last_used_at`.

**Tests:** `compliance/owner-sign-ins.test.ts › lists every app and key beside the browsers, each with a name, a kind and its last use`.

### `keys-and-oauth/sign-ins-no-token`

The server MUST NOT carry a browser session's token or cookie value in an answer of `GET /owner/sign-ins`.

**Reason:** Whoever holds the token is signed in as that browser.

**Tests:** `compliance/owner-sign-ins.test.ts › carries no session's token, which the browser's cookie holds`.

### `keys-and-oauth/sign-ins-no-credential`

The server MUST NOT carry a key, an app's access token or an app's refresh token in an answer of `GET /owner/sign-ins`.

**Reason:** The listing names a sign-in so the owner can end it, and never hands over what it signs in with.

**Tests:** `compliance/owner-sign-ins.test.ts › carries no key and no app token, which the app and the key hold`.

### `keys-and-oauth/sign-ins-dead-key`

The server MUST NOT list a key that is revoked or past its `expires_at` at `GET /owner/sign-ins`.

**Tests:** `compliance/owner-sign-ins.test.ts › lists no revoked key`, `› lists no key past its expires_at`.

### `keys-and-oauth/sign-ins-permission`

If a request to `GET /owner/sign-ins`, `PATCH /owner/sign-ins/{id}` or `DELETE /owner/sign-ins/{id}` carries a credential that does not hold `sign_ins.manage`, then the server MUST answer `403 forbidden` with `details.required_scope` `sign_ins.manage`.

**Reason:** These operations reach every sign-in, the owner's browsers included, so only a credential the owner approved for them may use them. An owner whose browsers it ended signs in again with the password or a passkey.

**Tests:** `compliance/owner-sign-ins.test.ts › refuses a key and an app's token without sign_ins.manage 403, and no credential 401`, `compliance/owner-tasks.test.ts › refuses each owner task to a key that lacks its permission, naming the permission`, `› refuses an owner task to a key narrowed between requests, naming the permission it lost`.

### `keys-and-oauth/sign-in-end`

When a caller holding `sign_ins.manage` asks `DELETE /owner/sign-ins/{id}` naming a live sign-in of the owner, the server MUST answer `200` with `ok` `true`.

**Tests:** `compliance/owner-sign-ins.test.ts › ends that browser's session, whose next request is refused, and leaves the other signed in`, `› ends an app at once: its next request is refused and its refresh token is dead, and nothing else is`, `› ends a key at once, and leaves every other sign-in`, `› lists, renames and ends a sign-in through the local command`.

### `keys-and-oauth/sign-in-end-refused`

When `DELETE /owner/sign-ins/{id}` has ended a browser session, the server MUST answer that browser's next request as a request with no session.

**Tests:** `compliance/owner-sign-ins.test.ts › ends that browser's session, whose next request is refused, and leaves the other signed in`.

### `keys-and-oauth/sign-in-end-app`

When `DELETE /owner/sign-ins/{id}` has ended an app, the server MUST answer `401` to the next request that carries an access token issued to that app for the owner.

**Tests:** `compliance/owner-sign-ins.test.ts › ends an app at once: its next request is refused and its refresh token is dead, and nothing else is`.

### `keys-and-oauth/sign-in-end-app-refresh`

When `DELETE /owner/sign-ins/{id}` has ended an app, the server MUST answer `400 invalid_grant` to the exchange of a refresh token issued to that app for the owner.

**Reason:** An app that could refresh would sign itself back in without the owner.

**Tests:** `compliance/owner-sign-ins.test.ts › ends an app at once: its next request is refused and its refresh token is dead, and nothing else is`.

### `keys-and-oauth/sign-in-end-app-keys`

When `DELETE /owner/sign-ins/{id}` ends an app without `revoke_keys` set to `true`, the server MUST keep every key that app minted, and every key those keys minted, working.

**Reason:** As at `DELETE /grants/{id}`, a key is minted on purpose and listed as a sign-in of its own, so ending an app ends its own tokens and leaves its keys to be ended with it or on their own.

**Tests:** `compliance/owner-sign-ins.test.ts › stay working when the app ends without revoke_keys`.

### `keys-and-oauth/sign-in-end-app-revoke-keys`

When `DELETE /owner/sign-ins/{id}` with `revoke_keys` set to `true` ends an app, the server MUST answer `401` to the next request that carries a key whose `oauth_client_id` names that app.

**Tests:** `compliance/owner-sign-ins.test.ts › end with the app when revoke_keys is true, a key's descendant included, and no other key does`.

### `keys-and-oauth/sign-in-end-revoke-keys-not-app`

If `DELETE /owner/sign-ins/{id}` has `revoke_keys` set to `true` and names a live browser session or a live key, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/owner-sign-ins.test.ts › refuses revoke_keys on a browser and a key 400, and ends neither`.

### `keys-and-oauth/sign-in-end-key`

When `DELETE /owner/sign-ins/{id}` has ended a key, the server MUST answer `401` to the next request that carries that key.

**Tests:** `compliance/owner-sign-ins.test.ts › ends a key at once, and leaves every other sign-in`, `› lists, renames and ends a sign-in through the local command`.

### `keys-and-oauth/sign-in-end-own`

When a key holding `sign_ins.manage` ends its own sign-in at `DELETE /owner/sign-ins/{id}`, the server MUST answer `401` to the next request that carries that key.

**Reason:** A credential may end itself as it may end any other sign-in, and is refused from the moment the end commits.

**Tests:** `compliance/owner-tasks.test.ts › lets a key holding only sign_ins.manage end its own sign-in, and refuses its next request`.

### `keys-and-oauth/sign-in-end-others`

When `DELETE /owner/sign-ins/{id}` ends a sign-in, the server MUST keep every other sign-in of the owner signed in.

**Tests:** `compliance/owner-sign-ins.test.ts › ends that browser's session, whose next request is refused, and leaves the other signed in`, `› ends an app at once: its next request is refused and its refresh token is dead, and nothing else is`, `› ends a key at once, and leaves every other sign-in`, `› end with the app when revoke_keys is true, a key's descendant included, and no other key does`.

### `keys-and-oauth/sign-in-end-versions`

When `DELETE /owner/sign-ins/{id}` ends an app or a key, the server MUST keep every version that sign-in wrote as it was.

**Reason:** Ending a sign-in stops what it can do next, and changes nothing it already did.

**Tests:** `compliance/owner-sign-ins.test.ts › leaves every version the app and the key wrote as it was`.

### `keys-and-oauth/sign-in-end-unknown`

If `DELETE /owner/sign-ins/{id}` names no live sign-in of the owner, then the server MUST answer `404 sign_in_not_found`.

**Reason:** A sign-in that already ended answers the same as one that never existed, so the second of two ends of one sign-in says that nothing ended.

**Tests:** `compliance/owner-sign-ins.test.ts › answers 404 sign_in_not_found for a session already ended and an id no session has`, `› answers 404 sign_in_not_found to the second end of an app and of a key`, `› lists no key past its expires_at`.

### `keys-and-oauth/sign-in-end-restart`

When the server restarts, the server MUST keep refusing every app and key that `DELETE /owner/sign-ins/{id}` ended before the restart.

**Tests:** `compliance/owner-sign-ins.test.ts › keeps an ended and an expired session, an ended app and an ended key refused, and a live session's last use and expiry`.

### `keys-and-oauth/sign-in-rename`

When a caller holding `sign_ins.manage` asks `PATCH /owner/sign-ins/{id}` naming a live app or key of the owner, the server MUST answer `200` with the sign-in, whose `name` is the `name` the request gave with the spaces at each end removed.

**Tests:** `compliance/owner-sign-ins.test.ts › gives an app the owner's own name, which the listing shows`, `› lists, renames and ends a sign-in through the local command`, `compliance/owner-tasks.test.ts › lets a key holding sign_ins.manage list and rename another key's sign-in`.

### `keys-and-oauth/sign-in-rename-listed`

When `PATCH /owner/sign-ins/{id}` has renamed an app, the server MUST list the app at `GET /owner/sign-ins` under that name.

**Tests:** `compliance/owner-sign-ins.test.ts › gives an app the owner's own name, which the listing shows`.

### `keys-and-oauth/sign-in-rename-key`

When `PATCH /owner/sign-ins/{id}` renames a key, the server MUST make the new name the key's `label`.

**Tests:** `compliance/owner-sign-ins.test.ts › gives a key a new label`.

### `keys-and-oauth/sign-in-rename-browser`

If `PATCH /owner/sign-ins/{id}` names a live browser session of the owner, then the server MUST answer `400 validation_error`.

**Reason:** A browser's name is read from the browser, and the session keeps nothing else to name it by.

**Tests:** `compliance/owner-sign-ins.test.ts › refuses to rename a browser 400 validation_error`.

### `keys-and-oauth/sign-in-rename-invalid`

If the body of `PATCH /owner/sign-ins/{id}` has a `name` that is empty once trimmed, longer than 200 characters or holds a control character or a bidirectional formatting character, or has a field other than `name`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/owner-sign-ins.test.ts › refuses an empty, overlong, unprintable or missing name and another field 400`.

### `keys-and-oauth/sign-in-rename-missing`

If the body of `PATCH /owner/sign-ins/{id}` has no `name`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/owner-sign-ins.test.ts › refuses an empty, overlong, unprintable or missing name and another field 400`.

### `keys-and-oauth/sign-in-rename-unknown`

If `PATCH /owner/sign-ins/{id}` names no live sign-in of the owner, then the server MUST answer `404 sign_in_not_found`.

**Tests:** `compliance/owner-sign-ins.test.ts › answers 404 sign_in_not_found for an ended sign-in and an id no sign-in has`, `› answers 404 sign_in_not_found to the rename of a browser session that has expired`.

## A browser session's idle week

A browser session expires seven days and one minute after its last recorded use. A use is recorded at most once a minute; a use that storage refuses does not renew the expiry. The session's cookie lasts longer, so the stored session is what ends it.

### `keys-and-oauth/session-use-recorded`

When the server admits a request on a browser session whose last recorded use is a minute old or older and storage accepts its renewal, the server MUST record that request's time as the session's `last_used_at`.

**Reason:** Renewal also changes the session's authority deadline, so its live-session check and expiry update remain atomic. A refused renewal admits a read without extending the stored expiry, which remains seven days and one minute after the last recorded use.

**Tests:** `compliance/owner-sign-ins.test.ts › records a request as the last use and moves the expiry to a week and a minute after it, where a renewal a day old would not`, `› does not record a use within a minute of the last one`.

### `keys-and-oauth/session-use-expiry`

When the server records a use of a browser session, the server MUST set the session's `expires_at` to seven days and one minute after that use.

**Reason:** A session renewed only once its last renewal is a day old would end a week after that renewal rather than a week after its last use.

**Tests:** `compliance/owner-sign-ins.test.ts › records a request as the last use and moves the expiry to a week and a minute after it, where a renewal a day old would not`.

### `keys-and-oauth/session-sign-in-expiry`

When a password sign-in creates a browser session, the server MUST set the session's `expires_at` to seven days and one minute after the sign-in.

**Tests:** `compliance/owner-sign-ins.test.ts › gives a new session a week and a minute, and its cookie 400 days`.

### `keys-and-oauth/session-cookie-lifetime`

When a password sign-in sets a browser session's cookie, the server MUST give the cookie a `Max-Age` of 400 days.

**Reason:** The stored session is the only clock, so the cookie only has to outlive it. A cookie that tracked the session's expiry would be dropped while the session lived whenever the answer that renewed it did not reach the browser.

**Tests:** `compliance/owner-sign-ins.test.ts › gives a new session a week and a minute, and its cookie 400 days`.

### `keys-and-oauth/session-use-cookie`

When the server records a use of a browser session, the server MUST send the browser's session cookie again with a `Max-Age` of 400 days, in any answer other than `401` or one that ends that session.

**Reason:** A session in use for longer than 400 days keeps its cookie. An answer that refuses the request still records the use, a `401` means the session ended while the request was in flight, and an answer that ends the session clears its cookie instead.

**Tests:** `compliance/owner-sign-ins.test.ts › sends the cookie again for 400 days when it records a use, in a refusal too`.

### `keys-and-oauth/session-use-unwritten`

If the storage is full, read-only or held by another writer when the server records a use of a live browser session, then the server MUST still admit the request on it.

**Reason:** Recording a use is bookkeeping, and a full or busy disk must not sign the owner out of reading. A write the request makes meets the same storage and answers as it would. Any other failure to record the use refuses the request.

**Tests:** `compliance/owner-sign-ins.test.ts › admits a request whose use cannot be recorded, and records the next once it can`.

### `keys-and-oauth/session-idle-kept`

While a browser session that nothing has ended has a recorded use less than seven days ago, the server MUST admit a request on it.

**Tests:** `compliance/owner-sign-ins.test.ts › admits a session last used just under a week ago`.

### `keys-and-oauth/session-idle-ends`

If a browser session has not been used for seven days and one minute, then the server MUST answer a request on it as a request with no session.

**Tests:** `compliance/owner-sign-ins.test.ts › refuses a session unused for a week and a minute`.

### `keys-and-oauth/session-end-restart`

When the server restarts, the server MUST keep refusing every browser session that was ended or had expired before the restart.

**Tests:** `compliance/owner-sign-ins.test.ts › keeps an ended and an expired session, an ended app and an ended key refused, and a live session's last use and expiry`.

### `keys-and-oauth/session-use-restart`

When the server restarts, the server MUST keep each live browser session's `last_used_at` and `expires_at`.

**Tests:** `compliance/owner-sign-ins.test.ts › keeps an ended and an expired session, an ended app and an ended key refused, and a live session's last use and expiry`.

## Browser sessions and apps

A browser session ends by sign-out, by the owner ending it, by a confirmation or a new sign-in in the same browser, by a password change made anywhere but in that session, by a password recovery, by a move of the sign-in address, or by going unused for a week.

### `keys-and-oauth/app-outlives-browser`

When a person's browser session ends, the server MUST keep valid every access token an app holds for that person.

**Reason:** An app is not the browser that approved it, and an app with no refresh grant has no way back in. Only a revocation of the grant ends an app's access.

**Tests:** `compliance/browser-sessions.test.ts › through browser sign-out leaves every app connected`, `› through ending one session leaves every app connected`, `› local recovery revokes browser sessions and keeps apps connected`, `compliance/owner-sign-ins.test.ts › through going unused for a week leaves every app connected`.

### `keys-and-oauth/refresh-outlives-browser`

When a person's browser session ends, the server MUST answer the exchange of a refresh token an app holds for that person, unless `mcp/settings-step-up-refresh` refuses it, `200` with tokens that are valid.

**Tests:** `compliance/browser-sessions.test.ts › through browser sign-out leaves every app connected`, `› through ending one session leaves every app connected`, `› local recovery revokes browser sessions and keeps apps connected`, `compliance/owner-sign-ins.test.ts › through going unused for a week leaves every app connected`.

### `keys-and-oauth/consent-outlives-browser`

When a person's browser session ends, the server MUST keep the person's consent to every app.

**Reason:** Consent is the person's decision about the app and not about the browser they made it in.

**Tests:** `compliance/browser-sessions.test.ts › through browser sign-out leaves every app connected`, `› through ending one session leaves every app connected`, `› local recovery revokes browser sessions and keeps apps connected`.

### `keys-and-oauth/app-outlives-restart`

When the server restarts with the same secret and address, the server MUST keep valid every access token and refresh token an app holds.

**Tests:** `compliance/browser-sessions.test.ts › leaves every app connected across a restart of the server`.

### `keys-and-oauth/sign-out-no-session`

If a request to `POST /auth/sign-out` carries no live browser session, then the server MUST answer `401 unauthorized`.

**Reason:** A session already ended, or never made, has nothing to sign out of, and the answer is the one every door that needs a credential gives a request with none.

**Tests:** `compliance/sign-in-surface.test.ts › refuses a sign-out 403 from another origin or none and 401 from no live session, and keeps the session until the instance's own origin ends it`.

### `keys-and-oauth/sign-out-origin`

If a request to `POST /auth/sign-out` carries a live browser session and names no origin or one other than the instance's, then the server MUST answer `403 forbidden`.

**Reason:** A page on another site could otherwise end the owner's session by sending the browser to this door.

**Tests:** `compliance/sign-in-surface.test.ts › refuses a sign-out 403 from another origin or none and 401 from no live session, and keeps the session until the instance's own origin ends it`.

### `keys-and-oauth/sign-out-origin-keeps-session`

If the server refuses a request to `POST /auth/sign-out` `403 forbidden` for its origin, then the server MUST keep the browser session the request carries.

**Reason:** A refused sign-out that still ended the session would let a page on another site end it all the same.

**Tests:** `compliance/sign-in-surface.test.ts › refuses a sign-out 403 from another origin or none and 401 from no live session, and keeps the session until the instance's own origin ends it`.

### `keys-and-oauth/sign-out-lookup-fault`

If `POST /auth/sign-out` cannot look its session up, then the server MUST answer `500`.

**Reason:** A success would claim a session ended that the database could not end. A retry once the fault clears signs out.

**Tests:** `compliance/credential-faults.test.ts › that cannot look its session up answers 500 and clears no cookie, and a retry signs out`.

### `keys-and-oauth/sign-out-lookup-cookie`

If `POST /auth/sign-out` cannot look its session up, then the server MUST clear no cookie.

**Tests:** `compliance/credential-faults.test.ts › that cannot look its session up answers 500 and clears no cookie, and a retry signs out`.

### `keys-and-oauth/sign-out-delete-fault`

If `POST /auth/sign-out` cannot delete its session, then the server MUST answer `500`.

**Tests:** `compliance/credential-faults.test.ts › that cannot delete its session answers 500 and clears no cookie, and a retry signs out`.

### `keys-and-oauth/sign-out-delete-cookie`

If `POST /auth/sign-out` cannot delete its session, then the server MUST clear no cookie.

**Tests:** `compliance/credential-faults.test.ts › that cannot delete its session answers 500 and clears no cookie, and a retry signs out`.

### `keys-and-oauth/sign-out-audit-fault`

If the audit record of a browser session's end cannot be committed, then the server MUST leave the session signed in.

**Reason:** A session that ended with nothing to account for it cannot take effect, and one the person was told had ended has to have.

**Tests:** `compliance/credential-faults.test.ts › whose end cannot be audited answers 500 and leaves the session signed in, and a retry signs out`.

### `keys-and-oauth/sign-out-audit-answer`

If the audit record of a browser session's end cannot be committed, then the server MUST answer `500`.

**Tests:** `compliance/credential-faults.test.ts › whose end cannot be audited answers 500 and leaves the session signed in, and a retry signs out`.

## Acts that need a recent sign-in

These acts restore a whole archive or backup, move where people sign in, change whether the server may reach private addresses or change where files and backups go, so they ask that a person signed in within the last fifteen minutes, as RFC 9470 describes: `POST /restore` and `POST /backups/{instance_id}/{name}/restore`, which take `backups.manage`, and a `PUT /config` or `PATCH /config` that moves `sign_in_address`, changes `allow_private_addresses` or changes any of `backup_path`, `object_store_bucket`, `object_store_endpoint`, `object_store_region`, `object_store_path_style`, `object_store_prefix` and `object_store_access_key_id`, which take `config.manage`. A write changes one of these seven destination settings when the value stored for it after the write, in its plain spelling, differs from the one stored before, or only one of the two exists: `null`, an empty value and a `PUT /config` that leaves out a stored setting each change it, and the value already stored does not (`instance/destination-unchanged`). An app's access token is dated by the browser session that approved the authorization or device code it came from: a session begins when the owner signs in by password or passkey, or confirms it is them (`authentication/recent-refusal`).

An app's access token that adds, changes or removes a type's guidance takes the same recent sign-in, with the same challenge (`types/guidance-app-challenge`). Writing guidance is not one of the acts above: agents read guidance as instructions, so it asks that the owner is present at the app now, but a key the owner made still writes it, and a key an app made never does (`types/guidance-app-made`).

An app's access token that makes a connector host or a fresh link for one takes the same recent sign-in, with the same challenge, and a key is refused it (`plugins/host-step-up-challenge`, `plugins/host-step-up-key`).

An app's access token that installs a newer version of a plugin whose connector's `sign_in`, or any member of its `code` other than `url`, differs from the version installed takes the same recent sign-in, with the same challenge, and a key is refused it (`plugins/code-step-up-challenge`, `plugins/code-step-up-key`).

### `keys-and-oauth/step-up-recent`

When an app's access token that holds the permission an act in this section takes, and whose browser session began at most 900 seconds before the request, sends that act, the server MUST accept the token's sign-in as recent for that act.

**Reason:** the act's other conditions still apply. A restore that would add a setting also needs `config.manage` (`archive/restore-settings-permission`), which the private local command always holds.

**Tests:** `compliance/step-up.test.ts › restores an archive and a backup, and changes allow_private_addresses, when its owner signed in within fifteen minutes`, `› acts at exactly fifteen minutes after its owner signed in and is challenged one millisecond later`, `› is judged by its own sign-in when the same app holds a token from an older sign-in and one from a newer`, `› is checked beforehand as it is done: an app whose owner signed in just now moves it, every browser session and app sign-in ends after the answer, keys keep working, and the answer names the next steps`, `compliance/destination-step-up.test.ts › changes where files and backups go when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, changing nothing`.

### `keys-and-oauth/step-up-challenge`

If an app's access token that holds the permission an act in this section takes, and whose browser session began more than 900 seconds before the request or after it, sends that act to its API operation, then the server MUST answer `401 insufficient_user_authentication` with `details.max_age` set to `900`.

**Reason:** RFC 9470 section 3: the app sends the person through the authorization endpoint with `max_age`, or asks for a device code with `max_age` (`keys-and-oauth/device-max-age-sign-in`), and asks again with the new token. A session dated after the request is one the server's clock cannot place, so it is not taken as recent. Through MCP the refusal is a tool error instead (`mcp/settings-step-up-refused`).

**Tests:** `compliance/step-up.test.ts › is challenged at each of the four acts with 401 insufficient_user_authentication and max_age once its owner signed in more than fifteen minutes ago, and changes nothing`, `› acts at exactly fifteen minutes after its owner signed in and is challenged one millisecond later`, `compliance/destination-step-up.test.ts › changes where files and backups go when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, changing nothing`.

### `keys-and-oauth/step-up-challenge-header`

When the server answers `401 insufficient_user_authentication`, the server MUST carry `WWW-Authenticate: Bearer error="insufficient_user_authentication", max_age="900"`.

**Tests:** `compliance/step-up.test.ts › is challenged at each of the four acts with 401 insufficient_user_authentication and max_age once its owner signed in more than fifteen minutes ago, and changes nothing`, `compliance/destination-step-up.test.ts › changes where files and backups go when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, changing nothing`.

### `keys-and-oauth/step-up-writes-nothing`

When the server answers an act in this section `401 insufficient_user_authentication`, the server MUST NOT store any part of the act.

**Tests:** `compliance/step-up.test.ts › is challenged at each of the four acts with 401 insufficient_user_authentication and max_age once its owner signed in more than fifteen minutes ago, and changes nothing`, `› writes no item at a challenged archive restore or a challenged backup restore, though the same restores by a token whose owner signed in just now write it`, `compliance/destination-step-up.test.ts › changes where files and backups go when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, changing nothing`.

### `keys-and-oauth/step-up-permission-first`

If an app's access token or an API key that lacks the permission an act in this section takes sends that act, then the server MUST answer `403 forbidden` with that permission in `details.required_scope` and no `WWW-Authenticate` header, however long ago its browser session began.

**Reason:** a new sign-in would not give the token the permission, so a challenge would send the person to sign in for nothing.

**Tests:** `compliance/step-up.test.ts › refuses an app's token without the permission an act takes, naming it, before any challenge`, `compliance/key-management.test.ts › refuses a key that may not use a door 403 before it reads the request`.

### `keys-and-oauth/step-up-refresh-keeps`

When the server issues an access token in exchange for a refresh token, the server MUST date the new token by the browser session that dated the refresh token, not by the refresh.

**Reason:** a refresh proves the app still holds its grant, not that a person is present.

**Tests:** `compliance/step-up.test.ts › keeps its owner's sign-in time through a refresh, so the refreshed token is challenged fifteen minutes after the sign-in`.

### `keys-and-oauth/step-up-own-session`

The server MUST date each access token by the browser session of its own authorization, whatever another token of the same app was dated by.

**Tests:** `compliance/step-up.test.ts › is judged by its own sign-in when the same app holds a token from an older sign-in and one from a newer`, `› sends a browser that signed in longer ago than max_age to sign in again before it approves the code, and the token the code then issues passes the step-up check`.

### `keys-and-oauth/step-up-key-refused`

If an API key that holds the permission an act in this section takes sends that act, then the server MUST answer `403 app_sign_in_required` with no `WWW-Authenticate` header.

**Reason:** a key is not issued through a sign-in, so it has none to renew, and a challenge would send a client that follows it into a loop. A person makes the act from an app they signed in to, or with the private local command.

**Tests:** `compliance/step-up.test.ts › refuses a key, even one holding every permission the acts take, with 403 app_sign_in_required and never a challenge`, `compliance/instance-addresses.test.ts › is refused to a key, which has no sign-in to renew`, `compliance/destination-addresses.test.ts › refuses a key holding config.manage the switch, which an app whose owner signed in just now changes`, `compliance/backups.test.ts › lists the backups newest first to the owner, and refuses a key without backups.manage at each door`, `compliance/restore-archive.test.ts › refuses a key, which has no sign-in to renew`, `compliance/destination-step-up.test.ts › is refused a change to backup_path or an object_store_ setting that says where files go, by PATCH, PUT, null or a PUT that leaves it out, with 403 app_sign_in_required, and changes nothing`.

### `keys-and-oauth/step-up-socket`

When the private local command sends an act in this section, the server MUST make it without asking for any sign-in.

**Tests:** `compliance/step-up.test.ts › keeps the four acts on the private socket with no challenge`, `compliance/destination-step-up.test.ts › changes where files and backups go with no sign-in`.

## Audit records

### `keys-and-oauth/audit-key-changes`

When the mint, the update or the revoke of a key answers success, the server MUST already hold its audit record, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when the mint, the update and the revoke of a key answer`.

### `keys-and-oauth/audit-grant-changes`

When a consent, a token issue or a grant's revocation answers success, the server MUST already hold its audit record, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when a consent, a token and a grant's revocation answer`.

### `keys-and-oauth/audit-setup-proof`

When the private local command issues a setup code, or a browser exchanges one, the server MUST already hold its audit record, readable at `GET /audit`, as it answers.

**Reason:** The owner claim the proof leads to is held by `instance-claim/concurrent-claim`.

**Tests:** `compliance/owner.test.ts › replaces unclaimed setup proof on restart`.

### `keys-and-oauth/audit-registration`

When a client's registration answers `201`, the server MUST already hold its audit record, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when a client's registration answers`.

### `keys-and-oauth/audit-code`

When an authorization answers with a code, the server MUST already hold the code's audit record, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when an authorization answers with a code`.

### `keys-and-oauth/audit-sign-in`

When a password sign-in signs the owner in and answers, the server MUST already hold its audit record, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when a password sign-in answers`.

### `keys-and-oauth/audit-device-approval`

When a person's approval of a device code answers, the server MUST already hold the audit record of the grant it made, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when a device approval answers`.

### `keys-and-oauth/audit-grant-retired`

When the inactivity retirement retires a grant, the server MUST already hold the audit record of the retirement, readable at `GET /audit`, as the run answers.

**Reason:** A grant unused for the instance's window, a year unless it says otherwise, is ended as a person's own revocation ends it.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when the inactivity retirement retires a grant`.

### `keys-and-oauth/audit-sign-in-end`

When `DELETE /owner/sign-ins/{id}` answers `200`, the server MUST already hold the audit record of the sign-in's end, readable at `GET /audit`.

**Tests:** `compliance/owner-sign-ins.test.ts › is in the audit log when it answers`, `› is in the audit log when it ends an app or a key`.

### `keys-and-oauth/audit-failed-sign-in`

When the server refuses a password sign-in because the username or the password is wrong, the server MUST already hold the audit record of the failure, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when the refusal of a failed sign-in answers`.

### `keys-and-oauth/audit-limited-sign-in`

When a password sign-in limit or the queue `keys-and-oauth/sign-in-decoy-queue` names refuses a password sign-in, and the server is not writing the record of another such refusal, has not finished a write of the record of one in the fifteen minutes before that committed or whose outcome it could not tell, and has not had such a write fail in the minute before, the server MUST already hold an `auth.sign_in.failed` audit record of the refusal with `details.reason` `too_many_attempts`, readable at `GET /audit`.

**Reason:** The owner sees in the audit log that the sign-in limits are refusing attempts.

**Tests:** `compliance/sign-in-limits.test.ts › records the first sign-in a filled limit refuses in fifteen minutes, and no other, from any number of addresses`.

### `keys-and-oauth/audit-limited-sign-in-once`

While fewer than fifteen minutes have passed since the server, in its current run, finished a write of the record of a password sign-in that a password sign-in limit or the queue `keys-and-oauth/sign-in-decoy-queue` names refused, and that write committed or its outcome could not be told, the server MUST NOT write an audit record of another such refusal.

**Reason:** A refusal by a limit judges no password, and anyone can send one from as many addresses as they hold, so the audit log would otherwise grow with every one. A wrong password is still recorded each time, by `keys-and-oauth/audit-failed-sign-in`, and the sign-in limits bound how many arrive. The server writes the record of one such refusal at a time, so two cannot both commit. The fifteen minutes start once the write has answered, so they never start before its commit. A write whose outcome could not be told counts as written, so a record that may exist is never written twice.

**Tests:** `compliance/sign-in-limits.test.ts › records the first sign-in a filled limit refuses in fifteen minutes, and no other, from any number of addresses`, `› treats the record of a refused sign-in whose write may have committed as written, and writes none for fifteen minutes after it`.

### `keys-and-oauth/audit-limited-retried`

If the server's write of the audit record of a refusal that `keys-and-oauth/audit-limited-sign-in`, `authentication/confirm-locked-audit` or `authentication/password-change-locked-audit` requires fails without committing, and its write of the record before at that door did not fail, then the server MUST write the record of the next such refusal at that door.

**Reason:** A write that failed without committing records nothing, so it must not keep the next refusal out of the record. After a second failure in a row the server waits before it tries again, counted from the failure and doubling up to a minute, so a store that keeps failing is not asked to write each refusal.

**Tests:** `compliance/sign-in-limits.test.ts › records the next refused sign-in when the record of the one before could not be written`, `compliance/confirm-sign-in.test.ts › records the next refused confirmation when the record of the one before could not be written`, `compliance/owner-pages.test.ts › records the next refused change when the record of the one before could not be written`.

### `keys-and-oauth/audit-limited-unrecorded`

When the server writes an audit record that `keys-and-oauth/audit-limited-sign-in`, `authentication/confirm-locked-audit` or `authentication/password-change-locked-audit` requires, after refusals at that door that it left out, or whose record's write failed without committing, since its previous such record there in its current run, or since it started, the server MUST give the record a `details.unrecorded_before` that holds their number.

**Reason:** The owner sees how many refusals the bound kept out of the audit log, including one whose own record failed. A refusal whose record's write could not be told counts as recorded, and is not in the number. A refusal left out writes nothing, so its count waits in memory for the next record and is lost when the server stops.

**Tests:** `compliance/sign-in-limits.test.ts › records the next refused sign-in when the record of the one before could not be written`, `› treats the record of a refused sign-in whose write may have committed as written, and writes none for fifteen minutes after it`.

### `keys-and-oauth/audit-register`

When `POST /oauth/register` answers `201`, and the audit log held fewer than ten `auth.client.created` records of registrations written in the fifteen minutes before the registration was stored, the server MUST already hold an `auth.client.created` audit record of the registration with `details.source` `registration`, readable at `GET /audit`.

**Tests:** `compliance/sign-in-door-limits.test.ts › registers every client from every address, records ten in fifteen minutes, and counts the rest on the newest record`, `› measures the fifteen minutes from when a registration's record is written`.

### `keys-and-oauth/audit-register-bound`

While the audit log holds ten `auth.client.created` records of registrations written in the fifteen minutes before, the server MUST NOT write an `auth.client.created` audit record of another registration.

**Reason:** Registration takes no credential, and anyone can send one from as many addresses as they hold, so the audit log, which keeps a record for `audit_retention_days`, would otherwise grow with every one. The server decides in the write that stores the registration, from the records already committed, so no more than ten are written in any fifteen minutes, however the requests end. The client itself is still stored, within `keys-and-oauth/register-unoffered-bound`, until `keys-and-oauth/register-idle-removed` removes it.

**Tests:** `compliance/sign-in-door-limits.test.ts › registers every client from every address, records ten in fifteen minutes, and counts the rest on the newest record`, `› measures the fifteen minutes from when a registration's record is written`, `› writes no more than ten registration records when the callers leave before their writes`.

### `keys-and-oauth/audit-device-code`

When `POST /oauth/device-authorization` answers `200`, and the audit log held fewer than ten `auth.device_code.issued` records written in the fifteen minutes before the code was stored, the server MUST already hold an `auth.device_code.issued` audit record of the code, readable at `GET /audit`.

**Tests:** `compliance/sign-in-door-limits.test.ts › issues every device code from every address, records ten in fifteen minutes, and counts the rest on the newest record`.

### `keys-and-oauth/audit-device-code-bound`

While the audit log holds ten `auth.device_code.issued` records written in the fifteen minutes before, the server MUST NOT write an `auth.device_code.issued` audit record of another device code.

**Reason:** A device code request takes no credential, and anyone can send one from as many addresses as they hold, so the audit log would otherwise grow with every one. The code itself is still stored, within `keys-and-oauth/device-code-unentered-bound`, until `keys-and-oauth/device-code-removed` removes it.

**Tests:** `compliance/sign-in-door-limits.test.ts › issues every device code from every address, records ten in fifteen minutes, and counts the rest on the newest record`.

### `keys-and-oauth/audit-stored-unrecorded`

When the server stores a registration or a device code without the record `keys-and-oauth/audit-register` or `keys-and-oauth/audit-device-code` would require, the server MUST, in the same write, add one to `details.unrecorded_after` of the newest record of its kind.

**Reason:** The owner sees, on the newest record, how many more the bound kept out of the audit log since it. The count is written with the client or the code, so it counts only what was stored.

**Tests:** `compliance/sign-in-door-limits.test.ts › registers every client from every address, records ten in fifteen minutes, and counts the rest on the newest record`, `› issues every device code from every address, records ten in fifteen minutes, and counts the rest on the newest record`, `› writes no more than ten registration records when the callers leave before their writes`.

### `keys-and-oauth/audit-refresh-replay`

When the server refuses a replayed refresh token, the server MUST already hold the audit record of the replay, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when the refusal of a replayed refresh token answers`.

### `keys-and-oauth/audit-narrowed`

When the server narrows an authorization request to what it can grant, the server MUST already hold the audit record of the narrowing, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when an authorization narrowed to what can be granted answers`.

### `keys-and-oauth/audit-grant-reused`

When an authorization a standing consent covers answers with a code, the server MUST already hold the audit record of the reused grant, readable at `GET /audit`.

**Tests:** `compliance/credential-audit.test.ts › is in the audit log when a request a standing consent covers answers with a code`.

### `keys-and-oauth/audit-rollback`

If the audit record of a change to a key cannot be committed, then the server MUST leave the key as it was.

**Reason:** A change nobody can account for is undisclosed authority, so the change and its record are kept or lost together.

**Tests:** `compliance/credential-faults.test.ts › refuses a key change whose audit record cannot be committed, and leaves the key as it was`.

### `keys-and-oauth/audit-rollback-answer`

If the audit record of a change to a key cannot be committed, then the server MUST answer `500`.

**Tests:** `compliance/credential-faults.test.ts › refuses a key change whose audit record cannot be committed, and leaves the key as it was`.

### `keys-and-oauth/audit-rollback-consent`

If the audit record of a consent cannot be committed, then the server MUST make no grant, so no consent stands.

**Tests:** `compliance/credential-faults.test.ts › whose audit record cannot be committed grants nothing and publishes no event`.

### `keys-and-oauth/audit-rollback-consent-answer`

If the audit record of a consent cannot be committed, then the server MUST answer `500`.

**Tests:** `compliance/credential-faults.test.ts › whose audit record cannot be committed grants nothing and publishes no event`.

### `keys-and-oauth/audit-rollback-event`

If the audit record of a consent cannot be committed, then the server MUST publish no event for the grant it would have made.

**Tests:** `compliance/credential-faults.test.ts › whose audit record cannot be committed grants nothing and publishes no event`.

### `keys-and-oauth/audit-rollback-withdrawal`

If the audit record of a grant's withdrawal cannot be committed, then the server MUST leave the grant and its tokens standing.

**Tests:** `compliance/credential-faults.test.ts › whose audit record cannot be committed answers 500, leaves the grant and its tokens, and publishes no event`.

### `keys-and-oauth/audit-rollback-withdrawal-answer`

If the audit record of a grant's withdrawal cannot be committed, then the server MUST answer `500`.

**Tests:** `compliance/credential-faults.test.ts › whose audit record cannot be committed answers 500, leaves the grant and its tokens, and publishes no event`.

### `keys-and-oauth/audit-rollback-withdrawal-event`

If the audit record of a grant's withdrawal cannot be committed, then the server MUST publish no event for the withdrawal.

**Tests:** `compliance/credential-faults.test.ts › whose audit record cannot be committed answers 500, leaves the grant and its tokens, and publishes no event`.

### `keys-and-oauth/audit-unknown-outcome`

While the outcome of a change to a credential is unknown, the server MUST withhold its success answer, any plaintext credential, any authorization code redirect and any cookie change.

**Reason:** An unanswered commit is not proof of a rollback.

**Tests:** `compliance/credential-faults.test.ts › withholds a key's success answer and its plaintext, and a retry mints it`, `compliance/credential-faults.test.ts › withholds the redirect of an authorization code, and a retry of the consent gets one`, `compliance/credential-faults.test.ts › withholds a sign-out's cookie change, and a retry clears the cookie`.
