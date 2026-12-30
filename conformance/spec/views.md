# Views

A view is a saved list of items, held as a `system.view` item and shared by every app: its `query` says which items it lists, and its `sort` and `group` say in what order and how they group. How an app shows the items is the app's own, so a view holds no layout. A view is written only through `/views` and read through the item operations. `GET /views/{id}/items` answers the items a view lists, and `GET /views/{id}/groups` their groups.

## Writing a view

### `views/create`

When a key sends `POST /views` with a `title`, the server MUST answer `201` with an `item` of type `system.view` at `version` 1, `active`, whose properties are the settings as sent, and its `metadata`.

**Tests:** `compliance/views.test.ts › creates a view as a system.view with its query, sort and group, read back through the item doors`.

### `views/settings`

The server MUST take as a view's settings `title`, `query` with `types`, `tier`, `state`, `filter` and `beneath`, `sort` and `group`, and no other key.

**Tests:** `compliance/views.test.ts › creates a view as a system.view with its query, sort and group, read back through the item doors`, `› refuses a key a view setting does not declare, naming its path from the body, on a create and on a change`.

### `views/sort-and-group`

The server MUST take as a view's `sort` a list of at most 10 keys of `by` and `direction`, and as its `group` a `by`, and optionally a `bucket`, an `order` and a `hidden` list.

**Tests:** `compliance/views.test.ts › creates a view as a system.view with its query, sort and group, read back through the item doors`, `› takes a sort and a group on a date, an edge and a property, and refuses none of them`, `› refuses a malformed setting %j with %s naming %s, on a create and on a change`.

### `views/field`

The server MUST take as a sort `by` and a `group.by` an own field (`title`, `created_at`, `updated_at`, `occurred_at`, `type`, `state`, `tier`, `tags` or `source`) or `properties.<name>`, as a sort `by` also `last_activity_at`, and as a `group.by` also `status_group`, or `edge[<type>]` or `backref[<type>]` for a registered edge type.

**Tests:** `compliance/views.test.ts › takes a sort and a group on a date, an edge and a property, and refuses none of them`, `› refuses a malformed setting %j with %s naming %s, on a create and on a change`.

### `views/filter-terms`

The server MUST take as a view's `query.filter` any expression the listing grammar takes, including an `edge` term, a `backref` term, a `source` term and a relative date (`search-and-filters/relative-form`).

**Reason:** a view of one folder's items is a `filter` of `edge[in-folder] eq "<folder id>"`, the same expression a listing takes. A view saved with `properties.due_at lte today` lists what is due each day it is read.

**Tests:** `compliance/views.test.ts › takes a view of one folder's items, of one source and of items nothing points at`, `compliance/filter-relative-dates.test.ts › counts from today in the zone the request names, at every door that reads a filter`.

### `views/announced`

When a key creates or changes a view, the server MUST announce `item.created` or `item.updated` for it.

**Tests:** `compliance/views.test.ts › publishes a view's create and change as item events, and its delete as item.purged`.

## Refusing a setting

### `views/setting-checked`

If a view setting is malformed, other than by a key it does not declare or a part it requires, then the server MUST answer `400`, naming the setting in `details.errors[0].path`, before it writes anything.

**Tests:** `compliance/views.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`.

### `views/setting-invalid`

If a field a view's `sort` or `group` names is outside `views/field`, a `sort` holds more than 10 keys or a `direction` other than `asc` or `desc`, or the `query` names a malformed or hidden type identifier (`items/hidden-types`), a `filter` the listing grammar refuses, a `beneath` that is not an item id, a `tier` other than `library`, `feed` or `all`, or a `state` other than `active` or `archived`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/views.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`.

### `views/group-bucket-invalid`

Where a view's `group.by` is a field `views/field` takes as a `group.by`, if its `group.bucket` is not `day`, `week`, `month`, `year` or `presence`, or is a date bucket on a `group.by` other than `created_at`, `updated_at`, `occurred_at` or `properties.<name>`, or is `presence` on a `group.by` other than `tags`, `properties.<name>`, `edge[<type>]` or `backref[<type>]`, then the server MUST answer `400 validation_error` naming `/group/bucket` in `details.errors[0].path`.

**Reason:** a presence group holds the items that `<group.by> exists` selects (`device/view-group-presence`). The filter has no `exists` term for `title`, the system fields always hold a value (`search-and-filters/filter-system-presence`), and `status_group` already has a null group for an item with no status.

**Tests:** `compliance/views.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`, `› takes a sort and a group on a date, an edge and a property, and refuses none of them`.

### `views/group-closed-values`

If a view groups by `status_group` or with the `presence` bucket and its `group.order` or `group.hidden` holds a value that is not a key of that grouping (`device/view-group-status`, `device/view-group-presence`), where `null` is a key of `status_group` and not of `presence`, then the server MUST answer `400 validation_error` naming that value's path, such as `/group/hidden/0`, in `details.errors[0].path`.

**Reason:** a value outside a closed set names no group, so it is refused rather than silently ordering or hiding nothing, as `search-and-filters/status-group-refused` refuses a status group outside the four.

**Tests:** `compliance/views.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`, `› takes a sort and a group on a date, an edge and a property, and refuses none of them`.

### `views/title-length`

If a view's `title` is empty or holds more than 500 characters, then the server MUST answer `400 validation_error` naming `/title` in `details.errors[0].path`.

**Tests:** `compliance/views.test.ts › takes the longest title, types list and group lists, and refuses one more, on a create and on a change`.

### `views/types-bound`

If a view's `query.types` holds more than 100 entries, then the server MUST answer `400 validation_error` naming `/query/types` in `details.errors[0].path`.

**Tests:** `compliance/views.test.ts › takes the longest title, types list and group lists, and refuses one more, on a create and on a change`.

### `views/group-lists-bound`

If a view's `group.order` or `group.hidden` holds more than 1,000 values, then the server MUST answer `400 validation_error` naming that list in `details.errors[0].path`.

**Tests:** `compliance/views.test.ts › takes the longest title, types list and group lists, and refuses one more, on a create and on a change`.

### `views/setting-unknown-type`

If `query.types` names a well-formed type identifier nothing registered, then the server MUST answer `400 unknown_type`.

**Tests:** `compliance/views.test.ts › refuses a malformed setting %j with %s naming %s, on a create and on a change`.

### `views/setting-missing`

If `POST /views` carries no `title`, then the server MUST answer `400 missing_required_field` naming `/title` in `details.field`.

**Tests:** `compliance/views.test.ts › refuses a create missing its title with missing_required_field naming title`.

### `views/setting-undeclared`

If a request to `POST /views` or `PATCH /views/{id}` carries a key that its body, its `query`, one of its `sort` keys or its `group` does not declare, then the server MUST answer `400 validation_error` naming each such key in `details.unknown_body_fields` by its path from the body, such as `owner`, `layouts` or `sort.0.nulls`.

**Reason:** a view holds no layout, so a body that carries one is refused rather than dropped.

**Tests:** `compliance/views.test.ts › refuses a key a view setting does not declare, naming its path from the body, on a create and on a change`.

## Changing a view

### `views/change`

When `PATCH /views/{id}` names the `version` an active view holds and one or more settings, the server MUST replace each setting named whole and advance the version.

**Tests:** `compliance/views.test.ts › changes a view at its version, merges a stale change to another setting, and refuses one to the same`.

### `views/change-filter-kept`

When `PATCH /views/{id}` names no `query`, the server MUST take the change whether or not the listing grammar refuses the `query.filter` the view holds.

**Tests:** `compliance/stored-filter-refused.test.ts › changes a view and a folder that keep a stored filter it refuses, and refuses that filter when it is sent`.

### `views/group-clear`

When `PATCH /views/{id}` names the `version` an active view holds and `group` as `null`, the server MUST remove the view's `group`, leave every other setting as held and advance the version.

**Reason:** a change replaces the settings it names, and a setting left out stays, so `null` is the one way to say a view has no grouping. A clear is a change to the `group` setting alone, so `views/change-stale` and `views/change-conflict` hold for it as for any setting: a stale clear applies where nobody changed the `group` since, and collides on `group` where somebody did. A stale clear of a `group` that the named version did not hold changes nothing, and the answer shows the `group` that stands.

**Tests:** `compliance/views.test.ts › clears a view's group with null, leaving every other setting as held, and takes a stale clear only where the group is unchanged`.

### `views/null-refused`

If a request carries `null` for a setting other than `group` on `PATCH /views/{id}`, or for any setting on `POST /views`, then the server MUST answer `400 validation_error` naming the setting in `details.errors[0].path`.

**Tests:** `compliance/views.test.ts › refuses null for every setting but a change's group`.

### `views/change-stale`

When `PATCH /views/{id}` names a version an active view no longer holds and changes only settings nobody changed since, the server MUST apply it.

**Tests:** `compliance/views.test.ts › changes a view at its version, merges a stale change to another setting, and refuses one to the same`.

### `views/change-conflict`

If `PATCH /views/{id}` names a version an active view no longer holds and changes a setting changed since, then the server MUST answer `409 version_conflict` with `conflicting_fields` naming each such setting.

**Tests:** `compliance/views.test.ts › changes a view at its version, merges a stale change to another setting, and refuses one to the same`.

### `views/change-refused`

If `PATCH /views/{id}` names no `version`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/views.test.ts › refuses a change naming no version or no setting, and a change or delete of an id that is not a view`.

### `views/change-empty`

If `PATCH /views/{id}` names no setting, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/views.test.ts › refuses a change naming no version or no setting, and a change or delete of an id that is not a view`.

### `views/change-revoked`

If a valid `PATCH /views/{id}` names a revoked view, then the server MUST answer `400 invalid_transition`.

**Tests:** `compliance/views.test.ts › refuses to change a view revoked by its parent's deletion`.

### `views/change-revoked-unchanged`

If `PATCH /views/{id}` is refused because the view is revoked, then the server MUST leave the view unchanged.

**Tests:** `compliance/views.test.ts › refuses to change a view revoked by its parent's deletion`.

### `views/not-found`

If `PATCH /views/{id}` or `DELETE /views/{id}` names an id that holds no `system.view`, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/views.test.ts › refuses a change naming no version or no setting, and a change or delete of an id that is not a view`, `› deletes a view at once, and a deleted view is no longer readable or changed`.

## Deleting a view

### `views/parent-deleted`

When deleting a parent item cascades through `parent-of` to an active view, the server MUST move the view to `revoked`.

**Tests:** `compliance/views.test.ts › deletes a view revoked by its parent's deletion`, `› refuses to change a view revoked by its parent's deletion`.

### `views/delete`

When a key sends `DELETE /views/{id}` for an active or revoked view, the server MUST answer `200` with `ok: true` and remove the view at once, with no trash, so that `GET /items/{id}` answers `404 item_not_found` and no listing holds it.

**Tests:** `compliance/views.test.ts › deletes a view at once, and a deleted view is no longer readable or changed`, `› deletes a view revoked by its parent's deletion`.

### `views/delete-announced`

When a key deletes a view, the server MUST announce `item.purged` for it, and neither `item.trashed` nor `item.state_changed`.

**Reason:** `item.trashed` announces an item that stays, in the bin or, for a `system.*` item a cascade revokes, with `state` `revoked`, and a working copy keeps it; `item.purged` tells every working copy to drop the view.

**Tests:** `compliance/views.test.ts › publishes a view's create and change as item events, and its delete as item.purged`.

## Reading what a view lists

### `views/items`

When a key sends `GET /views/{id}/items` for a view it can read, the server MUST answer `200` with a page of the items the view lists.

**Reason:** an app with no working copy reads a saved list from the server, in the order the view names.

**Tests:** `compliance/views-items.test.ts › lists the newest occurrence first when the view names no sort, and answers a page the document declares`.

### `views/items-query`

The server MUST list in a view the items that match its `query`: the named `types` with their subtypes, the named `state` (active and archived when absent), the named `tier` (both when absent), and the `filter`.

**Tests:** `compliance/views-items.test.ts › lists active and archived items by default, and the states a view names`, `› lists the types a view names with their subtypes, and narrows by its filter`, `› sorts by type, state, tier and tags`, `compliance/filter-grammar.test.ts › meets a view's own default of active and archived, so state eq archived selects in a view`.

### `views/items-system`

The server MUST NOT list an item of a hidden type (`items/hidden-types`) in a view, including one saved with a query that names a hidden type.

**Reason:** a view of every item lists what a person keeps, not the records the server or an app keeps for itself. A view door refuses a query that names a hidden type, so only a view saved before that type was hidden holds one.

**Tests:** `compliance/views-items.test.ts › never lists a system item, though the view's own query would reach one`, `compliance/hidden-types-saved-view.test.ts › lists no app item in a view saved with a query that names the app type`.

### `views/items-beneath`

Where a view names `query.beneath`, the server MUST list that item and every item under it by `parent-of` at any depth, each once.

**Tests:** `compliance/views-items.test.ts › lists the item beneath and everything under it by parent-of, at any depth`.

### `views/items-beneath-hidden`

Where a view names `query.beneath`, the server MUST walk `parent-of` through a hidden item (`items/hidden-types`) the credential may read, and list each item below it that is not hidden and that the view's query otherwise matches.

**Reason:** a view lists the same items as a listing beneath the same item (`search-and-filters/beneath-listing`), so an app's hidden item between two of a person's items hides only itself, not what is below it.

**Tests:** `compliance/hidden-types.test.ts › lists a visible item beneath a hidden one in a view, as a listing beneath the same item does`.

### `views/items-beneath-state`

Where a view names `query.beneath`, the server MUST NOT list a trashed item.

**Tests:** `compliance/views-items.test.ts › leaves out a trashed item beneath and a trashed item itself, and lists nothing beneath an item that does not exist`.

### `views/items-beneath-missing`

If a view names a `query.beneath` that is no item, then the server MUST answer `200` with an empty page.

**Tests:** `compliance/views-items.test.ts › leaves out a trashed item beneath and a trashed item itself, and lists nothing beneath an item that does not exist`.

### `views/items-order`

The server MUST list a view's items by its `sort` keys in turn, first key first, and by the newest `occurred_at` first when the view has no sort.

**Tests:** `compliance/views-items.test.ts › lists the newest occurrence first when the view names no sort, and answers a page the document declares`, `› sorts by type, state, tier and tags`, `› orders by every key in turn, up to ten, and pages through a tie on the leading keys`.

### `views/items-order-title`

Where a view sorts by `title`, the server MUST order each item by the field its type names as its title field, or by `title` where the type names none.

**Reason:** the title a person sees is the field the type names, so the order matches what the screen shows.

**Tests:** `compliance/views-items.test.ts › sorts by title, naming each type's own title field, with an untitled item last in either direction`, `› sorts by a title field a type registered at runtime names`.

### `views/items-order-source`

Where a view sorts by `source`, the server MUST compare the stored source codes in binary lexical order of their UTF-8 bytes, in either direction.

**Reason:** a source's name and mark belong to the server, so the code is the one order a working copy can reproduce (`device/view-sort-own`). `unknown` is an ordinary stored code, the one an item made with no source named is given, so it compares as that text and never first or last for want of one. Items of one source tie as `views/items-order-ties` says.

**Tests:** `compliance/views-items.test.ts › sorts by each item's source code in binary order in either direction, the owner's own items among them, with ascending ids breaking ties across pages`.

### `views/items-order-tags`

Where a view sorts by `tags`, the server MUST order each item by the smallest of its tags in binary lexical order of their UTF-8 bytes, in either direction.

**Reason:** `device/view-sort-own` holds a working copy to the same tag, so an app lists a view in one order with a copy or without one.

**Tests:** `compliance/views-items.test.ts › sorts by each item's smallest tag in binary order in either direction, with an untagged item last`.

### `views/items-order-property`

Where a view sorts by a property, the server MUST order the items as `search-and-filters/sort-property-ascending`, `search-and-filters/sort-property-descending`, `search-and-filters/sort-property-missing` and `search-and-filters/sort-property-ties` specify.

**Tests:** `compliance/views-items.test.ts › sorts by a property across numbers, booleans and text, with null, objects and arrays last`, `compliance/datetime-property-compare.test.ts › orders a view by instant, whole and filtered`.

### `views/items-order-missing`

Where a view sorts by a field an item does not hold, the server MUST list that item after every item that holds it, in either direction.

**Tests:** `compliance/views-items.test.ts › sorts by title, naming each type's own title field, with an untitled item last in either direction`, `› sorts by a property, numbers by value and an item without the property last in either direction`, `› sorts by type, state, tier and tags`, `› sorts by each item's smallest tag in binary order in either direction, with an untagged item last`.

### `views/items-order-ties`

Where a view has a sort and items tie on every sort key, the server MUST list them by ascending ID, or by the direction of the key when the view sorts by one timestamp alone.

**Tests:** `compliance/views-items.test.ts › breaks a tie by the item's ID, and a tie on the one timestamp key in that key's direction`, `› orders by last_activity_at, moved by a later write, and breaks a tie on it in its direction`, `› orders by every key in turn, up to ten, and pages through a tie on the leading keys`.

### `views/items-order-default-ties`

Where a view has no sort, the server MUST list items that share an `occurred_at` by descending ID.

**Tests:** `compliance/views-items.test.ts › breaks a tie by descending ID where the view names no sort`.

### `views/items-group-ignored`

Where a view holds a `group`, the server MUST answer `GET /views/{id}/items` with the items it lists for that view with no `group`, in the same order, on a page that holds no groups.

**Reason:** the server answers a view's groups at `GET /views/{id}/groups` (`views/groups`), so a page of items stays the same page whatever the view's `group`.

**Tests:** `compliance/views-items.test.ts › lists the same flat page with a group that would hide and reorder items as without one`.

### `views/items-limit`

The server MUST answer a page of at most `limit` items, 50 when `limit` is absent.

**Tests:** `compliance/views-items.test.ts › answers 50 items without a limit and refuses a limit above 200 or below 1`.

### `views/items-limit-range`

If `GET /views/{id}/items` names a `limit` that is not a whole number of 1 to 200, then the server MUST answer `400 validation_error` naming `limit`.

**Tests:** `compliance/views-items.test.ts › answers 50 items without a limit and refuses a limit above 200 or below 1`, `compliance/page-limits.test.ts › $door refuses a limit of 0, a negative and a non-number, naming limit`, `› $door takes its largest page and refuses a limit past it or a fraction`.

### `views/items-cursor`

When a key sends the `next_cursor` of a page as `cursor`, the server MUST answer the items that follow that page in the view's order, with none repeated and none left out.

**Tests:** `compliance/views-items.test.ts › pages in the view's order with a cursor, whatever the limit, with no item twice and none missed`, `› orders by every key in turn, up to ten, and pages through a tie on the leading keys`.

### `views/items-cursor-foreign`

If a key sends a `cursor` that another view, an earlier version of the view, another ordering or no listing issued, then the server MUST answer `400 validation_error`.

**Reason:** a change to a view's query or sort changes which items follow a position, so a position named before the change would skip or repeat items.

**Tests:** `compliance/views-items.test.ts › refuses a cursor from another view, another ordering or no listing at all`, `› refuses a cursor an earlier version of the view issued`.

### `views/items-include-unknown`

If `GET /views/{id}/items` names in `include` a value other than `display` (`items/display-operations`), then the server MUST answer `400 validation_error` naming `include`.

**Reason:** a misspelled value would otherwise be dropped, and the answer would leave out what the caller asked for without saying so.

**Tests:** `compliance/item-display.test.ts › refuses an include value an operation does not take beside display, naming include`.

### `views/items-time-zone`

When `GET /views/{id}/items` reads a view whose `query.filter` holds a relative date, the server MUST count it from today in the `time_zone` the request names, or in UTC where it names none.

**Reason:** a view belongs to no place, so a reader in each zone lists their own today.

**Tests:** `compliance/filter-relative-dates.test.ts › counts from today in the zone the request names, at every door that reads a filter`.

### `views/items-filter-refused`

If the `query.filter` a view holds is one the listing grammar refuses, then the server MUST answer `GET /views/{id}/items` and `GET /views/{id}/groups` with `400 validation_error` and a message that holds the one `GET /items` answers for that `filter`.

**Reason:** a release can refuse a filter that an earlier one saved, such as a relative date in quotes (`search-and-filters/relative-quoted`), and the person who opens the view learns what to write instead.

**Tests:** `compliance/stored-filter-refused.test.ts › says why it refuses a stored filter, for a view's items, its groups and an export of it`.

### `views/items-readable`

The server MUST NOT list in a view an item of a type the key cannot read, other than one that `plugins/reach-list-own` or `plugins/reach-owner-read` opens to a plugin's connector key.

**Reason:** a saved view never widens what a key reads.

**Tests:** `compliance/views-items.test.ts › leaves out the types a key cannot read, and walks beneath only through items it can read`, `› lists nothing for a key that reads the view but no item, and refuses a key that reads no type`.

### `views/items-beneath-readable`

Where a view names `query.beneath`, the server MUST NOT reach an item through one the key cannot read.

**Reason:** an item under an unreadable one would show that the unreadable one has children.

**Tests:** `compliance/views-items.test.ts › leaves out the types a key cannot read, and walks beneath only through items it can read`.

### `views/items-edge-read`

If a view names `query.beneath` and the key cannot read `parent-of` edges, then the server MUST answer `403 edge_type_not_permitted`.

**Tests:** `compliance/views-items.test.ts › refuses a view that goes beneath an item to a key that cannot read parent-of edges`.

### `views/items-no-type`

If a key reads no type, then the server MUST answer `GET /views/{id}/items` with `403 type_not_permitted`.

**Tests:** `compliance/views-items.test.ts › lists nothing for a key that reads the view but no item, and refuses a key that reads no type`.

### `views/items-not-found`

If no view the key can read has the ID, then the server MUST answer `GET /views/{id}/items` with `404 item_not_found`.

**Reason:** an item that is not a view and a view the key cannot read answer as an ID nothing holds, as `views/not-found` and `views/read-hidden` do.

**Tests:** `compliance/views-items.test.ts › answers 404 for a view the key cannot read, an item that is not a view and an ID nothing holds`.

### `views/items-revoked`

If a view is revoked, then the server MUST answer `GET /views/{id}/items` with `400 invalid_transition`.

**Tests:** `compliance/views-items.test.ts › refuses a listing of a view whose parent was deleted`.

## Reading a view's groups

`GET /views/{id}/groups` answers each group of the items `GET /views/{id}/items` lists to the key, and how many items it holds, with the meanings a device gives a view's `group` from its working copy.

### `views/groups`

When a key sends `GET /views/{id}/groups` for a view it can read, the server MUST answer `200` with `groups`, a list that holds for each group a `key` and a `count` of the items in it.

**Tests:** `compliance/views-groups.test.ts › answers each tag, source and property group with its count, in the shape the document declares`.

### `views/groups-items`

The server MUST count in a view's groups each item that `GET /views/{id}/items` lists to the same key, and no other item.

**Reason:** a count beside a list that the list does not hold would tell a person about items they cannot open.

**Tests:** `compliance/views-groups.test.ts › counts only the items the view lists to the key, leaving out the types it cannot read`, `device/views-groups-live.test.ts › answers a view's groups as a copy does, for the owner and for a key that reads less`.

### `views/groups-meaning`

The server MUST put each item in the groups that `device/view-group-value`, `device/view-group-tags`, `device/view-group-edge`, `device/view-group-presence`, `device/view-group-status`, `device/view-group-source`, `device/view-date-bucket` and `device/view-date-missing` state for the view's `group.by` and `group.bucket`.

**Reason:** a view groups its items the same way in an app with a working copy and in an app without one.

**Tests:** `compliance/views-groups.test.ts › answers each tag, source and property group with its count, in the shape the document declares`, `› puts each item in its status group by its type's own words, with no status last`, `› puts each item in a presence group by whether the field exists`, `› keeps a missing or invalid date in the null group`, `device/views-groups-live.test.ts › answers a view's groups as a copy does, for the owner and for a key that reads less`.

### `views/groups-order`

The server MUST answer a view's groups in the order that `device/view-group-order` and `device/view-group-status-order` state.

**Tests:** `compliance/views-groups.test.ts › puts the groups group.order names first and leaves out the groups group.hidden names`, `› puts each item in its status group by its type's own words, with no status last`.

### `views/groups-hidden`

The server MUST leave out of a view's groups each group that `group.hidden` names, where `null` names the null group.

**Tests:** `compliance/views-groups.test.ts › puts the groups group.order names first and leaves out the groups group.hidden names`.

### `views/groups-ungrouped`

Where a view lists at least one item to the key and holds no `group.by`, the server MUST answer one group, whose `key` is `null` and whose `count` is the number of items the view lists to the key.

**Tests:** `compliance/views-groups.test.ts › answers one null group for a view with no group, and no group for a view that lists nothing`.

### `views/groups-empty`

If a view lists no item to the key, then the server MUST answer `groups` as an empty list.

**Tests:** `compliance/views-groups.test.ts › answers one null group for a view with no group, and no group for a view that lists nothing`.

### `views/groups-time-zone`

When `GET /views/{id}/groups` names a `time_zone`, the server MUST take that IANA time zone as the reader's when it buckets a date.

**Tests:** `compliance/views-groups.test.ts › buckets by %s in the named zone across a clock change, and in UTC with no zone named`.

### `views/groups-utc`

If `GET /views/{id}/groups` names no `time_zone`, then the server MUST take UTC as the reader's time zone when it buckets a date.

**Reason:** the server has no zone of the caller's own, and UTC answers the same groups to every caller.

**Tests:** `compliance/views-groups.test.ts › buckets by %s in the named zone across a clock change, and in UTC with no zone named`.

### `views/groups-relative-date`

When `GET /views/{id}/groups` reads a view whose `query.filter` holds a relative date, the server MUST count it from today in the time zone it takes as the reader's when it buckets a date.

**Reason:** the groups then hold the items `GET /views/{id}/items` lists for that zone (`views/groups-items`).

**Tests:** `compliance/filter-relative-dates.test.ts › counts from today in the zone the request names, at every door that reads a filter`.

### `views/groups-time-zone-unknown`

If `GET /views/{id}/groups` names a `time_zone` that is not the name of an IANA time zone, then the server MUST answer `400 validation_error` naming `time_zone`.

**Tests:** `compliance/views-groups.test.ts › refuses a time zone that is not an IANA name, naming time_zone`.

### `views/groups-edge-to`

Where a view groups by `edge[<type>]` with no bucket, the server MUST count each edge of that type from a listed item under its `to_id`, whether or not the key can read the to item's type.

**Reason:** the server names a to item's ID on every read of the edge (`edges/to-named`), and a working copy made with the key's credential holds the edge, so a device's groups count it too (`device/view-groups-parity`).

**Tests:** `compliance/views-groups.test.ts › counts an edge group by the far end, an edge to an item the key cannot read under its ID, and no backref from one`, `device/views-groups-live.test.ts › answers a view's groups as a copy does, for the owner and for a key that reads less`.

### `views/groups-backref-from`

Where a view groups by `backref[<type>]`, the server MUST NOT count an edge whose from item the key cannot read or the source filter that applies to the key leaves out.

**Reason:** `GET /items/{id}/backrefs` and `GET /edges` leave the edge out (`edges/read-source-filter`), so a copy made with the key's credential does not hold it.

**Tests:** `compliance/views-groups.test.ts › counts an edge group by the far end, an edge to an item the key cannot read under its ID, and no backref from one`, `› leaves out a backref from an item the key's source filter leaves out`, `device/views-groups-live.test.ts › answers a view's groups as a copy does, for the owner and for a key that reads less`.

### `views/groups-edge-read`

If a view groups by `edge[<type>]` or `backref[<type>]` and the key cannot read edges of that type, then the server MUST answer `GET /views/{id}/groups` with `403 edge_type_not_permitted`.

**Tests:** `compliance/views-groups.test.ts › refuses an edge group to a key that cannot read the edge type`.

### `views/groups-items-bound`

If a view lists more than 100,000 items to the key, then the server MUST answer `GET /views/{id}/groups` with `400 validation_error` naming `group`.

**Reason:** the server counts every item a view lists on each request, so the bound keeps one request from holding up the others; a caller narrows the view's `query` to read its groups.

**Tests:** `compliance/views-groups-bounds.test.ts › refuses the groups of a view that lists more than 100,000 items, and answers one that lists 100,000`.

### `views/groups-count-bound`

If a view's groups, once `group.hidden` leaves its groups out, number more than 1,000, then the server MUST answer `GET /views/{id}/groups` with `400 validation_error` naming `group.by`.

**Reason:** an answer that dropped groups to stay small would leave out items with no sign that it had. A view with an item whose stored properties do not read is answered by `views/groups-properties-unreadable` first.

**Tests:** `compliance/views-groups-bounds.test.ts › refuses more than 1,000 groups, naming group.by, and answers 1,000`.

### `views/groups-keys-bound`

If the keys of a view's groups, once `group.hidden` leaves its groups out, come to more than 4194304 bytes together as JSON, then the server MUST answer `GET /views/{id}/groups` with `400 validation_error` naming `group.by`.

**Reason:** a view can group by a property that holds a whole text, and an answer of whole texts shows nobody how the items group. Filtering the view, or grouping it by another property, gives groups that can be read.

**Tests:** `compliance/views-groups-bounds.test.ts › refuses groups whose keys come to more than 4 MiB together, naming group.by, and answers what the view is narrowed to`.

### `views/groups-properties-unreadable`

If a view groups by `title`, `status_group` or `properties.<name>` and the stored properties of an item the view lists to the key do not read as a JSON object, then the server MUST answer `GET /views/{id}/groups` with `500 internal_error`.

**Reason:** a count never moves an item into the null group because its properties were damaged, and a working copy refuses to group such an item too. The server decides this before it counts groups, so a damaged item gives `500 internal_error` whether or not the view's groups pass 1,000 or their keys `views/groups-keys-bound`, and after the bound on the items a view lists, so `views/groups-items-bound` is answered first.

**Tests:** `compliance/views-groups-stored.test.ts › answers 500 internal_error when a listed item's stored properties do not read and the view groups by a property, and counts it when the view groups by tags`, `compliance/views-groups-stored.test.ts › answers 500 internal_error for a damaged item whatever the count of groups, even when the view has more than 1,000 groups`.

### `views/groups-not-found`

If no view the key can read has the ID, then the server MUST answer `GET /views/{id}/groups` with `404 item_not_found`.

**Tests:** `compliance/views-groups.test.ts › answers 404 for a view the key cannot read, an item that is not a view and an ID nothing holds`.

### `views/groups-refused`

If the server refuses `GET /views/{id}/items` with no `limit` or `cursor` for a view and a key with a status of `400` or `403`, then the server MUST answer `GET /views/{id}/groups` for the same view and key with the same status and code.

**Reason:** a view's groups are read from the items it lists, so a key that cannot read that list cannot read its groups.

**Tests:** `compliance/views-groups.test.ts › refuses the groups of a revoked view, a view beneath an item to a key that cannot read parent-of edges and a key that reads no type, as it refuses their items`, `compliance/views-groups-stored.test.ts › refuses the groups of a view whose stored sort it cannot list, as it refuses its items`.

## Who may read and write a view

### `views/grant`

If a key whose type map does not grant write on `system.view` creates, changes or deletes a view, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/views.test.ts › admits a key minted with write on system.view alone, and refuses one whose map does not grant it`.

### `views/read`

The server MUST answer a view through `GET /items/{id}` and a listing naming `system.view` to a key with read on `system.view`.

**Tests:** `compliance/views.test.ts › creates a view as a system.view with its query, sort and group, read back through the item doors`, `› reads a view through the item doors only with read on system.view`.

### `views/read-hidden`

If a key without read on `system.view` sends `GET /items/{id}` for a view, then the server MUST answer `404 item_not_found`.

**Tests:** `compliance/views.test.ts › reads a view through the item doors only with read on system.view`.
