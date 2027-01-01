# Types

The registry of item types: identifiers, fields, inheritance, merge and version policies, and the instance's enforcement levers.

## Shipped types

Every instance ships these types, core and `system`, each a row of the table below, which is written from the shipped type definitions and so cannot differ from them. A type's required properties include those it inherits from its parent.

<!-- types-table:start -->

| Type                 | Family | Parent        | Required properties            | Description                                                                                                                    |
| -------------------- | ------ | ------------- | ------------------------------ | ------------------------------------------------------------------------------------------------------------------------------ |
| `core.bookmark`      | core   | None          | None                           | Something you saved from elsewhere, such as a link, a highlighted excerpt or a clipped paragraph.                              |
| `core.collection`    | core   | None          | `title`                        | A named group of items of any type, such as a reading list or the plans for a trip.                                            |
| `core.conversation`  | core   | None          | None                           | A conversation, such as a chat with a person or an assistant. Its messages are the rows of its messages table.                 |
| `core.entity`        | core   | None          | `name`                         | Someone or something with a name, such as a person, company, band, team, charity, brand, school or place.                      |
| `core.entity.person` | core   | `core.entity` | `name`                         | A person, with their name, contact details and job.                                                                            |
| `core.entity.place`  | core   | `core.entity` | `name`                         | A place, such as a cafe, an office or a city, with its address and coordinates.                                                |
| `core.event`         | core   | None          | `title`                        | Something that happens at a time, such as a meeting, a flight or a birthday.                                                   |
| `core.file`          | core   | None          | `blob_ref`, `mime_type`        | A file you keep, such as a PDF or a spreadsheet.                                                                               |
| `core.file.audio`    | core   | `core.file`   | `blob_ref`, `mime_type`        | A recording, a music file or a voice memo.                                                                                     |
| `core.file.image`    | core   | `core.file`   | `blob_ref`, `mime_type`        | A photo, a screenshot or a diagram.                                                                                            |
| `core.file.video`    | core   | `core.file`   | `blob_ref`, `mime_type`        | A video file, such as a clip or a screen recording.                                                                            |
| `core.file.webpage`  | core   | `core.file`   | `blob_ref`, `mime_type`        | A web page saved as an HTML file, such as a report an agent wrote.                                                             |
| `core.highlight`     | core   | None          | `text`                         | A passage you highlighted, with any note you added.                                                                            |
| `core.media`         | core   | None          | `title`                        | Something someone made that you read, watch, listen to or play, such as a film, podcast, book, article, song, show or game.    |
| `core.media.album`   | core   | `core.media`  | `title`                        | A music album, EP or single.                                                                                                   |
| `core.media.article` | core   | `core.media`  | `title`                        | An article, such as a blog post or a news story.                                                                               |
| `core.media.book`    | core   | `core.media`  | `title`                        | A book, with details such as its ISBN and page count.                                                                          |
| `core.media.episode` | core   | `core.media`  | `title`                        | One episode of a TV show, a podcast or another series.                                                                         |
| `core.media.film`    | core   | `core.media`  | `title`                        | A film.                                                                                                                        |
| `core.media.game`    | core   | `core.media`  | `title`                        | A video game, board game or card game.                                                                                         |
| `core.media.series`  | core   | `core.media`  | `title`                        | A TV show, podcast, radio serial or video series that is made of episodes.                                                     |
| `core.media.song`    | core   | `core.media`  | `title`                        | A song.                                                                                                                        |
| `core.message`       | core   | None          | `from`                         | A message you sent or received, such as a text or a chat message.                                                              |
| `core.note`          | core   | None          | None                           | Text you wrote, such as a thought, a meeting note or a list.                                                                   |
| `core.table`         | core   | None          | `title`, `columns`             | A table you keep by hand, such as a budget, a reading log or a list of contacts, with the columns you choose.                  |
| `core.task`          | core   | None          | `title`                        | Something you need to do, such as booking flights or sending an invoice.                                                       |
| `system.connection`  | system | None          | `kind`, `status`, `granted_at` | An app you signed in to Marfa, with the access you gave it and when it last used it.                                           |
| `system.folder`      | system | None          | `title`                        | A folder kept in sync with Marfa, with which items it holds and how new files are filed, shared by every machine that uses it. |
| `system.view`        | system | None          | `title`                        | A saved list of items, with the order and grouping you chose, shared by every app.                                             |

<!-- types-table:end -->

## Identifiers

### `types/id-grammar`

The server MUST take as a type identifier two or more dot-separated segments, each starting with a lowercase letter and holding only lowercase letters, digits, hyphens and underscores, at most 128 characters in all, with exactly two segments after an `app` root.

**Tests:** `compliance/type-identifier-validation.test.ts › accepts a three-part app-namespaced type identifier (app.example.bookmark)`, `› rejects a non-tiered three-part type identifier (com.example.bookmark)`, `› accepts underscores in type identifier segments (eval.custom_type)`, `› accepts hyphens in type identifier segments (local.my-custom-type)`, `› accepts community type format (acme.deal)`, `› accepts a two-part type identifier (core.bookmark)`, `compliance/validation.test.ts › rejects deep multi-segment type identifiers as unknown`, `› accepts type identifier at exactly 128 characters (grammar boundary)`, `› accepts hyphens in type identifier segments (grammar boundary)`, `› accepts type identifier with exactly 2 segments`, `compliance/namespace.test.ts › accepts user.<type>`, `› accepts common.<type> as a well-formed identifier`, `compliance/publisher-types.test.ts › accepts a two-segment publisher type identifier`.

### `types/id-malformed`

If an item write, a listing filter or `POST /types` names a type identifier the grammar refuses, then the server MUST answer `400 validation_error` naming the field, `type` or `id`.

**Tests:** `compliance/type-identifier-validation.test.ts › rejects a one-part type identifier (bookmark)`, `› rejects uppercase characters in type identifier (Core.Bookmark)`, `› rejects slash-separated type identifiers`, `› refuses a segment that does not start with a letter, an empty segment and a trailing dot`, `compliance/namespace.test.ts › refuses an app type with more than one segment after app.`, `compliance/validation.test.ts › rejects type identifier with fewer than 2 segments`, `› rejects type identifier exceeding 128 characters`, `compliance/namespace.test.ts › rejects app.<X> with only one segment after app.`, `› rejects forward-slash type identifiers`, `compliance/types.test.ts › rejects type registration with invalid type identifier`.

### `types/id-unknown`

If an item write, or a listing filter whose credential's type map reads the name, names a well-formed type identifier nothing registered, then the server MUST answer `400 unknown_type`.

**Tests:** `compliance/type-registry.test.ts › rejects item with an unregistered type`, `compliance/type-identifier-validation.test.ts › accepts community type format (acme.deal)`, `compliance/validation.test.ts › rejects deep multi-segment type identifiers as unknown`.

### `types/id-reserved-scope-root`

If a type identifier's first segment is `schema`, `keys`, `items`, `webhooks`, `config`, `audit`, `grants`, `instance`, `connectors`, `blobs`, `backups`, `sign_ins`, `content`, `metadata`, `edge`, `extension`, `profile` or `space`, then the server MUST refuse it as `types/id-malformed` refuses an identifier the grammar refuses.

**Reason:** each heads a permission or scope family, so a type under it could be written and never granted.

**Tests:** `compliance/namespace.test.ts › refuses a two-segment type under every root the grammar reserves`, `› still answers unknown_type for a publisher root that merely looks reserved`, `› refuses to register a type under a root the grammar reserves`.

### `types/id-reserved-namespace`

If a credential holding `metadata.types:write` sends `POST /types` with `fields` and a valid identifier under `core`, `system` or `marfa`, then the server MUST answer `403 forbidden` with `details.namespace` naming the root, whatever its type map grants.

**Tests:** `compliance/namespace.test.ts › refuses %s.* registration from the broadest credential the suite holds`, `› refuses a reserved-namespace registration from a narrower credential too`.

### `types/id-reserved-common`

If a credential holding `metadata.types:write` sends `POST /types` with `fields` and a valid identifier under `common`, then the server MUST answer `403 forbidden` with `details.namespace` `common` and a message naming `marfa plugins install`, whatever its type map grants.

**Reason:** `common.*` holds the shared types a plugin brings, so the only way to add a new one is to install that plugin. The permission check comes first: a credential without `metadata.types:write` is refused as `types/register-permission` says, naming the permission and not the namespace. A type already registered under `common` is changed under the ordinary rules, and an archive that holds one restores it (`archive/restore-common-types`). `marfa types check` judges an identifier as this statement does (`cli/types-check-judges`).

**Tests:** `compliance/namespace.test.ts › refuses common.* registration from the broadest credential and a narrower one, naming the way in, where the same body under user.* registers`, `› refuses a common.* registration from a key that holds read only on type metadata, naming the permission and not the namespace`, `device/types-check.test.ts › refuses a loosened minimum and a reserved root`.

### `types/id-root-not-prefix`

The server MUST judge a reserved root by the whole first segment, so `core-pub`, `keys-pub` or `common-pub` is an ordinary root.

**Tests:** `compliance/publisher-types.test.ts › reserved-root prefix-match heuristic does not false-positive`, `› registers a publisher type whose root only looks reserved`, `compliance/namespace.test.ts › still answers unknown_type for a publisher root that merely looks reserved`, `› refuses common.* registration from the broadest credential and a narrower one, naming the way in, where the same body under user.* registers`.

## Registering a type

### `types/register`

When a key sends `POST /types` with an `id` and `fields` it may register, the server MUST answer `201` with the type as stored, bare, as `GET /types/{id}` answers it.

**Tests:** `compliance/type-registry.test.ts › registers a new custom type`, `compliance/types.test.ts › registers a custom type`.

### `types/register-effective`

When a type is registered, the server MUST list it at `GET /types`, answer it at `GET /types/{id}` and validate items of it against it.

**Tests:** `compliance/type-label.test.ts › label appears in type list`, `› register custom type with label`, `compliance/type-registry.test.ts › creates item with valid properties for a registered type`, `› rejects item with invalid properties for a registered type`.

### `types/register-permission`

If a key without `metadata.types:write` sends `POST /types`, then the server MUST answer `403 forbidden` with `details.metadata_subresource` `types`.

**Tests:** `compliance/type-registry.test.ts › rejects type registration from a key without metadata.types:write`.

### `types/user-namespace`

Where a credential may register types and its type map grants write on `user.*`, the server MUST register each `user.<name>` type it sends, whether the credential is a key or an app's sign-in.

**Reason:** `user.*` holds the owner's own types on this Marfa. The owner's approval of an app's `user.*` grant is the control, and `provenance.created_by` records which sign-in made a type (`types/creator-snapshot`). Nothing else restricts who registers one.

**Tests:** `compliance/user-types.test.ts › registers a user type for an app the owner granted user.* write, recording the app as its creator`, `› refuses the same registration to an app the owner granted no user.* write`.

### `types/register-reach`

If a key whose type map does not grant write on an identifier sends `POST /types` for it, then the server MUST answer `403 type_not_permitted` naming the identifier, whether or not another key registered it.

**Reason:** one key cannot take an identifier first and leave the key it was meant for unable to register it.

**Tests:** `compliance/type-registry.test.ts › registers only the ids the key's own type map grants write on`, `› refuses an identifier another key registered with 403 to a key whose map does not reach it`.

### `types/register-reach-scope`

When the server refuses `POST /types` under `types/register-reach` for an identifier whose own write scope an app cannot be granted, because nothing registered the identifier, the server MUST name in `details.required_scope` the narrowest namespace wildcard covering the identifier that an app can be granted, where there is one.

**Reason:** an unregistered identifier has no scope of its own, so without the wildcard an app signed in through OAuth could not be asked for what lets it register the identifier.

**Tests:** `compliance/type-registry.test.ts › names the namespace wildcard an app can be granted when a key may not register a new identifier`.

### `types/register-duplicate`

If `POST /types` names a valid schema under an identifier already registered, then the server MUST answer `409 type_exists`.

**Tests:** `compliance/type-registry.test.ts › rejects duplicate type registration with 409`, `compliance/types.test.ts › refuses a duplicate registration with a bad schema as the bad schema`.

### `types/register-no-fields`

If `POST /types` names no `fields`, then the server MUST answer `400 missing_required_field`.

**Tests:** `compliance/types.test.ts › rejects type registration without fields`.

### `types/register-no-id`

If `POST /types` names `fields` and no `id`, then the server MUST answer `400 invalid_schema`.

**Tests:** `compliance/types.test.ts › refuses a registration with no id as an invalid schema`.

### `types/field-shadows-item`

If `POST /types` or `PUT /types/{id}` declares a field that the stored type does not, named `id`, `type`, `state`, `tier`, `properties`, `created_at`, `updated_at`, `occurred_at`, `source`, `source_id`, `version`, `schema_version`, `app_url`, `web_url`, `capture_latitude`, `capture_longitude`, `trashed_at`, `restored_at`, `trashed_by_cascade`, `trashed_with`, `trashed_by_server`, `last_activity_at`, `read_only` or `read_only_reason`, then the server MUST answer `400 property_shadows_field` naming each such field.

**Reason:** an item would carry two values under one key, with nothing to say which is authoritative. A type stored before its name was reserved keeps the field (`types/replace-reserved-name-held`, `archive/restore-definition-earlier`), and `items/property-named-as-own-field` says where each value is read.

**Tests:** `compliance/types.test.ts › rejects type registration whose property name shadows a first-class Item field`, `› refuses each field named like one every item has`, `› refuses a replacement whose property name shadows a first-class Item field, as registration does`.

### `types/replace-reserved-name-held`

When `PUT /types/{id}` declares a field whose name `types/field-shadows-item` lists and which the stored type already declares, the server MUST NOT refuse the replacement for that name.

**Reason:** a release may reserve a name that a type already uses, and its owner must still be able to change the rest of the type.

**Tests:** `compliance/restore-definitions.test.ts › takes a replacement that keeps a field of a reserved name, and refuses one that adds another`.

### `types/refused-unchanged`

If the server refuses `POST /types` or `PUT /types/{id}`, then the server MUST leave the registry as it was.

**Tests:** `compliance/version-policy.test.ts › refuses the same on a replacement and keeps the type as it was`, `› names the field on a replacement that breaks the version policy, and registers nothing on a create`.

### `types/write-race`

When `POST /types`, `PUT /types/{id}` or `DELETE /types/{id}` races another registry write, the server MUST judge each against the registry as it stands when that write lands.

**Reason:** a parent deleted while a child registers, a child registered while its parent is deleted, or two re-parents closing a loop would otherwise leave a registry no single write could make.

**Tests:** `compliance/write-order.test.ts › refuses a child whose parent was deleted while registration waited`, `› refuses a parent deletion after a child registers`, `› refuses the second reparent that would close a loop`.

### `types/label`

When `POST /types` or `PUT /types/{id}` names no `label`, or an empty one, the server MUST give the type one made from the last segment of its identifier, with each hyphen and underscore made a space and each word capitalized.

**Tests:** `compliance/type-label.test.ts › register custom type without label`, `› makes a label from the identifier when a replacement names none`.

### `types/label-kept`

When `POST /types` or `PUT /types/{id}` names a non-empty `label`, the server MUST store it and answer it on every read of the type.

**Tests:** `compliance/type-label.test.ts › register custom type with label`, `› label appears in type list`.

### `types/plural`

When the definition stored for a type names no `plural`, or an empty one, the server MUST answer on every `GET /types/{id}`, and in the answer to `POST /types` and `PUT /types/{id}`, a plural made from its current label: a label that ends in a lowercase consonant and `y` takes `ies` in place of the `y`, a label that ends in `s`, `x`, `z`, `ch` or `sh` takes `es`, and any other label takes `s`.

**Reason:** an app names a list of a type's items, such as a sidebar's "Notes", and takes the name from Marfa rather than making its own from the identifier. `GET /types` answers only a plural a type declares (`types/list-declared-plural`). The rule is the regular English one, so `Story` makes `Stories` and `URL` makes `URLs`; a word it gets wrong, such as `Person`, is named by its type (`types/plural-kept`). A subtype's plural comes from its own label, never from its parent's plural.

**Tests:** `compliance/type-label.test.ts › makes a plural from the label when a type names none`, `› keeps a plural the type names`.

### `types/plural-kept`

When `POST /types` or `PUT /types/{id}` names a non-empty `plural`, the server MUST store it and answer it on every read of the type, `GET /types` included.

**Tests:** `compliance/type-label.test.ts › keeps a plural the type names`, `compliance/type-evolution.test.ts › admits a change to the plural and to a kept field's labels on metadata.types:write alone`.

### `types/field-label`

When a credential sends `GET /types/{id}` for a registered type, the server MUST answer a `label` for each field and for each member of a field's entries: the one the nearest type names, the type itself first and then its ancestors in turn, else one made from the field's or member's name as `types/label` makes one from an identifier's last segment.

**Reason:** an app shows a field by a name for people, such as "Due At" for `due_at`, and takes it from Marfa so that every app shows the same one. A subtype that declares an inherited field again without a label keeps the label above it, and a subtype's own label applies to it and its subtypes, never to its parent.

**Tests:** `compliance/type-label.test.ts › answers a field's own label, and one made from the name of a field or member that names none`, `› answers the nearest field label a type above names, and a child's own in its place`.

### `types/list-declared-label`

When `GET /types` lists a type, the server MUST answer the `label` of each field and member that the type itself declares, and none it only inherits or makes from a name.

**Reason:** a working copy resolves each type from the listing as `GET /types/{id}` does (`device/catalog-type-read`), and a made or inherited label listed as the type's own could not be told from a declared one, so it would take the place of a label a type above names. `GET /types/{id}` answers the label each field is shown by (`types/field-label`).

**Tests:** `compliance/type-label.test.ts › lists only the field labels a type declares`.

### `types/list-declared-plural`

When `GET /types` lists a type, the server MUST answer the `plural` the type itself declares, and none when it declares none.

**Reason:** a working copy makes the plural of each type from the listing as `GET /types/{id}` does (`device/catalog-type-read`), and a made plural listed as the type's own could not be told from a declared one, so it would freeze at the label the type had when listed. It is the same rule as for field labels (`types/list-declared-label`). `GET /types/{id}` answers the plural a type is shown by (`types/plural`).

**Tests:** `compliance/type-label.test.ts › lists only the plural a type declares`.

### `types/label-refused`

If `POST /types` or `PUT /types/{id}` names a `label` or `plural` for the type, or a `label` for a field or a member of a field's entries, that is not a string or is longer than 100 characters counted as Unicode code points, then the server MUST answer `400 invalid_schema` naming it.

**Reason:** a label is a short name an app shows in a list, a heading or a form; a longer text is a `description`.

**Tests:** `compliance/type-label.test.ts › refuses a label or plural longer than 100 characters or not text`.

### `types/app-vendor-bound`

When an app's sign-in or a key an app made registers the first type under an `app.<vendor>` namespace no app holds, the server MUST give the vendor to the app's OAuth client in the same write.

**Reason:** a vendor is an app's own machinery, so it belongs to the app that made it, and the owner moves it with `PUT /app-vendors/{vendor}` (`keys-and-oauth/app-vendor-move`).

**Tests:** `compliance/app-vendors.test.ts › gives the vendor to the app that registered the first type under it`, `› gives an app holding only a vendor's write and metadata.types:write the vendor with its first type, and nothing before it`.

### `types/app-vendor-identity`

When the server gives a vendor to an app's OAuth client, the server MUST bind the vendor to the `software_id` the client registered, or to its `client_id` alone where it registered none.

**Reason:** an app that registers a client at each sign-in and on each computer is told apart from other apps by its `software_id` (RFC 7591 section 2). The value is only a claim, so a client comes to hold a vendor by it only with the owner's approval (`keys-and-oauth/app-vendor-same-app`).

**Tests:** `compliance/app-vendors.test.ts › shares the vendor with a second client of the same software_id once the owner approves it, which then reads its items and replaces its types`, `› shares no vendor with a client of another software_id or of none, and refuses it a type there`.

### `types/app-vendor-identity-upgrade`

When the server upgrades a database that records no `software_id` for a vendor a client holds, the server MUST bind the vendor to the `software_id` that client registered, or to the `client_id` alone where it registered none.

**Tests:** `compliance/upgrade-unknown-maker.test.ts › binds a vendor an app holds to the software_id its client registered, and to the client alone where it registered none`.

### `types/app-vendor-owner-held`

When a credential that is neither an app's sign-in nor a key an app made, a key of unknown maker included (`keys-and-oauth/unknown-maker`), registers the first type under an `app.<vendor>` namespace no one holds, the server MUST hold the vendor for the owner in the same write.

**Reason:** an unheld vendor goes to the first app that registers under it, so a vendor left unheld after the owner's own type would let any app choose that name and reach the owner's items; upgrade and restore hold such a vendor the same way.

**Tests:** `compliance/app-vendors.test.ts › holds for the owner a vendor whose first type a key no app made registers, and refuses it to an app`.

### `types/app-vendor-claimed-refused`

If an app's sign-in or a key an app made registers a type under an `app.<vendor>` namespace the owner holds, or one an app holds that the caller's client does not (`keys-and-oauth/app-vendor-holders`), or a key of unknown maker (`keys-and-oauth/unknown-maker`) registers one under a namespace an app holds, then the server MUST answer `403 forbidden` with `details.namespace` naming `app.<vendor>`.

**Tests:** `compliance/app-vendors.test.ts › refuses another app a type under the vendor with 403 forbidden naming the namespace`, `› moves the vendor to the app named, which then reaches its items in place of the app that held it`, `› holds a vendor two apps made types under for the owner, refuses it to either app, and gives it to the app the owner names`, `› refuses an app granted a vendor's write a type under it while another app or the owner holds it, and gives it neither`, `› shares no vendor with a client of another software_id or of none, and refuses it a type there`, `› gives a client of the same software_id nothing before the owner approves it on a page that named the vendor`.

## Descriptions and guidance

A type's `description` says in one sentence what it is for. Its `guidance` is optional Markdown that tells an agent or an app builder how to use it. Lengths are counted in Unicode code points.

### `types/description-limit`

If `POST /types`, `PUT /types/{id}` or `POST /types/normalize` names a `description` for the type that is longer than 200 Unicode code points, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/description`.

**Reason:** every list of types and every consent screen shows the sentence, so it stays short. Longer text belongs in `guidance`.

**Tests:** `compliance/type-guidance.test.ts › takes a type description at its limit and refuses one over it, counted in code points`.

### `types/field-description-limit`

If `POST /types`, `PUT /types/{id}` or `POST /types/normalize` names a `description` for a field, or for a member of a field's entries, that is longer than 300 Unicode code points, then the server MUST answer `400 invalid_schema` with `details.errors` naming its path.

**Tests:** `compliance/type-guidance.test.ts › takes a field or member description at its limit and refuses one over it, counted in code points`.

### `types/status-word-description`

When `POST /types` or `PUT /types/{id}` is taken with a status word that names a `description` that is not empty, the server MUST keep the description with the word and answer it in `status_values` on `GET /types/{id}` and `GET /types`.

**Reason:** a word's name does not always say when to use it, and a child type reads the words it inherits with their descriptions. A `description` that is an empty string is left out, as for a field.

**Tests:** `compliance/type-guidance.test.ts › keeps a status word's description and reads it on the type and on a child that inherits the word`.

### `types/status-word-description-limit`

If `POST /types`, `PUT /types/{id}` or `POST /types/normalize` names a `description` for a status word that is not a string or is longer than 120 Unicode code points, then the server MUST answer `400 invalid_schema` with `details.errors` naming its path.

**Tests:** `compliance/type-guidance.test.ts › takes a status word description at its limit and refuses one over it or not text`.

### `types/guidance`

When `POST /types` or `PUT /types/{id}` is taken with `guidance` that is not empty, the server MUST keep it with the type and answer it as `guidance` on `GET /types/{id}` and in `GET /types`.

**Tests:** `compliance/type-guidance.test.ts › keeps a type's guidance and reads it back on the type and in the list`.

### `types/guidance-limit`

If `POST /types`, `PUT /types/{id}` or `POST /types/normalize` names `guidance` that is not a string or is longer than 1,000 Unicode code points, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/guidance`.

**Reason:** guidance is read whole by every agent that meets the type, so it stays short.

**Tests:** `compliance/type-guidance.test.ts › takes guidance at its limit and refuses it over the limit, counted in code points, or not text`.

### `types/guidance-app-refused`

If `POST /types`, `PUT /types/{id}` or `POST /types/normalize` names non-empty `guidance` for an `app.*` type, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/guidance`.

**Reason:** an `app.*` type is an app's own machinery, and an app's key could otherwise plant instructions that every agent reads.

**Tests:** `compliance/type-guidance.test.ts › refuses guidance on an app type and takes the same guidance on a user type`.

### `types/guidance-unknown-maker`

If a key of unknown maker (`keys-and-oauth/unknown-maker`) adds, changes or removes a type's `guidance`, then the server MUST answer `403 forbidden` and keep the type as it was, whatever permissions the key holds.

**Reason:** agents read guidance as instructions, and no record says the key is the owner's rather than an app's. A new key the owner mints writes guidance.

**Tests:** `compliance/upgrade-unknown-maker.test.ts › is refused adding, changing or removing a type's guidance, and the type stays as it was`.

### `types/guidance-empty`

If `POST /types` or `PUT /types/{id}` names `guidance` that is an empty string, then the server MUST keep the type with no guidance.

**Tests:** `compliance/type-guidance.test.ts › treats guidance that is an empty string as none`.

### `types/guidance-register-permission`

If a key without `schema.write` sends `POST /types` naming non-empty `guidance` in a definition that the registration otherwise takes, then the server MUST answer `403 forbidden` with `details.required_scope` `schema.write` and `details.changes` listing `guidance`.

**Reason:** guidance tells agents how to fill a type, so adding it is a schema change beyond `metadata.types:write`. A definition the grammar refuses, such as guidance over the limit or on an `app.*` type, is refused with `400` first (`types/guidance-limit`, `types/guidance-app-refused`).

**Tests:** `compliance/type-guidance.test.ts › answers 403 forbidden naming schema.write and guidance to a key with metadata.types:write alone that registers a type with guidance`.

### `types/guidance-app-made`

If a key an app made, including an owner's key an app minted with `owner_key: true`, that holds `schema.write` sends `POST /types` or `PUT /types/{id}` that would add, change or remove a type's `guidance`, then the server MUST answer `403 forbidden` with `details.changes` listing `guidance` and write nothing.

**Reason:** agents read guidance as instructions, so a person decides what it says. A key has no sign-in to renew, so only a key the owner made writes guidance; an owner's key an app minted reaches what the owner gave it, but an app still chose what it says. A key no record names a maker for counts as one an app made (`types/guidance-unknown-maker`). The same key may still make and change the types themselves.

**Tests:** `compliance/guidance-step-up.test.ts › writes guidance through a key the owner made, and refuses a key an app made 403 with details.changes at a registration and an install`, `compliance/plugins.test.ts › refuses guidance to an owner's key an app minted, on registration and on install, and takes both without it`.

### `types/guidance-app-recent`

When an app's access token that holds `schema.write` and write on the type and on each non-platform parent the request names, and whose browser session began at most 900 seconds before the request, sends `POST /types` or `PUT /types/{id}` that adds, changes or removes a type's `guidance`, the server MUST store the type with that guidance.

**Reason:** agents read guidance as instructions, so a person decides what it says. A recent sign-in proves the owner is present at this app now, as a restore asks (`keys-and-oauth/step-up-recent`). A restore that admits the token stores an archive's guidance the same way (`archive/restore-type-guidance`).

**Tests:** `compliance/guidance-step-up.test.ts › adds, changes and removes guidance at POST /types and PUT /types/{id} when its owner signed in within fifteen minutes`, `› writes guidance at exactly fifteen minutes after its owner signed in and is challenged one millisecond later`.

### `types/guidance-app-challenge`

If an app's access token that holds `schema.write` and write on the type and on each non-platform parent the request names, and whose browser session began more than 900 seconds before the request or after it, sends `POST /types` or `PUT /types/{id}` that would add, change or remove a type's `guidance`, then the server MUST answer `401 insufficient_user_authentication` with `details.max_age` set to `900`.

**Reason:** the app sends the person to sign in again and retries with the new token, as for the acts of `keys-and-oauth/step-up-challenge`, and the answer carries the header of `keys-and-oauth/step-up-challenge-header`. A refreshed token keeps the date of its sign-in (`keys-and-oauth/step-up-refresh-keeps`).

**Tests:** `compliance/guidance-step-up.test.ts › is challenged at POST /types and PUT /types/{id} with 401 insufficient_user_authentication, max_age and the header once its owner signed in more than fifteen minutes ago, and writes nothing`, `› writes guidance at exactly fifteen minutes after its owner signed in and is challenged one millisecond later`, `› is challenged when its owner's sign-in is dated after the request, as when the server's clock is set back`, `› keeps its owner's sign-in time through a refresh, so the refreshed token is challenged at guidance fifteen minutes after the sign-in`.

### `types/guidance-app-writes-nothing`

When the server answers `POST /types` or `PUT /types/{id}` with `401 insufficient_user_authentication`, the server MUST leave the type registry as it was.

**Reason:** as `keys-and-oauth/step-up-writes-nothing` holds for the acts that need a recent sign-in, the retry after a new sign-in makes the whole change.

**Tests:** `compliance/guidance-step-up.test.ts › is challenged at POST /types and PUT /types/{id} with 401 insufficient_user_authentication, max_age and the header once its owner signed in more than fifteen minutes ago, and writes nothing`.

### `types/guidance-app-permission-first`

If an app's access token without `schema.write` sends `POST /types` or `PUT /types/{id}` that would add, change or remove a type's `guidance`, then the server MUST answer `403 forbidden` with `schema.write` in `details.required_scope` and no `WWW-Authenticate` header, however long ago its browser session began.

**Reason:** a new sign-in would not give the token the permission (`keys-and-oauth/step-up-permission-first`).

**Tests:** `compliance/guidance-step-up.test.ts › refuses an app's token without schema.write 403 naming it, never a challenge, however long ago its owner signed in`.

### `types/guidance-app-reach-first`

If an app's access token that holds `schema.write` and write on a type, but not write on a non-platform parent that `POST /types` or `PUT /types/{id}` names, sends that request so that it would add, change or remove the type's `guidance`, then the server MUST answer `403 type_not_permitted` with `details.grant` naming that parent and no `WWW-Authenticate` header, however long ago its browser session began.

**Reason:** a new sign-in would not grant write on the parent (`types/parent-reach`), so a challenge would send the person to sign in for nothing and, over MCP, mark the app for renewal (`mcp/save-type-guidance-reach-first`).

**Tests:** `compliance/guidance-step-up.test.ts › refuses a stale app that may write the type but not its parent with 403 type_not_permitted and no challenge, on register and on replace`.

### `types/guidance-unchanged-no-challenge`

When an app's access token whose browser session began more than 900 seconds before the request sends `PUT /types/{id}` that leaves the type's `guidance` as stored, the server MUST judge the replacement without regard to when the session began.

**Reason:** only a change to guidance needs the owner present; the rest of a type is written as the token's permissions allow.

**Tests:** `compliance/guidance-step-up.test.ts › is not challenged at a replacement that leaves the type's guidance as stored, however long ago its owner signed in`.

### `types/guidance-register-no-write`

If a key without `schema.write` sends `POST /types` naming non-empty `guidance`, then the server MUST NOT register the type.

**Tests:** `compliance/type-guidance.test.ts › registers no type for a key with metadata.types:write alone that names guidance, though the same type registers without it and with schema.write`.

### `types/guidance-replace-permission`

If a key without `schema.write` sends `PUT /types/{id}` that adds, changes or removes the type's `guidance` and that the replacement otherwise takes, then the server MUST answer `403 forbidden` with `details.required_scope` `schema.write` and `details.changes` listing `guidance`.

**Reason:** a replacement the grammar refuses, or one that keeps text over a limit (`types/limits-replace-stored`), is refused with `400` first.

**Tests:** `compliance/type-guidance.test.ts › answers 403 forbidden naming schema.write and guidance to a key with metadata.types:write alone whose replacement adds, changes or removes guidance`.

### `types/guidance-replace-no-change`

If a key without `schema.write` sends `PUT /types/{id}` that adds, changes or removes the type's `guidance`, then the server MUST leave the type as stored.

**Tests:** `compliance/type-guidance.test.ts › leaves a type as stored when a key with metadata.types:write alone replaces its guidance, though schema.write lands each replacement`.

### `types/guidance-unchanged`

When a key without `schema.write` sends `PUT /types/{id}` that leaves the type's `guidance` as stored, the server MUST NOT refuse it under `types/guidance-replace-permission`.

**Reason:** a value that is the same is not a change, and a connector that holds no `schema.write` must keep updating the types it registered. Whether the replacement is otherwise taken is decided by `types/evolve-schema-change` and `types/limits-replace-stored`.

**Tests:** `compliance/type-guidance.test.ts › lets a key with metadata.types:write alone replace a guided type when its guidance stays as it is`.

### `types/guidance-ancestors`

When a credential sends `GET /types/{id}` for a type with ancestors that carry guidance, the server MUST answer `ancestor_guidance`, one `{ type, guidance }` for each ancestor that carries guidance, nearest first, and leave `ancestor_guidance` out where none does.

**Reason:** guidance from ancestors tells a reader how to use the type within its family.

**Tests:** `compliance/type-guidance.test.ts › reads the guidance of the types above, nearest first, leaving out one that carries none`.

### `types/guidance-ancestors-current`

When the guidance of a type changes after a type below it is registered, the server MUST answer the changed guidance in `ancestor_guidance` on `GET /types/{id}` for the type below.

**Tests:** `compliance/type-guidance.test.ts › reads an ancestor's guidance as it is now, after the child was registered`.

### `types/guidance-write-back`

If `PUT /types/{id}` names `ancestor_guidance`, as a read of the type answers it, then the server MUST take the replacement and store none of it.

**Reason:** a person replaces a type with what they read, as for `provenance`.

**Tests:** `compliance/type-guidance.test.ts › takes a read of a type written back, without storing its ancestors' guidance`.

### `types/limits-replace-stored`

If `PUT /types/{id}` names text over a limit of `types/description-limit`, `types/field-description-limit`, `types/status-word-description-limit` or `types/guidance-limit` that the type already holds, then the server MUST answer `400 invalid_schema` naming it.

**Reason:** a type stored over a limit reads as it is (`archive/restore-type-text-limits`), and a replacement of it, unchanged or not, is taken only once the text is within the limits.

**Tests:** `compliance/type-guidance-restore.test.ts › reads a type stored over the limits as it is, and refuses a replacement that keeps the text until it is within`.

### `types/shipped-text-limits`

The server MUST ship every type, field and status word with a `description` within the limits a registration is held to.

**Tests:** `compliance/type-guidance.test.ts › ships every type, field and status word within the description limits`.

## Guarding a write with a revision

A type's `revision` is an opaque string that names what is stored for the type: its stored definition and owner icon, the stored definitions and owner icons of the ancestors it inherits from, and its provenance. A writer that read a type sends the `revision` back to refuse its write if the type has changed since.

### `types/revision-read`

Where a type's parent chain resolves, when a credential reads the type through `GET /types/{id}` or `GET /types`, or a write of the type answers it, the server MUST answer the type with a `revision`.

**Tests:** `compliance/type-revision.test.ts › is answered by every read of a type, and equals across them`.

### `types/revision-equal`

While what is stored for a type is the same, the server MUST answer the same `revision` for it, whichever door answers and whether or not the type was deleted and registered again in between with the same content by the same credential.

**Reason:** a writer compares a `revision` it read earlier, so equal stored content that carried a different one would refuse a write that loses nothing. Equal stored content has an equal `revision` by design, so a type registered again with the same content by the same credential is the type a writer read.

**Tests:** `compliance/type-revision.test.ts › is answered by every read of a type, and equals across them`, `› goes stale when the owner's icon alone changes`, `› is the same after a type is deleted and registered again with the same content by the same credential`.

### `types/revision-changes`

When the stored definition of a type, its owner's icon, its provenance, or the stored definition or owner icon of an ancestor changes, the server MUST answer a different `revision` for the type, including when the change is one that a read of the type folds into what it inherits.

**Reason:** the `revision` covers what is stored, not what a read presents. A change that a presented form folds away, such as a role or a field the type restates from its parent, would otherwise keep the `revision`, and a stale write would revert it.

**Tests:** `compliance/type-revision.test.ts › goes stale when the owner's icon alone changes`, `› goes stale when the author's icon changes under an owner icon, so a stale write cannot restore the old one`, `› goes stale when a type it inherits from changes`, `› goes stale when a write removes only what the resolved type folds away, so a stale write cannot revert it`, `› answers 409 version_conflict to the second of two writers that read the same revision, and leaves the first writer's type`.

### `types/revision-put-stale`

If `PUT /types/{id}` names a `revision` that is not the type's current one, then the server MUST answer `409 version_conflict` with the type's current `revision` in `error.details.revision` where it has one, whether or not `force` is `true`.

**Reason:** an app that reads a type, changes one field and sends it back would otherwise revert a change another writer made in between. The `version` of a type is its author's own number and is never compared.

**Tests:** `compliance/type-revision.test.ts › answers 409 version_conflict to the second of two writers that read the same revision, and leaves the first writer's type`, `› refuses a stale revision with force=true too, and writes nothing`.

### `types/revision-put-unchanged`

If `PUT /types/{id}` answers `409 version_conflict` for a stale `revision`, then the server MUST NOT change the type or record an audit entry for the write.

**Tests:** `compliance/type-revision.test.ts › answers 409 version_conflict to the second of two writers that read the same revision, and leaves the first writer's type`, `› refuses a stale revision with force=true too, and writes nothing`.

### `types/revision-put-current`

When `PUT /types/{id}` names the type's current `revision` and the replacement is otherwise accepted, the server MUST replace the type and answer it with its new `revision`.

**Tests:** `compliance/type-revision.test.ts › is answered by every read of a type, and equals across them`, `› answers 409 version_conflict to the second of two writers that read the same revision, and leaves the first writer's type`.

### `types/revision-not-stored`

When `PUT /types/{id}` names the type's current `revision`, the server MUST judge and store the definition as if the body carried no `revision`.

**Reason:** the `revision` a type answers is computed from what is stored, so a stored copy would only go stale.

**Tests:** `compliance/type-revision.test.ts › is never stored: a write that names it leaves the revision the same content has without it, and a revision in the body is dropped`.

### `types/revision-delete-stale`

If `DELETE /types/{id}` names a `revision` query parameter that is not the type's current one, then the server MUST answer `409 version_conflict` with the type's current `revision` in `error.details.revision` where it has one, and keep the type, whether or not `force` is `true`.

**Tests:** `compliance/type-revision.test.ts › makes DELETE /types/{id} refuse a stale revision and keep the type, and delete on the current one`.

### `types/revision-required`

If a `PUT /types/{id}` or a `DELETE /types/{id}` names no `revision` for a type that a read answers with one, then the server MUST answer `400 missing_required_field` with `details.field` `revision`.

**Reason:** a writer that names none can overwrite or remove another writer's change without either being told.

**Tests:** `compliance/type-revision.test.ts › refuses a replacement and a delete that name no revision with 400 missing_required_field, changing nothing`.

### `types/revision-required-unchanged`

If the server refuses a `PUT /types/{id}` or a `DELETE /types/{id}` because it names no `revision`, then the server MUST NOT change or remove the type.

**Tests:** `compliance/type-revision.test.ts › refuses a replacement and a delete that name no revision with 400 missing_required_field, changing nothing`.

### `types/revision-unread`

Where a type's stored definition does not read, when a `PUT /types/{id}` or a `DELETE /types/{id}` for it names no `revision`, the server MUST judge the write without comparing one.

**Reason:** no read answers such a type with a `revision`, and the writes that repair or remove it have to stay possible.

**Tests:** `compliance/type-chain-unresolvable.test.ts › answers 409 type_chain_unresolvable naming the type, and is corrected by PUT /types/{id}`, `› is removed by a DELETE that names no revision, where the same type refused one while it read`.

## Reading the registry

### `types/read`

When a credential sends `GET /types/{id}` for a registered type, the server MUST answer it with the fields, `version_policy`, `merge_policy` and `retention_policy` its parents give it merged beside its own.

**Tests:** `compliance/type-inheritance.test.ts › a child reads back with the parent's fields merged beside its own`, `compliance/types.test.ts › a runtime-registered custom child type inherits the parent's resolved merge_policy on GET`, `compliance/version-policy.test.ts › reads back field by field from the parent, a field the child declares overriding`, `compliance/retention-policy.test.ts › reads back the window a parent declares, a child's own or null replacing it`.

### `types/list-declared-policy`

When `GET /types` lists a type, the server MUST answer the `version_policy`, `merge_policy` and `retention_policy` the type itself declares, and none it only inherits.

**Reason:** `GET /types/{id}` answers the policies a type is held to (`types/read`); the listing shows what each registration says.

**Tests:** `compliance/version-order.test.ts › lists the version_policy and merge_policy a type declares, and answers the resolved ones for the type itself`, `compliance/retention-policy.test.ts › lists the window a type declares and none it only inherits`.

### `types/read-display-hint`

When a credential sends `GET /types/{id}` for a registered type, the server MUST answer each of `display_hints.title_field`, `display_hints.body_field`, `display_hints.name_from_body` and `display_hints.icon` from the nearest type, the type itself first and then its ancestors in turn, that sets that hint.

**Reason:** a type that names only a body hint still shows its parent's title, and a subtype that names only an icon keeps both of its parent's other hints, so a reader never has to guess which hints a type sets for itself (`device/catalog-type-read`).

**Tests:** `compliance/type-inheritance.test.ts › answers each display hint from the nearest type that sets it`.

### `types/list-declared-hints`

When `GET /types` lists a type, the server MUST answer the `display_hints` the type itself declares, with the icon the owner chose for it (`types/icon-read`), and none it only inherits.

**Reason:** `GET /types/{id}` answers the hints a type is shown by (`types/read-display-hint`); the listing shows what each registration says.

**Tests:** `compliance/type-icons.test.ts › lists the hints a type declares and not those it inherits`.

### `types/list-own-roles`

When `GET /types` lists a type, the server MUST answer in `own_roles` the roles the type itself declares, an empty list when it declares none, beside the `roles` it plays with those its ancestors give it.

**Reason:** a client that changes a type through `PUT /types/{id}` sends the roles the type declares, and `roles` alone cannot tell a role a subtype declares from one its parent also plays; the subtype keeps a role it declares when its parent stops playing it.

**Tests:** `compliance/type-inheritance.test.ts › lists the roles a type declares apart from the roles it plays`.

### `types/body-markdown`

The server MUST keep the field a type names in `display_hints.body_field` as Markdown text, storing its value as sent and never refusing it as malformed Markdown.

**Reason:** an app renders the body as Markdown, and a device reads it as Markdown to make the edges its text names (`folder-documents/body-reference`); the server stores what it is given, so a connector converts HTML to Markdown before it writes.

**Tests:** `compliance/type-icons.test.ts › stores a body field's value as sent, whatever Markdown it holds`.

### `types/icon-name`

If a request to `POST /types`, `PUT /types/{id}` or `POST /types/normalize` carries a `display_hints.icon` that is not an Iconify icon ID, `<set>:<name>`, whose set is `lucide` at `@iconify-json/lucide` 1.2.153 or `simple-icons` at `@iconify-json/simple-icons` 1.2.102 and whose name is one of that version's icons, neither an alias nor one the set marks hidden, then the server MUST answer `400 invalid_schema` naming the member `display_hints.icon`.

**Reason:** an app draws the icon from its own copy of those sets at those versions, so an ID outside them draws nothing. A bare name such as `calendar`, a set not named here, a name the set's version does not have, an alias such as `lucide:alert-circle`, an icon the set marks hidden because it removed it, and a wrong-case or padded ID are all refused alike. Lucide is the set for everything but brand marks, which come from Simple Icons, such as `simple-icons:github`. The lists are `core/marfa-rules/icons/icon-set-lucide.json` and `icon-set-simple-icons.json`, regenerated from the pinned packages.

**Tests:** `compliance/type-icons.test.ts › refuses a display_hints.icon that is not an icon ID from a pinned set on every door that takes a definition`.

### `types/read-missing`

If `GET /types/{id}` or `DELETE /types/{id}` names an identifier nothing registered, or `PUT /types/{id}` names a well-formed one nothing registered, then the server MUST answer `404 type_not_found`, whatever the key's type map.

**Tests:** `compliance/types.test.ts › answers 404 for a type that is not registered`, `compliance/type-registry.test.ts › returns 404 for a non-existent type identifier`, `› answers 404 deleting a type identifier that was never registered`, `› answers 404 to a replacement of a type nothing registered, whatever the key's map`.

### `types/registry-open`

The server MUST answer `GET /types`, `GET /types/{id}` and `GET /edge-types` with the whole registry to every credential, whatever its type map and edge map reach.

**Reason:** a registered type and an unregistered one are already told apart, a schema holds no item data, and a device resolves an inherited field by walking `parent` (`device/catalog-type-read`).

**Tests:** `compliance/unreadable-type-filter.test.ts › lists every type and edge type to a key that reads two types`.

## What a person can create

A type's `creatable` says whether a person can create items of it, so an app offers in its New menu only types a person can add to. A connector registration is live while its key is neither revoked nor expired.

### `types/creatable-listed`

When a credential reads a type through `GET /types/{id}` or `GET /types`, or a write of the type answers it, the server MUST answer the type with a boolean `creatable`.

**Reason:** whether an item is read only is said per item (`items/read-only-answered`), so an app that holds none of a type's items cannot learn it from them.

**Tests:** `compliance/type-creatable.test.ts › answers false for a type only read-only connectors write, to every credential, and true again once the declaration or the key goes`, `compliance/type-creatable.test.ts › answers creatable on a registration and a replacement, and takes a type written back with it, storing none of it`.

### `types/creatable-hidden`

The server MUST answer `creatable` `false` for every `system.*` and `app.*` type.

**Reason:** both are hidden from ordinary listings: no item operation writes a `system.*` type (`items/system-types`), and an `app.*` type is an app's own machinery, which a person does not create.

**Tests:** `compliance/type-creatable.test.ts › answers false for a type only read-only connectors write, to every credential, and true again once the declaration or the key goes`, `compliance/type-creatable.test.ts › answers false for every app.* type, with no connector near it`.

### `types/creatable-shipped`

The server MUST answer `creatable` `true` for every type Marfa ships outside the `system` root.

**Reason:** a person makes their own notes and tasks whatever a connector writes beside them.

**Tests:** `compliance/type-creatable.test.ts › answers false for a type only read-only connectors write, to every credential, and true again once the declaration or the key goes`.

### `types/creatable-read-only`

While at least one live connector registration whose key's type map grants `write` on a type Marfa does not ship, other than an `app.*` type, lists it in `read_only_types`, and every live connector registration whose key's type map grants `write` on it by an entry other than a bare `*` lists it too, the server MUST answer `creatable` `false` for it.

**Reason:** no connector takes what a person creates there to the service the type's items come from.

**Tests:** `compliance/type-creatable.test.ts › answers false for a type only read-only connectors write, to every credential, and true again once the declaration or the key goes`, `compliance/type-creatable.test.ts › answers true while a registration that writes the type carries it back, and false again once that key no longer writes it`, `compliance/type-creatable.test.ts › answers true when the only registration that lists a type has a key that may not write it`, `compliance/type-creatable.test.ts › answers false for a one-way type beside a key that writes it by * alone, unless that key lists it, and true beside one that names it`.

### `types/creatable-no-writer`

While no live connector registration whose key's type map grants `write` on a type Marfa does not ship, other than an `app.*` type, either lists it in `read_only_types` or has that `write` by an entry other than a bare `*`, the server MUST answer `creatable` `true` for it.

**Reason:** a type a connector reaches only through its plugin's mapping (`items/read-only-mapped`) is the owner's own, which a one-way mapping must not close to them, and a key that writes every type by `*` says nothing of any one of them.

**Tests:** `compliance/type-creatable.test.ts › answers false for a type only read-only connectors write, to every credential, and true again once the declaration or the key goes`, `compliance/type-creatable.test.ts › answers true when the only registration that lists a type has a key that may not write it`, `compliance/type-creatable.test.ts › answers true once the only registration's key has expired`, `compliance/type-creatable.test.ts › answers true for a type a connector reaches only through its plugin's mapping`, `compliance/type-creatable.test.ts › answers false for a one-way type beside a key that writes it by * alone, unless that key lists it, and true beside one that names it`.

### `types/creatable-carried-back`

While a live connector registration whose key's type map grants `write` on a type Marfa does not ship, other than an `app.*` type, by an entry other than a bare `*` does not list it in `read_only_types`, the server MUST answer `creatable` `true` for it.

**Reason:** a connector whose key names the type and does not hold it read only takes what a person creates there. A key that writes it by a bare `*` alone writes every type, so one such registration must not open every one-way type.

**Tests:** `compliance/type-creatable.test.ts › answers true while a registration that writes the type carries it back, and false again once that key no longer writes it`, `compliance/type-creatable.test.ts › answers false for a one-way type beside a key that writes it by * alone, unless that key lists it, and true beside one that names it`.

### `types/creatable-current`

When a connector registration's `read_only_types` change, or its key is revoked, expires or has its type map changed, the server MUST answer the next read of the type with the `creatable` that follows.

**Tests:** `compliance/type-creatable.test.ts › answers false for a type only read-only connectors write, to every credential, and true again once the declaration or the key goes`, `compliance/type-creatable.test.ts › answers true while a registration that writes the type carries it back, and false again once that key no longer writes it`, `compliance/type-creatable.test.ts › answers true once the only registration's key has expired`.

### `types/creatable-credential`

The server MUST answer the same `creatable` for a type to every credential.

**Reason:** it says what the instance's connectors take, and nothing of what the caller may write.

**Tests:** `compliance/type-creatable.test.ts › answers false for a type only read-only connectors write, to every credential, and true again once the declaration or the key goes`.

### `types/creatable-revision`

When only a type's `creatable` changes, the server MUST NOT change the type's `revision`.

**Reason:** `creatable` is worked out and never stored, so a write guarded by a `revision` loses nothing to it.

**Tests:** `compliance/type-creatable.test.ts › answers false for a type only read-only connectors write, to every credential, and true again once the declaration or the key goes`.

### `types/creatable-write-back`

If `POST /types`, `PUT /types/{id}` or `POST /types/normalize` names `creatable`, then the server MUST read the definition as if the body carried none.

**Reason:** a client sends back a type as it read it, and a device compares what an app declares with what the instance holds (`device/declared-type-replaced`).

**Tests:** `compliance/type-creatable.test.ts › answers creatable on a registration and a replacement, and takes a type written back with it, storing none of it`, `compliance/type-creatable.test.ts › normalizes a type written back with its creatable as one without, and still refuses a key no type has`.

### `types/creatable-advisory`

The server MUST NOT refuse a write of an item for its type's `creatable`.

**Reason:** `creatable` says what a New menu offers. What a key may write is decided by its permissions, and a connector, an app or a script writes types a person does not create.

**Tests:** `compliance/type-creatable.test.ts › takes an item of a type that is not creatable from a key that may write it`.

## Inheritance

### `types/parent`

When a type names a registered `parent`, the server MUST let its items take the parent's fields.

**Tests:** `compliance/type-inheritance.test.ts › a child reads back with the parent's fields merged beside its own`, `compliance/entity-subtypes.test.ts › person inherits all entity fields`.

### `types/parent-required`

When a parent requires a field, the server MUST require it of its subtypes' items.

**Tests:** `compliance/entity-subtypes.test.ts › requires an entity's name on a person and a place too`.

### `types/parent-unknown`

If `POST /types`, or a `PUT /types/{id}` from a key holding `schema.write` that changes the stored `parent`, names a `parent` nothing registered that the key's type map grants write on, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/type-inheritance.test.ts › refuses a parent nothing registered, and accepts the same child under one that is`, `compliance/type-evolution.test.ts › asks write on a parent nothing registered, before saying it is unknown`.

### `types/parent-chain`

If `POST /types`, or a `PUT /types/{id}` from a key holding `schema.write` that changes the stored `parent`, names a parent `types/parent-reach` admits and would make a type its own ancestor, or give any type more than ten ancestors, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/type-inheritance.test.ts › refuses a parent chain deeper than ten, and a circular one`.

### `types/child-adds`

The server MUST let a subtype add fields, redeclare an inherited field unchanged or with a new `description` or `label`, make an inherited field required, and redeclare an inherited status field with only the words it adds or none.

**Tests:** `compliance/type-inheritance.test.ts › accepts a child type that adds a field not present on the parent`, `› accepts a child that redeclares an inherited field without changing it`, `› accepts a type under core.task that declares its own time zone as text, and refuses one that declares it as a number`, `› lets a child tighten an inherited field to required, and refuses one that loosens it`, `compliance/type-label.test.ts › answers the nearest field label a type above names, and a child's own in its place`.

### `types/child-shape`

If a type would give a field another `type`, `format`, `items_type`, `items_fields`, `searchable`, `max_length`, `max_items` or `enum_values` than a type in its chain gives it, or a status field's words in a way `types/status-inherit` does not take, or make an inherited required field optional, then the server MUST answer `400 inheritance_violation` naming the field.

**Tests:** `compliance/type-inheritance.test.ts › rejects a child type that changes an inherited field shape (inheritance_violation)`, `› rejects a parent gaining a field whose shape differs from one its child declares`, `› lets a child tighten an inherited field to required, and refuses one that loosens it`, `› refuses a replacement of a child that changes an inherited field's shape`, `compliance/thumbnails.test.ts › refuses a parent gaining a thumbnail under a name its child declares as text, and takes one its child declares as a thumbnail`, `compliance/status-groups.test.ts › refuses the inherited status field redeclared as another kind`, `compliance/field-rules.test.ts › refuses a child that changes the members of an inherited list`.

### `types/child-shape-reparented`

If a replacement of a type would give it a parent above which a type below it declares a field of the name of one a type above that parent gives, in a shape `types/child-shape` or `types/child-range-refused` refuses, and that type below does not already declare it in that shape against the types above the replaced type, then the server MUST answer `400 inheritance_violation` naming the type's `parent`.

**Reason:** attaching a type under an ancestor is judged against every type below it, as adding a field to it is (`types/child-shape`). Only a conflict the replacement brings is refused: one already standing below comes from a change above it (`types/conflict-listed`), and a replacement that leaves it as it is makes nothing worse (`types/child-shape-standing-kept`).

**Tests:** `compliance/type-inheritance.test.ts › refuses a replacement that gives a type a parent above which a subtype declares an inherited field in another shape`.

### `types/child-shape-reparented-unchanged`

When the server refuses a replacement under `types/child-shape-reparented`, the server MUST NOT change the type.

**Tests:** `compliance/type-inheritance.test.ts › changes nothing when it refuses a replacement for the parent it would give a type`.

### `types/child-shape-standing-kept`

When a replacement of a type does not declare a field that a type below it declares in a shape `types/child-shape` refuses, or gives it exactly as the type inherits it (`types/inherited-not-stored`), and that type below already declared it in that shape against the types above the replaced type, the server MUST NOT refuse the replacement for that conflict, whether the replacement keeps the parent or gives the type another parent that gives the field the same shape.

**Reason:** the owner has to be able to edit or move the types between a conflict and its source before the source registers again. The same holds for a status word (`types/status-word-reparented`) and a thumbnail (`types/thumbnail-one-reparented`).

**Tests:** `compliance/type-standing-conflicts.test.ts › takes a move between parents that give the same, and a relabel, for %s`, `› takes the type written back as it was read, for %s`, `› takes a replacement that declares something no type below holds, for %s`, `› refuses a replacement that declares what the type below declares, for %s`.

### `types/child-range`

The server MUST let a subtype add a `minimum` or a `maximum` to an inherited `number` or `integer` field that has none, and narrow an inherited range by raising its `minimum` or lowering its `maximum`.

**Reason:** a parent's items must stay valid as the parent's own, so a reader that relies on the parent's range is never surprised by a child.

**Tests:** `compliance/field-rules.test.ts › takes a child that tightens an inherited range, and refuses one that loosens it`.

### `types/child-range-refused`

If a type would give a `number` or `integer` field a `minimum` below, or a `maximum` above, the one a type in its chain gives it, or no `minimum` or `maximum` where that type gives one, or a replacement of a type would leave a subtype's range looser than the type's own, then the server MUST answer `400 inheritance_violation` naming the field.

**Tests:** `compliance/field-rules.test.ts › takes a child that tightens an inherited range, and refuses one that loosens it`, `› refuses a parent replacement that leaves a child's range looser`.

### `types/inherited-not-stored`

When `POST /types` or `PUT /types/{id}` gives a field, or a member of `version_policy`, `merge_policy` or `retention_policy`, exactly as the type inherits it from the types above it, the server MUST answer the type on `GET /types` without that field or member, unless `types/inherited-plugin-rewritten` keeps it.

**Reason:** `GET /types/{id}` answers what a type inherits beside what it declares, so a caller that writes back what it read sends both. Stored as the type's own, the inherited part would stop following the types above, and a newer version of the type's plugin would be refused for leaving out a field the plugin never declared (`plugins/update-only-adds`). A type that sets a field differently and is later sent the inherited one follows the types above again.

**Tests:** `compliance/type-write-back.test.ts › lets its plugin's newer version install after a label changed`, `› stores no inherited field or policy member, and reads the same`, `› stores an inherited field that differs, and follows the parent again once it is sent as inherited`, `› stores only the policy members that differ`, `› compares with the nearest type above that gives the field`.

### `types/inherited-order-kept`

When `POST /types` or `PUT /types/{id}` leaves a field out of the stored type under `types/inherited-not-stored`, the server MUST keep the type's other fields in the order the write gave them.

**Reason:** a new item answers its properties in the order of its type's fields (`items/property-order-create`), so that order is what a person sees.

**Tests:** `compliance/type-write-back.test.ts › keeps the order of a type's own fields when it leaves an inherited one out`.

### `types/save-type-removal-order`

When the MCP tool `marfa_save_type` removes a field or a table from a type, the server MUST keep the type's other fields and tables in their order.

**Reason:** a new item answers its properties in the order of its type's fields (`items/property-order-create`), so that order is what a person sees.

**Tests:** `compliance/type-tables.test.ts › keeps the order of the fields and tables that remain when marfa_save_type removes one`.

### `types/inherited-by-meaning`

When the server decides whether a definition gives a field exactly as the type inherits it, the server MUST treat as the same a member left out and its default, a `label` left out and the one the field reads as, a status field's `description` or `status_values` left out and the inherited one, and members given in another order.

**Tests:** `compliance/type-write-back.test.ts › judges a field by what it means: a default left out or written, and members in any order`, `› stores no inherited field or policy member, and reads the same`.

### `types/inherited-differs`

When `POST /types` or `PUT /types/{id}` gives an inherited field that differs in any part from the one the type inherits, with a schema no other rule of this chapter refuses, the server MUST store the field as the type's own.

**Tests:** `compliance/type-write-back.test.ts › stores an inherited field that differs, and follows the parent again once it is sent as inherited`, `› judges a field by what it means: a default left out or written, and members in any order`.

### `types/inherited-plugin-kept`

When a plugin is installed, the server MUST keep as the type's own each field, and each member of `version_policy`, `merge_policy` or `retention_policy`, that the plugin's definition gives exactly as the type inherits it.

**Reason:** a newer version is compared with the type as stored (`plugins/update-only-adds`, `plugins/update-owner-windows`), so a declaration the server left out would read as one the owner removed.

**Tests:** `compliance/type-write-back.test.ts › keeps the declaration when it is installed and when it is written back, and takes the next version`.

### `types/inherited-plugin-rewritten`

When `PUT /types/{id}` gives a field or a policy member exactly as the type inherits it, and the installed plugin's definition of the type names that field or member, whatever it gives it, or the plugin is removed and the type as stored names it, the server MUST keep it as the type's own.

**Reason:** the plugin's next version is compared with the type as stored. Left out, a range the owner widened to the inherited one would be narrowed again without a word.

**Tests:** `compliance/type-write-back.test.ts › keeps the declaration when it is installed and when it is written back, and takes the next version`, `› keeps the declaration through a write after the plugin is removed, and installs again`, `› refuses a version that narrows it again after the owner widened it to what it inherits`, `› refuses to install the plugin again over a range its owner widened to what it inherits while it was removed`.

### `types/inherited-values-kept`

When a replacement no longer stores a field under `types/inherited-not-stored`, the server MUST leave each item of the type as it is, at its version.

**Tests:** `compliance/type-write-back.test.ts › keeps the values items hold under a field it does not store`.

### `types/listing-subtree`

When a listing names a type, the server MUST answer the items of that type, of every type whose identifier begins with it and a dot, and of every type whose chain of `parent` reaches it.

**Tests:** `compliance/entity-subtypes.test.ts › querying core.entity returns all entity subtypes`, `› querying core.entity.person returns only persons`, `compliance/types.test.ts › selects a type filter's items by identifier and by declared parent alike`.

### `types/custom-lifecycle`

The server MUST hold an item of a registered type to the lifecycle of `items/transition`.

**Tests:** `compliance/types.test.ts › items of a custom type follow the universal lifecycle`.

### `types/conflict-listed`

While a registered type declares a field in a shape `types/child-shape` refuses against a type in its chain, when a caller sends `GET /types`, the server MUST give that type's entry a `conflicts` list with one entry for the field, naming its `field`, the first `attribute` that differs, the type `inherited_from`, and what that type gives (`inherited`) and the registered type declares (`declared`).

**Reason:** a build that ships a field on a type can leave a registered type below it in conflict, a state the registration doors refuse (`types/child-shape`) and so cannot produce. The owner sees which types need their source to change before that source registers them again and meets the refusal.

**Tests:** `compliance/type-conflicts.test.ts › lists the field it declares in another shape, and nothing for a type that agrees`, `compliance/type-conflicts-thumbnail.test.ts › lists a text field named thumbnail as a conflict with the inherited thumbnail`.

### `types/conflict-thumbnail`

While a registered type declares a thumbnail field under a name other than the thumbnail a type in its chain declares, when a caller sends `GET /types`, the server MUST give that type's entry a `conflicts` entry for the field, naming it as its `field`, `thumbnail` as the `attribute`, the type `inherited_from`, and the two thumbnails as `inherited` and `declared`.

**Reason:** a build that gives a shipped type a thumbnail can leave a registered type below it with a second one, a state `types/thumbnail-one` refuses at the registration doors and so cannot produce. The owner sees which types need their source to change.

**Tests:** `compliance/type-conflicts-thumbnail.test.ts › lists a second thumbnail under another name as a conflict`.

### `types/conflict-absent`

While no field of a registered type conflicts with a type in its chain, the server MUST omit `conflicts` from that type's entry in `GET /types`.

**Tests:** `compliance/type-conflicts.test.ts › lists the field it declares in another shape, and nothing for a type that agrees`, `compliance/type-conflicts-thumbnail.test.ts › keeps the shipped parent and a subtype that agrees free of conflicts`.

### `types/conflict-items-served`

While a registered type conflicts with a type in its chain, the server MUST keep answering reads and listings of its items as it does for a type that does not.

**Tests:** `compliance/type-conflicts.test.ts › keeps its items readable and listable`, `compliance/type-conflicts-thumbnail.test.ts › keeps serving the items of both`.

### `types/conflict-clears`

When a registered type is replaced with a definition whose fields agree with the types in its chain, the server MUST omit `conflicts` from its entry in the next `GET /types`, without a restart.

**Tests:** `compliance/type-conflicts.test.ts › stops listing the conflict once the type declares the shape above, with no restart`.

## Merge policy

### `types/merge-policy`

When a type names a `merge_policy` of a `default` and per-field strategies, each `last_writer_wins` or `keep_both_copies`, the server MUST store it and answer it on `GET /types/{id}` merged through the parent chain, a field the type names overriding its parents.

**Tests:** `compliance/types.test.ts › POST /types accepts a custom type with a valid merge_policy`, `› GET /types/core.note returns the artifact-declared merge_policy`, `› a core child type exposes the parent's resolved merge_policy on GET`, `› a runtime-registered custom child type inherits the parent's resolved merge_policy on GET`, `correctness/merge-policy.test.ts › a child of core.note can override body from keep_both_copies to last_writer_wins`.

### `types/merge-policy-refused`

If a `merge_policy` names a field the type does not declare or inherit, or a strategy other than `last_writer_wins` and `keep_both_copies`, then the server MUST answer `400 invalid_schema`.

**Tests:** `compliance/types.test.ts › POST /types rejects a merge_policy referencing an unknown field`, `› POST /types rejects a merge_policy with an unknown strategy`, `› refuses a merge_policy naming an unknown field or strategy on a replacement too`.

## Field definitions

### `types/field-grammar`

If a type names a field definition with an unknown `type` or `format`, an `enum` whose `enum_values` is missing or empty or holds a value that is not a string, a status field `types/status-refused` refuses, an `array` with no `items_type`, an `items_type` that names no field type, or a `max_length` or `max_items` that is not a whole number of at least 1 or on a type it does not apply to, a `max_length` on a `string` field whose `format` is `currency`, or a `minimum`, `maximum` or `items_fields` that `types/range-refused` or `types/items-fields-refused` refuses, or the type names `states`, `default_state` or `transitions`, a `required` entry naming a field that neither the type nor an ancestor declares, a role other than `container`, a `display_hints` `title_field` or `body_field` naming a field neither it nor an ancestor declares, or a `display_hints` `name_from_body` that is not `true` or `false`, then the server MUST answer `400 invalid_schema` naming the member.

**Tests:** `compliance/field-types.test.ts › refuses a field definition the grammar does not take`, `› takes a required entry naming a field only an ancestor declares`, `compliance/field-rules.test.ts › refuses $what with invalid_schema, naming the member`, `› refuses a name_from_body that is not true or false with invalid_schema, naming the member`.

### `types/enum-values-kind`

If a type names `enum_values` on a field, a member of `items_fields` or a table column whose `type` is neither `enum` nor an `array` whose `items_type` is `enum`, then the server MUST answer `400 invalid_schema` naming the member, except as `types/enum-values-kept` and `types/enum-values-restored` allow.

**Reason:** only an `enum` takes its values and checks them (`types/array-items`), so a list on any other field would register as though it held and never be enforced.

**Tests:** `compliance/field-types.test.ts › refuses a field definition the grammar does not take`, `› refuses enum_values on a field that is not an enum on a replacement, and keeps the type as it was`, `compliance/type-tables.test.ts › refuses a column that breaks a rule a field of its kind keeps`.

### `types/enum-values-kept`

When `PUT /types/{id}`, or a change through the MCP tool `marfa_save_type`, leaves a field, a member of `items_fields` or a table column that names `enum_values` on a `type` that is neither `enum` nor an `array` whose `items_type` is `enum` with the `type`, the `items_type` and the `enum_values` the stored type holds for it, the server MUST NOT refuse the replacement for that member under `types/enum-values-kind`.

**Reason:** a type restored with such a list (`types/enum-values-restored`) could otherwise never be changed in any other way. A member the replacement adds, or whose `type`, `items_type` or `enum_values` it changes, is refused.

**Tests:** `compliance/restore-enum-values.test.ts › takes an update that leaves a member as the type holds it, and refuses one that adds or changes a list`.

### `types/enum-values-restored`

When an archive restore carries a type that names `enum_values` on a field, a member of `items_fields` or a table column whose `type` is neither `enum` nor an `array` whose `items_type` is `enum`, the server MUST restore the type as the archive holds it, with every table it declares.

**Reason:** a registration the server accepted before `types/enum-values-kind` stays valid when exported and restored (`archive/restore-types-any-order`).

**Tests:** `compliance/restore-enum-values.test.ts › restores from an archive, and its items read and take any string`.

### `types/enum-values-unchecked`

Where a type names `enum_values` on a field whose `type` is neither `enum` nor an `array` whose `items_type` is `enum`, the server MUST NOT check a value of that field against the list.

**Reason:** only an `enum` checks its values (`types/array-items`), so an item of a type restored with such a list still reads and takes any string in the field.

**Tests:** `compliance/restore-enum-values.test.ts › restores from an archive, and its items read and take any string`.

### `types/unknown-key`

If `POST /types`, `PUT /types/{id}` or `POST /types/normalize` names a key the type schema does not define, at the top level (where all three take the `creatable` a read of the type answers, and `PUT /types/{id}` also takes its `provenance`, `ancestor_guidance` and `revision`), in a field definition (which takes only `type`, `label`, `description`, `required`, `enum_values`, `status_values`, `items_type`, `items_fields`, `format`, `searchable`, `max_length`, `max_items`, `minimum` and `maximum`), in a member of `items_fields` (which takes only `type`, `label`, `description`, `required`, `enum_values`, `format`, `max_length`, `minimum` and `maximum`), or in `display_hints`, `version_policy`, `merge_policy` or `retention_policy`, then the server MUST answer `400 invalid_schema` with `details.errors` naming the path of each such key.

**Reason:** a key the server ignored would let a misspelled rule, or an `exclusiveMinimum` on an `integer` field, register as though it held, and the type would then accept what its author meant it to refuse.

**Tests:** `compliance/types.test.ts › refuses a key the type schema does not define, at the top level, in a field and in a block, naming each path`, `› refuses a key the type schema does not define on a replacement, and keeps the type as it was`, `compliance/type-creatable.test.ts › normalizes a type written back with its creatable as one without, and still refuses a key no type has`.

### `types/compatible-with-removed`

If an otherwise valid type definition sent to `POST /types`, `PUT /types/{id}` or `POST /types/normalize` names `compatible_with` at its top level, then the server MUST answer `400 invalid_schema` with `details.errors` naming `/compatible_with`.

**Reason:** Marfa reads no such key now that a type's items are read as another's only through its `parent`, so a definition that kept it would claim a promise nothing holds.

**Tests:** `compliance/types.test.ts › refuses compatible_with, which no type takes, on registration and replacement, naming it`, `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`.

### `types/range`

When a type names a `minimum`, a `maximum` or both on a `number` or `integer` field, or on a member of `items_fields` of those kinds, the server MUST store them and answer them on `GET /types/{id}`.

**Reason:** a type that means "a whole number from 1 to 5" says so once, and every app gets the same refusal instead of each app checking for itself (`types/range-value-refused`). Both bounds are inclusive, as JSON Schema defines them.

**Tests:** `compliance/field-rules.test.ts › registers a range, a currency format and a list of entries, and answers them`.

### `types/range-refused`

If a field or a member of `items_fields` names a `minimum` or `maximum` on a type other than `number` or `integer`, one that is not a finite number, one that is not a whole number on an `integer` field, or a `minimum` above the `maximum`, then the server MUST answer `400 invalid_schema` naming the member.

**Tests:** `compliance/field-rules.test.ts › refuses $what with invalid_schema, naming the member`.

### `types/items-fields`

When a type names `items_fields` on an `array` field whose `items_type` is `object`, the server MUST store the members and answer them on `GET /types/{id}`.

**Reason:** a type can then promise that each entry in a list has a given shape, as a list of contacts or of attendees needs. A member takes `type`, `label`, `description`, `required`, `enum_values`, `format`, `max_length`, `minimum` and `maximum`.

**Tests:** `compliance/field-rules.test.ts › registers a range, a currency format and a list of entries, and answers them`.

### `types/items-fields-refused`

If a type names `items_fields` on a field that is not an `array` whose `items_type` is `object`, names no member in it, or names a member that is not a `string`, `email`, `url`, `enum`, `boolean`, `integer`, `number`, `date` or `datetime`, or whose definition the field grammar refuses, then the server MUST answer `400 invalid_schema` naming the member.

**Reason:** a flat entry keeps the check simple and is enough for contact lists and attendees. A member that is a list, an object, a `status` or a `thumbnail` would need nesting the entry does not have.

**Tests:** `compliance/field-rules.test.ts › refuses $what with invalid_schema, naming the member`.

### `types/format-collapses`

When a `string` field names a `format` of `url`, `email`, `date` or `thumbnail`, the server MUST store the field as that type, and an `array` of strings naming one of the first three as an array of that type.

**Tests:** `compliance/types.test.ts › keeps a list of strings with a type-naming format a list`, `compliance/types.test.ts › stores email and date formats on a string as their own types`, `compliance/thumbnails.test.ts › registers by its type or by the format that stands for it`.

### `types/format-own-type`

When a field names a `format` that is its own type, the server MUST store the field as that type, without the `format`.

**Tests:** `compliance/types.test.ts › leaves a format that names the field's own type unchanged, and refuses thumbnail on a list`.

### `types/format-refused`

If a field names a type-naming `format` on a type other than `string`, the type the format names or a list of strings, or `thumbnail` on a list, then the server MUST answer `400 invalid_schema` naming the field's `format`.

**Tests:** `compliance/types.test.ts › refuses a type-naming format on a field that is neither a string nor a list of strings`, `compliance/types.test.ts › leaves a format that names the field's own type unchanged, and refuses thumbnail on a list`.

### `types/format-datetime-refused`

If a field names the `format` `datetime`, then the server MUST answer `400 invalid_schema` naming the field's `format`.

**Reason:** `datetime` is a field type, and a field takes it as `{"type": "datetime"}`.

**Tests:** `compliance/types.test.ts › refuses datetime as a format on a string and on a list of strings, and takes it as a type`.

### `types/format-string-only`

When a `string` field names a `format` of `bcp47`, `iso3166`, `currency` or `phone`, the server MUST store the field as a `string` with that `format`.

**Tests:** `compliance/types.test.ts › keeps bcp47 and iso3166 as formats of a string, and refuses them on any other type`, `› keeps phone as a format of a string that takes any text, and refuses it on any other type`, `compliance/field-rules.test.ts › registers a range, a currency format and a list of entries, and answers them`.

### `types/format-string-only-refused`

If a field of a type other than `string` names a `format` of `bcp47`, `iso3166`, `currency` or `phone`, then the server MUST answer `400 invalid_schema`.

**Tests:** `compliance/types.test.ts › keeps bcp47 and iso3166 as formats of a string, and refuses them on any other type`, `› keeps phone as a format of a string that takes any text, and refuses it on any other type`, `compliance/field-rules.test.ts › refuses $what with invalid_schema, naming the member`.

### `types/datetime-value`

When an item names a value for a `datetime` field, the server MUST take a `YYYY-MM-DD` calendar date, or such a date followed by `T`, `HH:MM`, `HH:MM:SS` or `HH:MM:SS` with a decimal fraction, and `Z` or a `±HH:MM` offset, with hours to 23 and minutes and seconds to 59.

**Reason:** a value keeps the precision its source gave it, and a device validates the same values offline as the server does online (`device/declared-checked`).

**Tests:** `compliance/field-types.test.ts › takes every datetime form and refuses one with no zone or an hour past 23`, `device/property-validation-live.test.ts › matches a real server's field decisions and keeps queued writes across a catalog change`.

### `types/datetime-refused`

If an item names a `datetime` value with a time and no zone, or outside the bounds `types/datetime-value` states, or a `datetime` or `date` value naming a day the calendar does not have, or a `date` value with a time, then the server MUST answer `400 invalid_properties` naming the field.

**Tests:** `compliance/field-types.test.ts › takes every datetime form and refuses one with no zone or an hour past 23`.

### `types/email-value`

When an item names a value for an `email` field, an element of an array field whose `items_type` is `email`, or an `email` member of an entry of a list, the server MUST take the value only where it is one local part, an `@` and a domain, the local part of ASCII letters, digits and `_ + - . '`, nonempty, not starting with a dot, ending in a letter, digit or one of `_ + -`, and the domain of two or more labels joined by dots, each starting with an ASCII letter or digit and holding only ASCII letters, digits and hyphens, the last of at least two ASCII letters, with no two dots together anywhere in the value.

**Reason:** a device judges the same value offline as the server does online (`device/declared-checked`), and one narrow, plain rule serves every client better than a full address grammar that few mail systems accept.

**Tests:** `compliance/field-types.test.ts › takes the email %s`, `› refuses an email that %s, naming the field`, `device/property-validation-live.test.ts › matches a real server's field decisions and keeps queued writes across a catalog change`.

### `types/url-value`

When an item names a value for a `url` field, an element of an array field whose `items_type` is `url`, or a `url` member of an entry of a list, the server MUST take the value where the WHATWG URL standard parses it as an absolute URL after the Unicode `White_Space` characters are removed from both ends.

**Reason:** a device judges the same value offline as the server does online (`device/url-trimmed`), so a padded value that the standard takes is taken on both. The standard's parser, not a platform's own, decides which values are URLs.

**Tests:** `device/property-validation-live.test.ts › treats %s in a url the same on both paths and stores the same value`.

### `types/url-punycode`

When a `url` value of a special scheme has a host that is ASCII once percent-decoded, the server MUST take the host whatever its labels hold, including a label that starts `xn--` and is not valid Punycode, except as `types/url-host-refused` states.

**Reason:** the standard lowercases an ASCII host and does not judge its labels, so `http://xn--`, `http://xn--%41` and `http://xn--xn---yna/` are URLs.

**Tests:** `compliance/field-types.test.ts › takes the url %s on a create`, `device/property-validation-live.test.ts › treats %s in a url the same on both paths and stores the same value`.

### `types/url-idna`

If a `url` value of a special scheme has a host with a character that is not ASCII once percent-decoded, and the host is not valid IDNA, including a host with a code point that Unicode 18.0 leaves unassigned, then the server MUST refuse the value `invalid_properties`.

**Reason:** the standard runs only such a host through IDNA, so `http://bücher.xn--` is refused, because its `xn--` label is not Punycode and its host is not ASCII, while `http://xn--mnchen-3ya.de/` is taken. A host with an unassigned code point is not valid IDNA either, so a host holding U+5F8CD or U+5E8AC, which lie in a plane Unicode has assigned nothing in, is refused by the server and by a device alike, and a value one takes the other takes. A code point that Unicode assigns only after 18.0 is outside the rule, so a server whose tables are newer may take it.

**Tests:** `compliance/field-types.test.ts › refuses %s on a create, naming the field`, `device/property-validation-live.test.ts › refuses the url %j on both paths`.

### `types/url-host-refused`

If a `url` value of a special scheme has a host that holds a forbidden domain code point once percent-decoded, or whose last label is a number and the host is not a valid IPv4 address, then the server MUST refuse the value `invalid_properties`.

**Reason:** the standard refuses these hosts whatever their labels hold, so `http://xn--%2f/` and `http://xn--a.1/` are refused: the first decodes to a host with a slash, and the second goes to the standard's IPv4 parser.

**Tests:** `compliance/field-types.test.ts › refuses %s on a create, naming the field`, `device/property-validation-live.test.ts › refuses the url %j on both paths`.

### `types/url-stored`

When the server takes a `url` value, an element of an array of `url` or a `url` member of an entry of a list, the server MUST store the value without the Unicode `White_Space` trimmed from its ends and without tab, line feed and carriage return characters anywhere in it.

**Reason:** this holds at every door that writes properties: a create, an update (at the current version and a passed one), an upsert onto an existing item and a bulk entry.

**Tests:** `device/property-validation-live.test.ts › treats %s in a url the same on both paths and stores the same value`, `compliance/field-rules.test.ts › a url is stored without the whitespace around it at every door`.

### `types/array-items`

When an item names an `array` field whose `items_type` is a field type other than `status`, the server MUST take each element that a field of that type takes as its value, an `enum` taking the field's `enum_values` and, where the field names `items_fields`, an `object` taking only the entries `types/array-entries` takes.

**Reason:** a type is a promise a reader can rely on, and a list of strings that may hold a number makes every reader check each element again. `attachments` is a list of `object` and `links` a list of `string` on every type.

**Tests:** `compliance/field-types.test.ts › takes the values of the declared types, an empty array and a null`, `› checks a subtype's inherited array field`, `› checks a shipped type's array field`.

### `types/array-items-refused`

If a write of an item's properties, by a create, an update, an upsert or an entry of a bulk write, leaves an `array` field holding an element that a field of its `items_type` refuses, and the write is a create, changes the field's value or moves the item to another type, then the server MUST answer `400 invalid_properties` with `details.errors` naming the field and the element's position in `path`, as `/properties/names/1`.

**Reason:** this holds at every door and on the properties the item would stand with after the write, so the item is left as it was, and the refusal names the element. An array already stored with a wrong element stands through a write that leaves it as it is (`types/field-tightened-held`).

**Tests:** `compliance/field-types.test.ts › refuses %s on a create, naming the field`, `› checks the elements on an update, and keeps the item as it was when it refuses`, `› checks the elements of a bulk entry, an upsert by natural key and a bulk upsert`.

### `types/array-length`

If a write of an item's properties leaves an `array` field holding more elements than its `max_items`, or more than 10,000 where the field names no `max_items`, and the write is a create or changes the field's value, then the server MUST answer `400 invalid_properties` with `details.errors` naming the field in `path`.

**Reason:** a bound includes the number it names, so an array of exactly that many elements is taken. The default keeps a field that names no bound from holding an unbounded list. It is a different limit from the cap on a bulk action (`items/bulk-action-cap`).

**Tests:** `compliance/field-types.test.ts › refuses an array longer than its max_items, or than 10,000 elements where the field names none, and takes one at the bound`.

### `types/array-items-unnamed`

Where a stored type's `array` field has an `items_type` that names no field type, the server MUST NOT check the field's elements.

**Reason:** a registration refuses one (`types/field-grammar`) and a restore takes one (`types/array-items-restored`), so a type that holds one keeps loading and keeps taking writes.

**Tests:** `compliance/restore-array-items.test.ts › restores a type whose items_type names no field type, and its items take any elements`.

### `types/array-items-restored`

When an archive restore carries a type whose field has an `items_type` that names no field type, the server MUST restore the type as the archive holds it.

**Reason:** an archive made by a server that took such a name must still restore. A replacement that keeps the name is refused as a registration is, so the owner corrects it there.

**Tests:** `compliance/restore-array-items.test.ts › restores a type whose items_type names no field type, and its items take any elements`.

### `types/range-value-refused`

If a write of an item's properties, by a create, an update, an upsert or an entry of a bulk write, leaves a `number` or `integer` field, or a member of an entry of a list, holding a value below its `minimum` or above its `maximum`, and the write is a create, changes the field's value or moves the item to another type, then the server MUST answer `400 invalid_properties` with `details.errors` naming the field in `path`, and for a member the field, the entry's position and the member, as `/properties/ratings/1/score`.

**Reason:** a bound includes the number it names, so a value equal to it is taken. The check holds at every door and on the properties the item would stand with after the write, as `types/array-items-refused` does. A value stored before a type gained its range stands through a write that leaves it as it is (`types/field-tightened-held`), and a write that changes it is judged. A device refuses the same writes (`device/range-checked`).

**Tests:** `compliance/field-rules.test.ts › takes a value at each bound and refuses one past it`, `› checks the range on an update and a bulk entry, and judges a value stored before the type had one only where a write changes it`.

### `types/currency-value`

When a write names a value for a `string` field whose `format` is `currency`, the server MUST take it only where it is three characters, each a capital letter from A to Z, whether or not ISO 4217 assigns the code.

**Reason:** the list of codes changes as currencies are introduced and withdrawn, so a fixed list would refuse a valid code or go stale. Of the string formats, only `currency` has its value checked; `bcp47`, `iso3166` and `phone` label a field and check nothing (`types/phone-value`). A device judges the same value (`device/currency-checked`).

**Tests:** `compliance/field-rules.test.ts › takes the currency %s`, `› refuses the currency %j, naming the field`.

### `types/phone-value`

When a write names a string value for a `string` field or member whose `format` is `phone`, the server MUST NOT refuse it for its form.

**Reason:** phone numbers are written in many forms, with extensions, letters and national prefixes, and a vendor sends the form it holds, so a check would refuse real numbers from a connector. The format tells an app it can offer to call or message the number.

**Tests:** `compliance/types.test.ts › keeps phone as a format of a string that takes any text, and refuses it on any other type`.

### `types/currency-value-refused`

If a write leaves a `string` field whose `format` is `currency` holding a value that `types/currency-value` does not take, and the write is a create, changes the field's value or moves the item to another type, then the server MUST answer `400 invalid_properties` naming the field.

**Tests:** `compliance/field-rules.test.ts › takes the currency %s`, `› refuses the currency %j, naming the field`.

### `types/array-entries`

When an item names an `array` field whose `items_fields` names members, the server MUST take each entry that is an object with at least one member, only members the field declares, every member it requires, and for each member a value that a field of the member's definition takes.

**Reason:** a list of contacts or attendees promises its readers a shape for every entry. A member with no value is left out, and a `null` is no value a member takes. An entry that is not an object is refused as `types/array-items-refused` refuses it.

**Tests:** `compliance/field-rules.test.ts › takes entries that match their members`.

### `types/array-entries-refused`

If a write of an item's properties, by a create, an update, an upsert or an entry of a bulk write, leaves an `array` field holding an entry with a member its `items_fields` does not declare, without a member it requires, with a member value its definition refuses, or with no member at all, and the write is a create, changes the field's value or moves the item to another type, then the server MUST answer `400 invalid_properties` with `details.errors` naming the field, the entry's position and, except for an entry with no member, the member in `path`, as `/properties/emails/1/value`.

**Reason:** this holds at every door and on the properties the item would stand with after the write, as `types/array-items-refused` does, so an entry stored before the field declared its members stands through a write that leaves it as it is (`types/field-tightened-held`), and a write that changes the field is judged. A device refuses the same writes (`device/entries-checked`).

**Tests:** `compliance/field-rules.test.ts › refuses %s, naming the field, the position and the member`, `› checks the entries on an update and a bulk entry, naming the member, and judges entries stored before the field declared its members only where a write changes them`.

### `types/object-stored`

When the server takes an `object` field, or an element of an `array` field of `object` with no `items_fields`, the server MUST store each key of the object as given, a key named `__proto__` among them.

**Reason:** a JSON text makes `__proto__` an ordinary key, and an update that names another property must keep what the item holds.

**Tests:** `compliance/field-rules.test.ts › an object is stored key for key as given`.

### `types/searchable-false`

When a field declares `searchable: false`, the server MUST leave its value out of full-text matches and answer it on the item.

**Tests:** `compliance/fts-searchable.test.ts › field with searchable:false is excluded from full-text matches`, `› content remains retrievable on the item even when not searchable`.

### `types/searchable-caller-gone`

When a change that makes a field searchable is saved and its connection closes before the server answers, the server MUST find every item of the type by that field, as it would after an answered request.

**Reason:** a change to a type with many items indexes them after it is saved.

**Tests:** `compliance/caller-gone.test.ts › makes every item of a type searchable by a field a change made searchable`.

## Status fields

A status field is a field of the `status` kind, whatever its name: `core.task` calls it `status`, and `core.media` calls it `progress`. It holds one word from a list the type declares in `status_values`, and each word belongs to one of four fixed groups, so an app can tell what is open, active or finished on any type without knowing its words.

### `types/status-groups`

When a type declares a status field whose `status_values` holds one or more entries, each an object of a `value` matching `^[a-z][a-z0-9_]{0,63}$` that no other entry holds, a `group` of `not_started`, `in_progress`, `completed` or `canceled`, and no member but an optional `description` that `types/status-word-description-limit` accepts, the server MUST take it and answer the entries, in order, on `GET /types/{id}`.

**Reason:** the groups are fixed so that a filter, a view or an app reads the same four meanings on every type; a word is a type's own name for where its item stands.

**Tests:** `compliance/status-groups.test.ts › takes words in the four groups and answers each with its group`, `› declares its status words in the four groups`.

### `types/status-refused`

If a type declares a status field it does not inherit with no `status_values`, any status field with an empty `status_values`, an entry other than an object of a `value` and a `group` with at most a `description` beside them, a word outside `^[a-z][a-z0-9_]{0,63}$` or held twice, a group outside the four, or `enum_values`, or declares `status_values` on a field of another type, or an `array` whose `items_type` is `status`, then the server MUST answer `400 invalid_schema` naming the member.

**Reason:** a subtype may declare the field it inherits without `status_values`, because its chain gives the words (`types/child-adds`).

**Tests:** `compliance/status-groups.test.ts › refuses %s with invalid_schema, naming the member`.

### `types/status-one`

If a type declares two status fields, then the server MUST answer `400 invalid_schema` naming the second.

**Reason:** a type has one place where its items stand, so "the item's status" and a `status_group` term each read one field.

**Tests:** `compliance/status-groups.test.ts › refuses a second status field in one type`.

### `types/status-one-chain`

If a type would declare a status field under a name other than the one a type in its chain gives its status field, then the server MUST answer `400 inheritance_violation` naming the field, whether the type is the subtype or the parent being registered or replaced.

**Tests:** `compliance/status-groups.test.ts › refuses a second status field under another name`, `› refuses a parent gaining a status field beside a subtype's own under another name`.

### `types/status-inherit`

When a subtype declares the status field it inherits, the server MUST take the words it adds and answer the field on `GET /types/{id}` with every word its chain declares, the root's first and its own last, each with its group.

**Reason:** a subtype can refine where its items stand, such as adding `blocked` under `in_progress`, and still hold every word its parent's items can hold. A subtype may also declare the field without `status_values`, to require it or describe it (`types/child-adds`).

**Tests:** `compliance/status-groups.test.ts › answers a subtype's words after the inherited ones, each with its group`.

### `types/status-word-redeclared`

If a type would declare a word that a type in its chain already gives the same status field, in any group, then the server MUST answer `400 inheritance_violation` naming `fields.<name>.status_values`, whether the type is the subtype or the parent being replaced, unless the definition is sent to `POST /types` or `PUT /types/{id}` and gives the whole field exactly as the type inherits it (`types/inherited-not-stored`).

**Reason:** a word means one group down a chain, so a filter by group answers the same item the same way on the type and on each of its parents.

**Tests:** `compliance/status-groups.test.ts › refuses an inherited word declared again, in any group`, `› refuses a parent change that adds a word a subtype already declares`.

### `types/status-word-reparented`

If a replacement of a type would give it a parent whose chain gives a status field a word that a type below it declares for that field, and that type below does not already declare it against the types above the replaced type, then the server MUST answer `400 inheritance_violation` naming the type's `parent`.

**Reason:** attaching a type under an ancestor is judged against every type below it, as adding a word to it is (`types/status-word-redeclared`). A word a type below already repeats is not refused unless the replacement declares it (`types/child-shape-standing-kept`).

**Tests:** `compliance/status-groups.test.ts › refuses a replacement that gives a type a parent whose chain gives a word a subtype declares`.

### `types/status-word-reparented-unchanged`

When the server refuses a replacement under `types/status-word-reparented`, the server MUST NOT change the type.

**Tests:** `compliance/status-groups.test.ts › changes nothing when it refuses a replacement for the parent it would give a type`.

### `types/status-parent-wordless`

If a change to a type would leave no word in the chain of a type below it that declares a status field without `status_values`, by removing the field or by giving it another kind, then the server MUST answer `400 inheritance_violation` naming the field.

**Reason:** the subtype's declaration was taken because its chain gave the words (`types/child-adds`), and a status field with no words takes no value.

**Tests:** `compliance/status-groups.test.ts › refuses a parent change that leaves a subtype's status field without words`.

### `types/list-declared-status`

When `GET /types` lists a type, the server MUST answer its status field with the words the type itself declares, and none it only inherits.

**Reason:** `GET /types/{id}` answers every word the type's items can hold (`types/status-inherit`); the listing shows what each registration says.

**Tests:** `compliance/status-groups.test.ts › lists each type with the words it declares itself`.

### `types/status-write-refused`

If a create, an update, an upsert or an entry of a bulk write would leave an item, or a conflicted copy it makes, holding a value in its status field that is not a word the item's type gives the field, its own or inherited, and the write is a create that names the value, changes the stored value, or moves the item to another type, then the server MUST answer `400 invalid_properties` with `details.errors` naming the field.

**Tests:** `compliance/status-groups.test.ts › refuses a word the type does not declare, naming the field`, `› takes a subtype's word on its own items and refuses it on the parent's`, `› refuses an undeclared word in a bulk entry, an upsert by natural key and a bulk upsert`, `› refuses a move into a type that does not declare the item's word, and keeps the item`, `› refuses a stale write whose conflicted copy would hold an undeclared word, writing nothing`, `› makes the copy when the stale write leaves an undeclared stored word alone`.

### `types/status-word-held`

If an item holds a value in its status field that its type no longer declares, then the server MUST NOT refuse an update of the item for that value unless the update changes the field's value or moves the item to another type.

**Reason:** a type can stop declaring a word while its items still hold it, and an edit to an item's title is not the write that has to move it to a word the type declares. A synced file and a whole-properties write send every property back, the stored word among them, so naming the field unchanged is not a change. A conflicted copy is a new item, so a value the stale write changed is judged as a create's is (`types/status-write-refused`), and a stored value the write leaves alone is kept in the copy. The value is in no group (`search-and-filters/status-group-none`).

**Tests:** `compliance/status-groups.test.ts › leaves a stored word the type no longer declares until a write changes it`, `› refuses a move into a type that does not declare the item's word, and keeps the item`, `› makes the copy when the stale write leaves an undeclared stored word alone`.

### `types/shipped-progress`

The server MUST ship `core.media` declaring an optional field named `progress` of the `status` kind, with the words `planned` in the `not_started` group, `started` in `in_progress`, `finished` in `completed` and `abandoned` in `canceled`, which every subtype of `core.media` inherits.

**Reason:** `progress` is where the owner is with the work: want to read, watch, listen to or play it, started, finished, or gave up. It is not named `status`, because `core.media.series` declares `status` as an `enum` for whether the series is still producing episodes, and a subtype cannot give an inherited field another kind (`types/child-shape`). A series holds both, and `status_group` reads `progress` on every media type (`types/status-one`).

**Tests:** `compliance/media-progress.test.ts › is an optional status field on %s`, `› sits beside a series' own status enum`, `› takes a book started and puts it in the in_progress group`, `› refuses a word the type does not declare, naming progress`, `› finds a finished film by its group, and leaves a planned one out`.

### `types/shipped-attendees`

The server MUST ship `core.event` declaring an optional field named `attendees`, an `array` of `object` whose `items_fields` are `name`, a `string`, `email`, an `email`, and `response`, an `enum` of `needs_action`, `accepted`, `declined` and `tentative`, none of them required, which every subtype of `core.event` inherits.

**Reason:** an app shows who is invited and who has replied from the event alone. An entry names a person by the one thing every calendar gives, the email, and holds no item ID, so an invitee needs no item of their own; an app finds the person behind an entry by matching its email to the email addresses a `core.entity` holds. The four replies are the participation statuses of RFC 5545 an invitation moves through, `needs_action` before a reply. An entry holding only an email or only a name is taken, and the entry rules (`types/array-entries-refused`) refuse the rest, naming the field, the position and the member, as `attendees.0.response`. A device refuses the same writes (`device/entries-checked`).

**Tests:** `compliance/attendees.test.ts › lists attendees on core.event and assignees on core.task`, `› takes an event with two attendees, one only an email and one only a name, in the order written`, `› refuses a response outside the four, naming attendees.0.response: %j`, `› refuses an attendee whose email is not an email address, or who holds another member`, `› lets a type under core.event hold attendees and refuse a bad one`, `device/attendees-live.test.ts › refuses on the device the attendee the server refuses`.

### `types/shipped-assignees`

The server MUST ship `core.task` declaring an optional field named `assignees`, an `array` of `object` whose `items_fields` are `name`, a `string`, and `email`, an `email`, neither of them required, which every subtype of `core.task` inherits.

**Reason:** an entry has the members and the meaning of an attendee's (`types/shipped-attendees`) without `response`, because a task has no reply to give, so an app that reads one list reads the other. A source with no email writes the person's login as `name`. An entry with a `response` is refused as an undeclared member.

**Tests:** `compliance/attendees.test.ts › lists attendees on core.event and assignees on core.task`, `› takes a task with an assignee and refuses a response on it`.

### `types/shipped-rating`

The server MUST ship `core.media` declaring an optional field named `rating` of the `integer` kind with a `minimum` of 1 and a `maximum` of 5, which every subtype of `core.media` inherits.

**Reason:** `rating` is the owner's overall view of the work, from 1 (lowest) to 5 (highest). One whole-number scale on the parent means an app reads a rating the same way on a film as on a book, with no half steps to guess at. A rating outside the range, or one that is not a whole number, is refused by the field's range (`types/range-value-refused`).

**Tests:** `compliance/media-rating-game.test.ts › is an optional integer from 1 to 5 on core.media and every type under it`, `› takes a book rated %s and reads it back`, `› refuses a rating of %s, naming rating`.

### `types/shipped-game`

The server MUST ship `core.media.game`, a child of `core.media`, declaring the optional fields `platforms`, an `array` of `string`, and `min_players` and `max_players`, each an `integer` with a `minimum` of 1.

**Reason:** a video game and a board game are both played on something and by some number of people, so one type covers both without two near-identical types. The type does not require `max_players` to be at least `min_players`, and it declares no other game property.

**Tests:** `compliance/media-rating-game.test.ts › lists core.media.game beneath core.media`, `› declares its own fields and inherits progress and rating`, `› takes a game on two platforms for one to four players`, `› takes a game with a title alone`, `› is found by a listing of core.media`, `› refuses %s of %s, naming the field`, `› refuses a platform that is not text, naming the field and the position`.

## Thumbnails

A `thumbnail` field holds a small image the writer supplies; what a value may be is `items/thumbnail-format`.

### `types/shipped-thumbnail`

The server MUST ship `core.file.image`, `core.media`, `core.bookmark` and `core.entity` each declaring an optional field named `thumbnail` of the `thumbnail` kind, which every subtype of each inherits.

**Reason:** an app lists images, bookmarks and entities and works from what a device already holds, without fetching a file, a page or a cover for each.

**Tests:** `compliance/thumbnails.test.ts › shows the optional thumbnail field on a read of each type, and of a subtype`, `› takes an item without a thumbnail, and one with a valid thumbnail on a create and an update`, `› leaves a subtype of either type to add no second thumbnail`.

### `types/thumbnail-one`

If a type would carry two thumbnail fields, counting one it inherits and one a type inheriting from it declares under another name, then the server MUST answer `400 invalid_schema`.

**Tests:** `compliance/thumbnails.test.ts › refuses a thumbnail named for a field search indexes, and a second thumbnail`, `› refuses a parent gaining a thumbnail beside one its child already declares`, `› refuses a parent gaining a thumbnail under a name its child declares as text, and takes one its child declares as a thumbnail`.

### `types/thumbnail-one-reparented`

If a replacement of a type would give a type below it two or more thumbnail names, and the replacement declares a thumbnail or a name among them is not one the type below already holds against the types above the replaced type, then the server MUST answer `400 invalid_schema` naming the type's `parent`.

**Reason:** attaching a type under an ancestor is judged against every type below it, as adding a thumbnail to it is (`types/thumbnail-one`). A type below that already holds two is refused only when the replacement declares a thumbnail or brings a name it did not hold, so the owner can still edit or move the types between a conflict and its source (`types/child-shape-standing-kept`).

**Tests:** `compliance/thumbnails.test.ts › refuses a replacement that gives a type a parent whose thumbnail a subtype declares another of`, `compliance/type-standing-conflicts.test.ts › refuses a move to a parent that gives a thumbnail the type below does not already hold`.

### `types/thumbnail-one-reparented-unchanged`

When the server refuses a replacement under `types/thumbnail-one-reparented`, the server MUST NOT change the type.

**Tests:** `compliance/thumbnails.test.ts › changes nothing when it refuses a replacement for the parent it would give a type`.

### `types/thumbnail-name`

If a type declares a thumbnail named `title`, `body`, `description` or `name`, or as an array's `items_type`, then the server MUST answer `400 invalid_schema`.

**Reason:** search indexes those four names whatever their type.

**Tests:** `compliance/thumbnails.test.ts › refuses a thumbnail named for a field search indexes, and a second thumbnail`.

### `types/thumbnail-hint`

If a type's `display_hints.title_field` or `display_hints.body_field` names a thumbnail, then the server MUST answer `400 invalid_schema`.

**Tests:** `compliance/thumbnails.test.ts › refuses a title or a body naming the thumbnail, and an edge property that is one`.

### `types/link-field`

When a type names a `link_field` that is a `string` field it declares or inherits, the server MUST store it and answer it on `GET /types/{id}` of that type and of no subtype.

**Reason:** the link is the type's own: a subtype inherits the field and not the link, and may name a link of its own.

**Tests:** `compliance/links.test.ts › declares a link and answers it on the type, not on a subtype`.

### `types/link-field-refused`

If a type's `link_field` is not a string, names no field the type declares or inherits, names one whose type is not `string`, or names one whose name holds `"` or `\`, then the server MUST answer `400 invalid_schema` naming `link_field`.

**Tests:** `compliance/links.test.ts › refuses a link that is not a string field the type declares or inherits`, `› refuses a link whose field's name holds a quote or a backslash`, `› refuses a link that is not a string field on a replacement too`.

### `types/link-subtype-guard`

If a replacement would leave a type inheriting from the replaced type linking by a field it no longer declares or inherits, or one no longer a `string`, then the server MUST answer `400 invalid_schema` naming the field.

**Tests:** `compliance/links.test.ts › refuses a parent change that leaves a subtype's link naming no string field`.

### `types/link-gained`

If a write naming or changing a type's `link_field` finds two of the type's items, in any state, holding one value in it, then the server MUST answer `409 link_taken` with `details` naming the type and the field and no item.

**Tests:** `compliance/links.test.ts › holds the items a type already has to a link it gains`, `› holds the items to a changed link at once`, `› refuses to register a link the items a forced delete left share`.

### `types/link-withdrawn`

When a replacement withdraws a type's `link_field`, the server MUST stop holding the type's items to it.

**Tests:** `compliance/links.test.ts › frees the items and forgets the tombstones when a type withdraws its link`.

## Replacing a type

### `types/replace`

When a key holding `schema.write` or `metadata.types:write` sends `PUT /types/{id}` for a type registered at run time, with a schema no other rule of this chapter refuses, the server MUST replace the type and answer `200` with it, bare.

**Tests:** `compliance/type-registry.test.ts › updates type schema: adding a field succeeds`.

### `types/version`

The server MUST keep the `version` that `POST /types` or `PUT /types/{id}` names, and 0 where it names none, whatever else the write changes.

**Tests:** `compliance/type-versioning.test.ts › registers a type that names no version at 0`, `› replaces a type at the version it already holds, whatever the change`, `› keeps the version a replacement names, and 0 where it names none`.

### `types/replace-refused`

If `PUT /types/{id}` names a malformed identifier, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/type-versioning.test.ts › refuses a malformed identifier and a schema the validator refuses with 400`.

### `types/replace-schema-refused`

If a key whose type map grants write on a type registered at run time sends `PUT /types/{id}` for it naming a schema registration would refuse, then the server MUST answer the code registration answers for it.

**Tests:** `compliance/types.test.ts › refuses a replacement whose property name shadows a first-class Item field, as registration does`, `compliance/type-versioning.test.ts › refuses a malformed identifier and a schema the validator refuses with 400`.

### `types/replace-permission`

If a key holding neither `schema.write` nor `metadata.types:write` sends `PUT /types/{id}`, then the server MUST answer `403 forbidden` with `details.required_scope` `schema.write`.

**Tests:** `compliance/type-registry.test.ts › refuses both schema.write doors to a key without it, and declares the refusal`, `compliance/type-evolution.test.ts › holds a key with metadata.types:write alone to the type map, and a key with neither permission out`.

### `types/shipped-immutable`

If `PUT /types/{id}` or `DELETE /types/{id}` names a platform type, then the server MUST answer `403 core_type_immutable`, before it asks about items, subtypes or the key's type map.

**Tests:** `compliance/type-registry.test.ts › refuses both schema.write doors a platform-shipped type, and declares that refusal too`, `› refuses a platform type before it asks about subtypes, items or the key's type map`.

### `types/replace-reach`

If a key whose type map does not grant write on a type registered at run time sends `PUT /types/{id}` or `DELETE /types/{id}` for it, then the server MUST answer `403 type_not_permitted` naming the type.

**Tests:** `compliance/type-registry.test.ts › replaces and deletes only the types the key's own type map grants write on`.

### `types/field-gained`

When a replacement adds a field, required or not, the server MUST leave every stored item of the type as it is, at its version.

**Reason:** the items meet the field at their next write of properties: a required field an item lacks is judged on the whole item (`items/property-invalid`), and a value an item holds under the new field stands until a write changes it (`types/field-tightened-held`).

**Tests:** `compliance/type-registry.test.ts › keeps the items a type already has as they are when it gains a field`.

### `types/field-removed`

When a replacement removes a field, the server MUST keep the value each item holds under its name and answer it on every read of the item.

**Tests:** `compliance/type-evolution.test.ts › leaves a removed field's values readable and the item writable`.

### `types/field-removed-writable`

When a replacement removes a field, the server MUST NOT refuse a later write of an item of the type for the value it holds under that name.

**Tests:** `compliance/type-evolution.test.ts › leaves a removed field's values readable and the item writable`.

### `types/field-tightened`

When a replacement tightens a field, by making it `required`, narrowing its `enum_values`, lowering its `max_length` or `maximum`, raising its `minimum` or adding a `format`, the server MUST take it without `force=true`.

**Reason:** only a removed field's name reaching a held value, and a changed `type`, take what items hold away (`types/field-removed`).

**Tests:** `compliance/type-evolution.test.ts › takes a replacement that tightens a field without force, leaves the values items hold, and judges a write by the properties it changes`.

### `types/field-tightened-kept`

When a replacement tightens a field, as `types/field-tightened` lists, the server MUST leave the value each item holds under its name as it is.

**Reason:** the value stays and a later write judges it (`types/field-tightened-held`).

**Tests:** `compliance/type-evolution.test.ts › takes a replacement that tightens a field without force, leaves the values items hold, and judges a write by the properties it changes`.

### `types/field-tightened-held`

If an item holds a value in a field that its type does not admit, then the server MUST NOT refuse an update of the item for that value unless the update changes the property's value or moves the item to another type.

**Reason:** an edit to an item's title is not the write that has to bring another property within a rule its type holds. A whole-properties write sends every property back, so naming a property unchanged is not a change, and a number written another way, `50.0` for `50`, is the same value (`items/property-number-kept`). A move to another type judges every property the item holds, as a write of each. A property the item lacks is held to a required field (`items/property-invalid`).

**Tests:** `compliance/type-evolution.test.ts › takes a replacement that tightens a field without force, leaves the values items hold, and judges a write by the properties it changes`.

### `types/field-tightened-copy`

If a stale update makes a conflicted copy of an item that holds a value its field does not admit, and the update leaves that property alone, then the server MUST make the copy holding the value.

**Reason:** a conflicted copy is a new item, so a value the stale write changed is judged as a create's is (`items/property-invalid`), and a held value the write leaves alone is kept in the copy, as it is for a status word (`types/status-word-held`).

**Tests:** `compliance/type-evolution.test.ts › makes the conflicted copy of a stale write that leaves a value its field refuses alone, holding that value`.

### `types/subtype-members`

If a replacement would leave a type inheriting from it with a `display_hints` or `merge_policy` entry naming a field neither it nor an ancestor declares, then the server MUST answer `400 invalid_schema` naming the subtype and the member.

**Tests:** `compliance/type-evolution.test.ts › refuses removing a field a subtype's display hints or merge policy name, naming both`.

### `types/numbers-by-value`

When the server decides whether two type definitions give the same number, the server MUST treat two numbers as the same when a read of the type writes them alike.

**Reason:** a read writes a stored `5.0` as `5` and a stored `1.2345678901234567e18` as `1234567890123456800`, so a client that sends back what it read would otherwise be refused for a change it did not make. This holds for a replacement (`types/evolve-schema-change`), a retype (`tables/retype-schema-change`), a subtype that restates what it inherits, its `enum_values` included (`types/child-shape`, `tables/inherit-restated`), and an archive (`archive/restore-definition-kept`).

**Tests:** `compliance/type-number-forms.test.ts › is unchanged however it is written, to a key without schema.write`, `› is unchanged when sent back as a read writes it, past the whole numbers a float holds exactly`, `› lets a subtype restate an inherited list or table that writes it another way`, `› lets a parent gain a list its subtype already writes another way`, `› lets a key without schema.write retype an item between tables that write it another way`, `› does not make an archived type differ from the one the instance holds`.

### `types/numbers-form-kept`

When a replacement of a type gives a number that is the same as the one the stored definition gives at the same place (`types/numbers-by-value`), the server MUST keep the number as the stored definition writes it.

**Reason:** a replacement that changes no value then leaves what is stored, and so the type's `revision`, as it was (`types/revision-equal`).

**Tests:** `compliance/type-number-forms.test.ts › keeps its stored form when a replacement writes the same value, so the revision stays`.

### `types/numbers-whole`

Where a type gives its `version`, a window or the `max_versions` of its `version_policy`, the `feed_days` of its `retention_policy`, or a field's `max_length` or `max_items` as a whole number with a fraction of zero, such as `30.0`, the server MUST apply it as that whole number.

**Reason:** an app's JSON writer may emit a whole number with a fraction, and a read answers it without one, so nobody would see that it was not applied.

**Tests:** `compliance/type-number-forms.test.ts › is applied as the whole number it is when written with a fraction of zero, as a limit and as a version`, `compliance/plugin-windows.test.ts › takes a window written with a fraction of zero as the whole number it is, in an update and in the jobs`.

## Evolving a type without schema.write

A connector's key holds `metadata.types:write` and not `schema.write`, so that a leaked key cannot remove its types.

### `types/evolve-free`

When a key holding `metadata.types:write`, without `schema.write`, sends `PUT /types/{id}` for a type registered at run time its map grants write on, the server MUST take a replacement that only adds optional fields no stored item holds a value under, or changes the `label`, `plural`, `description`, `display_hints`, `version`, or a kept field's `description` or the `label` of the field or of a member of its entries, or the `description` of a kept status word, and whose text is within the limits `types/limits-replace-stored` names, including when its retained parent is outside the key's write permissions.

**Reason:** each release of a connector adds fields, and these change no stored item and only how the type is presented. A status word's `description` changes nothing an item holds, as a field's does not. A type stored over a limit is replaced only with text within it (`types/limits-replace-stored`).

**Tests:** `compliance/type-evolution.test.ts › adds an optional field and changes the label, description and display hints, with metadata.types:write alone`, `› admits a change to the version and to a kept field's description on metadata.types:write alone`, `› admits a change to the plural and to a kept field's labels on metadata.types:write alone`, `compliance/type-guidance.test.ts › lets a key with metadata.types:write alone change a status word's description and a guided type's description`, `compliance/type-dependency-permissions.test.ts › permits connector label and optional-field updates retaining its parent without target write permission`.

### `types/evolve-write-back`

If `PUT /types/{id}` gives a field, or a member of `version_policy`, `merge_policy` or `retention_policy`, exactly as the type inherits it, and the stored definition gives it so too or not at all, then the server MUST NOT refuse the replacement for it under `types/evolve-held-name` or `types/evolve-schema-change`.

**Reason:** the write changes nothing the type's items meet.

**Tests:** `compliance/type-write-back.test.ts › asks a key without schema.write for nothing more when the read holds inherited fields items use`.

### `types/evolve-held-name`

If a key holding `metadata.types:write` and not `schema.write` sends `PUT /types/{id}` for a type registered at run time its map grants write on, adding a field under a name an item of the type or of a type under it holds a value under, in any state, then the server MUST answer `403 forbidden`.

**Reason:** a removal leaves the values items hold, so adding a field under a held name would give those values a shape.

**Tests:** `compliance/type-evolution.test.ts › refuses a field whose name a stored item holds, in any lifecycle state, and lands it for a key with schema.write`, `› refuses a field whose name only an item of a subtype holds`, `› refuses bringing a removed field back, which would reshape the values items still hold`.

### `types/evolve-schema-change`

If a key holding `metadata.types:write` and not `schema.write` sends `PUT /types/{id}` for a type registered at run time its map grants write on, changing anything `types/evolve-free` and `tables/evolve-free` do not name, then the server MUST answer `403 forbidden`.

**Reason:** a removed field, a required one, a changed field shape, `parent`, `roles`, `link_field`, `version_policy`, `merge_policy` or `retention_policy` each acts beyond the type. Holding back whatever is not named free keeps a member added to the definition later from being opened to every connector's key.

**Tests:** `compliance/type-evolution.test.ts › refuses %s to a key without schema.write, naming it, and lands it for a key with schema.write`, `› refuses a change to a kept field's constraint, required or searchable to a key without schema.write, and lands it with it`, `› refuses a key on metadata.types:write alone a change of parent as a schema change`.

### `types/evolve-refusal-details`

When the server refuses a replacement under `types/evolve-held-name` or `types/evolve-schema-change`, the server MUST answer `details.required_scope` `schema.write` and `details.changes` listing, in sorted order, each member that needs it, a field as `fields.<name>`.

**Reason:** the client reads what to ask for, and which part of its replacement to split off.

**Tests:** `compliance/type-evolution.test.ts › refuses %s to a key without schema.write, naming it, and lands it for a key with schema.write`, `› lists every change that needs schema.write, sorted`.

### `types/evolve-schema-write`

When a key holding `schema.write` sends `PUT /types/{id}` for a type its map grants write on, the server MUST NOT refuse it under `types/evolve-held-name` or `types/evolve-schema-change`.

**Tests:** `compliance/type-evolution.test.ts › refuses %s to a key without schema.write, naming it, and lands it for a key with schema.write`, `› refuses a field whose name a stored item holds, in any lifecycle state, and lands it for a key with schema.write`.

## Dependency permissions

### `types/parent-reach`

If `POST /types`, or an otherwise permitted `PUT /types/{id}` that changes the stored `parent`, names a non-platform parent the key's type map does not grant write on, then the server MUST answer `403 type_not_permitted` with `details.grant` naming that parent, whether or not the parent is registered.

**Reason:** adding a parent can prevent replacement or deletion of that parent, so establishing the relationship requires write permission on it.

**Tests:** `compliance/type-evolution.test.ts › refuses a registration naming a parent the key may not write, and takes it once the map reaches the parent`, `› holds a replacement that changes the parent to the key's reach, and leaves one that keeps its parent`, `› asks write on a parent nothing registered, before saying it is unknown`, `› asks write on a core parent the server does not ship`, `compliance/type-dependency-permissions.test.ts › requires target write permission for new dependencies but permits retained dependencies`.

### `types/parent-kept`

When a replacement retains its stored `parent`, the server MUST NOT require write permission on that parent for retaining it.

**Reason:** existing relationships remain valid after a target grant is narrowed, so connectors can continue updating their own types.

**Tests:** `compliance/type-evolution.test.ts › holds a replacement that changes the parent to the key's reach, and leaves one that keeps its parent`, `compliance/type-dependency-permissions.test.ts › requires target write permission for new dependencies but permits retained dependencies`, `› permits connector label and optional-field updates retaining its parent without target write permission`.

### `types/parent-shipped`

The server MUST NOT ask write on a parent that is a platform type.

**Reason:** no credential can delete a platform type through `/types`, and connectors subtype them.

**Tests:** `compliance/type-evolution.test.ts › exempts platform-shipped parents`.

## Moving a type's items

A type's identifier never changes. Renaming a type is registering the new one and moving its items to it with `POST /types/{id}/move`, then deleting the old one.

### `types/move`

When a key whose type map grants write on both types sends `POST /types/{id}/move` naming a registered `to`, the server MUST queue a bulk-action job that gives every item of exactly that type that the key's source filter shows, in any state, the type `to`, and leaves each item in its state.

**Reason:** an item in the trash or the archive still names the type it was written against, and a move that left it behind would keep the old type in use. An item the source filter hides is one the key may not reach. The items the job moves reach a stream (`types/move-announced`) and no webhook (`items/bulk-fanout`).

**Tests:** `compliance/type-move.test.ts › moves every item of the type in any state, keeping a binned one in the bin`, `› moves only the items the key's source filter shows, and says others remain without counting them`.

### `types/move-announced`

When a type move gives an item the type `to`, the server MUST announce `item.updated` for it, carrying `to` as its `type`.

**Tests:** `compliance/type-move.test.ts › announces each moved item to a stream and delivers it to no webhook, while the same webhook delivers a later write`.

### `types/move-subtypes`

When `POST /types/{id}/move` names a type that other types name as their `parent`, the server MUST leave the items of those subtypes in their own types, and keep the type beside `to` in a folder's or view's `query.types`.

**Reason:** a subtype is its parent, and a query naming the parent still reaches the subtypes' items through it.

**Tests:** `compliance/type-move.test.ts › moves the items of a parent type, leaving its subtypes' items and keeping the folder holding them`.

### `types/move-properties`

When `POST /types/{id}/move` names `properties`, the server MUST merge them into each item as it moves, as `PATCH /items/{id}` merges them.

**Tests:** `compliance/type-move.test.ts › moves what the new type accepts, rewrites no setting, and a second run finishes`.

### `types/move-dry-run`

When `POST /types/{id}/move` names `dry_run: true`, the server MUST answer `200` with the IDs of the items it would move, the folder, view and webhook settings that name the type, and the keys and apps whose type map names it, and write nothing.

**Tests:** `compliance/type-move.test.ts › writes nothing on a dry run, and the same move run for real writes`, `› lists the keys whose type map names the type, leaves them as they are, and a delete goes past them`.

### `types/move-confirm-answered`

When the server answers a dry run of `POST /types/{id}/move`, the server MUST answer a `confirm` that stands for the `to`, the items the move would take and the settings that name the type.

**Reason:** a person agrees to what the dry run showed, and a client needs a way to say which dry run that was.

**Tests:** `compliance/type-move.test.ts › moves what a dry run showed when the move names its confirm, with nothing left over`, `› refuses a confirm once the items, the settings or the target differ from its dry run's, moving nothing`.

### `types/move-confirm-stale`

If `POST /types/{id}/move` names a `confirm` and the `to`, the items the move would take or the settings that name the type differ from those of the dry run that answered it, then the server MUST answer `409 confirmation_stale`, unless `types/move-blocked` refuses the move.

**Reason:** a folder, view or webhook made since the dry run would otherwise be rewritten to name the new type although the person never saw it, and a rewritten webhook changes which events reach another service. `properties` is the caller's own to choose, so the `confirm` does not cover it.

**Tests:** `compliance/type-move.test.ts › refuses a confirm once the items, the settings or the target differ from its dry run's, moving nothing`, `compliance/bulk-job-meanwhile.test.ts › takes a second move naming the same confirm while nothing differs, and refuses one once something does`.

### `types/move-confirm-stale-nothing`

If the server answers `409 confirmation_stale` to `POST /types/{id}/move`, then the server MUST NOT move an item or rewrite a setting for it.

**Tests:** `compliance/type-move.test.ts › refuses a confirm once the items, the settings or the target differ from its dry run's, moving nothing`.

### `types/move-confirm-dry-run`

If `POST /types/{id}/move` names both `dry_run: true` and a `confirm`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/type-move.test.ts › refuses a confirm sent with a dry run`.

### `types/move-confirm-listed`

Where a type move names a `confirm`, when its job rewrites settings, the server MUST rewrite, of what `types/move-settings` names, only the settings the dry run listed, each named by its kind, ID and field.

**Reason:** the job finishes after the move was agreed, and a setting made while it ran is one the person never saw.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › rewrites only the settings its dry run listed, and answers each one made while it ran`.

### `types/move-confirm-left`

Where a type move names a `confirm`, when its job finishes, the server MUST answer in `result.settings_left` each setting that names the type then and that the dry run did not list.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › rewrites only the settings its dry run listed, and answers each one made while it ran`, `compliance/type-move.test.ts › moves what a dry run showed when the move names its confirm, with nothing left over`.

### `types/move-confirm-left-blocks-none`

Where a type move names a `confirm`, the server MUST NOT hold back the rewrite of a listed setting because of a setting the dry run did not list, unless the folder or view that holds both is refused as `types/move-confirm-refused` says.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › rewrites only the settings its dry run listed, and answers each one made while it ran`, `› leaves a listed folder it can't rewrite, says why, and rewrites the other listed settings`.

### `types/move-confirm-refused`

Where a type move names a `confirm`, if the rewrite of a listed folder, view or webhook is refused once its job has run, by its own operation or as `types/move-blocked` says, then the server MUST NOT change that folder, view or webhook.

**Reason:** a folder or view can change while the job runs so that rewriting only what the dry run showed would break its own checks.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › leaves a listed folder it can't rewrite, says why, and rewrites the other listed settings`, `› leaves a listed view a move can no longer rewrite, and rewrites the other listed settings`.

### `types/move-confirm-refused-left`

Where a type move names a `confirm`, if the rewrite of a listed folder, view or webhook is refused once its job has run, as `types/move-confirm-refused` says, then the server MUST answer each of its listed settings in `result.settings_left`, with the refusal's `code`, `message` and `details` in that entry's `error`.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › leaves a listed folder it can't rewrite, says why, and rewrites the other listed settings`, `› leaves a listed view a move can no longer rewrite, and rewrites the other listed settings`.

### `types/move-confirm-refused-others`

Where a type move names a `confirm`, if the rewrite of a listed folder, view or webhook is refused once its job has run, as `types/move-confirm-refused` says, then the server MUST rewrite the other listed settings and set `result.settings_rewritten` to `true`.

**Reason:** the person agreed to each setting listed, and one that can't be rewritten says nothing against the rest.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › leaves a listed folder it can't rewrite, says why, and rewrites the other listed settings`, `› leaves a listed view a move can no longer rewrite, and rewrites the other listed settings`.

### `types/move-target`

If `POST /types/{id}/move` names a `to` that is malformed or that names the type itself, then the server MUST answer `400 validation_error`, and if it names a type nothing registered, `400 unknown_type`.

**Tests:** `compliance/type-move.test.ts › refuses a move to a type that isn't there, to a malformed one and to the type itself`.

### `types/move-source`

If `POST /types/{id}/move` names a type nothing registered, then the server MUST answer `404 type_not_found`, and if it names a platform type, `403 core_type_immutable`.

**Tests:** `compliance/type-move.test.ts › refuses a move to a type that isn't there, to a malformed one and to the type itself`.

### `types/move-permission`

If the key sending `POST /types/{id}/move` lacks write on the type or on `to` in its type map, then the server MUST answer `403 type_not_permitted` and move nothing.

**Tests:** `compliance/type-move.test.ts › refuses a key without write on both types`.

### `types/move-settings`

When no item of the type remains once a type move's job has run, and none of `types/move-filter-refused`, `types/move-settings-refused`, `types/move-settings-blocked`, `types/move-confirm-listed`, `mcp/move-confirm-listed`, `types/move-confirm-refused` and `mcp/move-confirm-refused` holds a setting back, the server MUST rewrite to name `to` instead: a folder's `query.types`, `defaults.type` and `first_placement` key, a view's `query.types`, each `type eq` and `type neq` term naming the type in a folder's or view's `query.filter`, and a webhook's `type_filter` that is exactly the type.

**Reason:** a folder, view or webhook naming a type no item holds anymore would hold nothing, and the person who made it meant the items, not the identifier.

**Tests:** `compliance/type-move.test.ts › rewrites the folders, views and webhooks that name the type once every item has moved`, `› writes nothing on a dry run, and the same move run for real writes`.

### `types/move-filter-refused`

If a folder or view holds a `query.filter` that the listing grammar refuses, then the server MUST leave that filter as it is in a type move and rewrite every other setting that names the type.

**Reason:** a release can refuse a filter that an earlier one saved, and a filter that does not read names no type the server can tell. One such view must not hold back every folder, view and webhook the move would rewrite. The view says why it lists nothing (`views/items-filter-refused`).

**Tests:** `compliance/stored-filter-refused.test.ts › rewrites every setting a type move names beside a stored filter it refuses, and leaves that filter`.

### `types/move-settings-atomic`

If the last write of a type move's job fails, then the server MUST leave every folder, view and webhook that write would rewrite as it was.

**Reason:** a folder rewritten without the view beside it, or a webhook rewritten and no folder, would split what the person made to hold one set of items.

**Tests:** `compliance/job-chunk-faults.test.ts › rewrites no setting while the last write of a type move fails every time, and every one in the move run after it`.

### `types/move-settings-retried`

When the last write of a type move's job fails and a later try of it lands, the server MUST rewrite every setting `types/move-settings` names, and set `result.settings_rewritten` to `true`.

**Tests:** `compliance/job-chunk-faults.test.ts › rewrites every setting when a retry of the last write of a type move lands`.

### `types/move-settings-refused`

If no item of the type remains once a type move's job has run, and `to` is no longer registered or, on a move that names no `confirm` and that no confirmed `marfa_move_items` call started, no setting is one `types/move-settings-blocked` names and a folder's or view's own operation would refuse its rewrite, then the server MUST rewrite no setting, set `result.settings_rewritten` to `false`, and answer that refusal's `code`, `message` and `details` in `result.settings_error`.

**Reason:** a setting rewritten past its own checks would name a type nothing can hold, or refuse the person's next edit of it.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › rewrites no setting, and says why, when the type it moves to is gone by then`, `› rewrites none of the settings, and says why, when one of them would be refused by then`, `compliance/type-move.test.ts › rewrites no setting, and says why, when the folder it rewrites would name more types than a query may`.

### `types/move-settings-blocked`

If no item of the type remains once a type move's job has run, `to` is registered, the move names no `confirm` and no confirmed `marfa_move_items` call started it, and a folder, view or webhook names the type in a way `types/move-blocked` or `types/move-settings-authority` would refuse, then the server MUST rewrite no setting, set `result.settings_rewritten` to `false`, and answer in `result.settings_error` the `code`, `message` and `details` of the `409 type_move_blocked` that `POST /types/{id}/move` would answer at that point, with `details.settings` naming each such setting.

**Reason:** a setting can come to name the type while the job runs, after the request that `types/move-blocked` would have refused; the caller is owed the same reason, and rewriting only the other settings would split what the person made.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › rewrites none of the settings, and says why, when a view or folder comes to name the type in a way a move can't rewrite`.

### `types/move-settings-delivered`

When a type move rewrites a folder or a view, the server MUST deliver its `item.updated` to the outbound webhooks it matches.

**Reason:** a folder or a view is one item a person made, not one of the thousands of items `items/bulk-fanout` holds back.

**Tests:** `compliance/type-move.test.ts › delivers the rewrite of a folder and of a view to a webhook`.

### `types/move-webhook-pattern`

The server MUST NOT change a webhook whose `type_filter` is a pattern, such as `acme.*`, when it moves a type's items.

**Tests:** `compliance/type-move.test.ts › rewrites the folders, views and webhooks that name the type once every item has moved`.

### `types/move-errors`

If a type move's job leaves an item it selected unmoved, then the server MUST count it in the job's `result.errored` and report it in `result.errors` among the first 100 such items.

**Tests:** `compliance/type-move.test.ts › moves what the new type accepts, rewrites no setting, and a second run finishes`, `› lists the first 100 items a move left and counts every one`.

### `types/move-remaining`

When a type move's job finishes, the server MUST set `result.remaining` to how many items of the type, in any state, the key's source filter shows, and `result.remaining_hidden` to whether an item of the type that the filter hides remains.

**Reason:** an item the job refused, one written while it ran and one the key can't see all keep the settings from being rewritten, and the caller must learn which without being told what it may not see.

**Tests:** `compliance/type-move.test.ts › moves what the new type accepts, rewrites no setting, and a second run finishes`, `› moves only the items the key's source filter shows, and says others remain without counting them`, `compliance/bulk-job-holds.test.ts › counts an item of the old type written while it runs as remaining, and rewrites no setting`.

### `types/move-partial`

If an item of the type remains once a type move's job has run, then the server MUST set `result.settings_rewritten` to `false` and rewrite no setting.

**Reason:** settings rewritten while items of the old type remain would stop showing those items.

**Tests:** `compliance/type-move.test.ts › moves what the new type accepts, rewrites no setting, and a second run finishes`, `› moves only the items the key's source filter shows, and says others remain without counting them`, `compliance/bulk-job-holds.test.ts › counts an item of the old type written while it runs as remaining, and rewrites no setting`.

### `types/move-rerun`

When a later `POST /types/{id}/move` names the same type, the server MUST move the items an earlier move left and then rewrite the settings as `types/move-settings` says.

**Tests:** `compliance/type-move.test.ts › moves what the new type accepts, rewrites no setting, and a second run finishes`.

### `types/move-blocked`

If a folder, view or webhook setting names the type in a way a move can't rewrite, then the server MUST answer `POST /types/{id}/move`, dry run or not, `409 type_move_blocked` with `details.settings` naming each, with `reason` `filter_term` for a `query.filter` term on `type` whose answer would change and that isn't a `type eq` or `type neq` naming the type, or a `query.filter` that rewriting would make longer than a filter may be, `placement_conflict` for a `first_placement` that places the two types in different directories, or `subtypes` for a webhook's `type_filter` naming a type with subtypes, and move nothing.

**Tests:** `compliance/type-move.test.ts › refuses a move a setting would stop, naming each setting and moving nothing`, `› moves the items of a parent type, leaving its subtypes' items and keeping the folder holding them`, `› refuses a move that would make a filter longer than a filter may be`.

### `types/move-settings-authority`

If the key sending `POST /types/{id}/move` couldn't change a folder, view or webhook naming the type through that setting's own operation, then the server MUST answer `409 type_move_blocked` with that setting's `reason` `not_permitted`, and move nothing.

**Reason:** a move must not reach a setting its caller couldn't change directly: a folder or view takes write on `system.folder` or `system.view`, and a webhook takes `webhooks.manage` and the key or app that made it. An owner's key that holds `keys.manage` removes another maker's webhook instead, and the move then goes through.

**Tests:** `compliance/type-move.test.ts › refuses a move naming a setting the key may not change, before moving anything`, `compliance/webhooks-owner-reach.test.ts › deletes a revoked key's subscription, after which a type move it blocked goes through`.

### `types/move-settings-ids`

When the server names a folder, view or webhook setting in a type move's answer, its job's `result.settings` or `result.settings_left` or a `type_in_use` refusal, the server MUST give the setting's `id` only to a credential that may read it, and name any other setting by its `kind` and `field` alone, with `reason` `not_permitted` on a move: a folder to one whose type map grants read on `system.folder`, a view to one that grants read on `system.view`, and a webhook to a credential holding `webhooks.manage` that made it or that also holds `keys.manage`.

**Reason:** a setting's own operations hide it from a credential that may not read it, and a move or a delete must not tell that credential more.

**Tests:** `compliance/type-move.test.ts › names a setting the key may not read without its ID, on a move and a delete`, `compliance/webhooks-owner-reach.test.ts › deletes a revoked key's subscription, after which a type move it blocked goes through`.

### `types/move-cascade-mark`

When a type move gives an item in the bin the type `to`, the server MUST decide who may be told that item's ID in the cascade marks naming it, as `items/cascade-mark-names` says, by `to`.

**Reason:** the marks follow the item they name, and a key that may read only `to` may read the item.

**Tests:** `compliance/type-move.test.ts › names the new type for the items a moved root took into the bin`.

### `types/move-grants`

The server MUST NOT change a key's or app's type map when it moves a type's items.

**Reason:** a type map is what the owner granted, and only the owner widens or narrows it.

**Tests:** `compliance/type-move.test.ts › lists the keys whose type map names the type, leaves them as they are, and a delete goes past them`.

## Deleting a type

### `types/delete`

When a key holding `schema.write` whose type map grants write on it sends `DELETE /types/{id}` for a type registered at run time that no item holds and no other type names as parent, the server MUST remove it.

**Tests:** `compliance/type-registry.test.ts › deletes a type with no items`.

### `types/delete-in-use`

If a key holding `schema.write` whose type map grants write on it sends `DELETE /types/{id}` without `force=true` for a type registered at run time that an item holds, in any state, or that a folder, view or webhook setting names as `types/move-settings` lists them, then the server MUST answer `409 type_in_use` with `details.item_count` and `details.settings`.

**Reason:** a delete never rewrites a setting. A setting naming a type that is gone holds nothing, so the caller moves the items, which rewrites the settings, or changes the settings first.

**Tests:** `compliance/type-registry.test.ts › rejects deleting a type that has items`, `› refuses to delete a type that has only an item in the bin`, `compliance/type-move.test.ts › refuses a delete while a folder, view or webhook names the type, and deletes it once none does`.

### `types/delete-grants`

The server MUST NOT refuse `DELETE /types/{id}` because a key's or app's type map names the type.

**Tests:** `compliance/type-move.test.ts › lists the keys whose type map names the type, leaves them as they are, and a delete goes past them`.

### `types/delete-subtypes`

If a key holding `schema.write` whose type map grants write on it sends `DELETE /types/{id}` for a type registered at run time that another type names as parent, then the server MUST answer `409 type_has_subtypes` with `details.subtype_ids`, with `force=true` or without, before any answer about its items.

**Tests:** `compliance/type-registry.test.ts › refuses deleting a parent while a subtype still declares it`, `› refuses force against a parent, ahead of the items it holds`.

### `types/delete-force`

When a key holding `schema.write` whose type map grants write on it sends `DELETE /types/{id}?force=true` for a type registered at run time that items hold or settings name but no other type names as parent, the server MUST remove the type and keep the items and the settings as they are.

**Tests:** `compliance/type-registry.test.ts › force-deletes a type that has items`, `› refuses a write to an item a forced delete left, until its type is registered again`, `compliance/type-move.test.ts › force-deletes a type a folder names, and leaves the folder as it is`.

### `types/delete-force-value`

If `DELETE /types/{id}` names a `force` that is neither `true` nor `false`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/type-registry.test.ts › refuses a force that is not true or false`.

### `types/delete-permission`

If a key without `schema.write` sends `DELETE /types/{id}`, then the server MUST answer `403 forbidden` with `details.required_scope` `schema.write`.

**Tests:** `compliance/type-evolution.test.ts › refuses the delete to a key without schema.write, force included`, `compliance/type-registry.test.ts › refuses both schema.write doors to a key without it, and declares the refusal`.

### `types/orphan-write`

While a type is unregistered, if a write would set the properties, tier, time or natural key of an item of it, on `POST /items`, `PATCH /items/{id}`, a `POST /items/bulk` entry or a bulk action, then the server MUST refuse it `unknown_type`.

**Tests:** `compliance/type-registry.test.ts › refuses a create of a type that was force-deleted under it`, `› refuses a write to an item a forced delete left, until its type is registered again`, `› refuses a bulk upsert and a bulk action onto an item a forced delete left`, `› refuses a change of tier or time to an item a forced delete left, singly and in bulk`.

### `types/orphan-kept-writable`

While a type is unregistered, the server MUST let an item of it have its tags, extensions and lifecycle state written.

**Reason:** an item nothing can describe can still be put away.

**Tests:** `compliance/type-registry.test.ts › keeps the tags, extensions and lifecycle of an item a forced delete left writable`, `compliance/restore-items-shape.test.ts › restores an item of a force-deleted type as the archive holds it, writable for tags, extensions and lifecycle, and restores its own export again`.

### `types/orphan-read`

While a type is unregistered, the server MUST return its items from `GET /items/{id}`, `GET /items`, `GET /search`, `GET /items/{id}/versions` and `GET /items/{id}/edges`.

**Reason:** a forced delete keeps the items (`types/delete-force`), and an item nothing can describe is still an item a person made. An item restored under an unregistered type is read the same way (`archive/restore-items-orphan`).

**Tests:** `compliance/restore-items-shape.test.ts › restores an item of a force-deleted type as the archive holds it, writable for tags, extensions and lifecycle, and restores its own export again`.

### `types/orphan-reregistered`

When a type is registered again, the server MUST hold each later write to its items to the schema it is registered with.

**Tests:** `compliance/type-registry.test.ts › refuses a write to an item a forced delete left, until its type is registered again`.

### `types/delete-race`

When an item write races `DELETE /types/{id}`, the server MUST either count the item, refusing a delete without `force=true` `409 type_in_use`, or refuse the item `unknown_type`.

**Tests:** `compliance/write-order.test.ts › counts an item that lands before a waiting type deletion`, `› refuses an item whose type was deleted before its write starts`.

## Version policy

### `types/version-policy-values`

If a type's `version_policy` names a `recent_days`, `daily_snapshot_days` or `weekly_snapshot_days` that is not a whole number from 0 to 36500, or a `max_versions` that is not a whole number from 1 to 1000000, then the server MUST answer `400 invalid_schema` naming it.

**Reason:** these are the ranges of the instance settings `version_recent_days`, `version_daily_snapshot_days`, `version_weekly_snapshot_days` and `version_max_versions`, so one range holds for a policy wherever it is declared. What a window of 0 means is `housekeeping/thinning-zero`.

**Tests:** `compliance/version-policy.test.ts › refuses a number outside the range of its field, naming the field: %s`, `compliance/version-policy.test.ts › names the field on a replacement that breaks the version policy, and registers nothing on a create`.

### `types/version-policy-order`

If a type's `version_policy` names a window that ends sooner than an earlier one it names, in the order `recent_days`, `daily_snapshot_days`, `weekly_snapshot_days`, then the server MUST answer `400 invalid_schema` naming the window that ends too soon.

**Tests:** `compliance/version-policy.test.ts › refuses windows out of order, naming the one that ends too soon`, `› registers a policy of whole numbers in range and in order`, `› refuses the same on a replacement and keeps the type as it was`, `compliance/version-policy.test.ts › names the field on a replacement that breaks the version policy, and registers nothing on a create`.

## Retention policy

A type's `retention_policy` sets how long the items it holds stay in the feed tier. Its one key, `feed_days`, is read by the `feed-expiry` job (`housekeeping/feed-expiry-window`).

### `types/retention-policy-values`

If a type's `retention_policy` names a `feed_days` that is neither `null` nor a whole number from 1 to 36500, or is itself not an object, then the server MUST answer `400 invalid_schema` naming it.

**Reason:** 36500 days, a hundred years, is the largest window an instance setting takes, and it keeps the date a job computes from it inside what a date can hold.

**Tests:** `compliance/retention-policy.test.ts › refuses a feed_days that is not a whole number of days from 1 to 36500 or null, naming the field`, `› accepts a window of 1 day, of 36500 days and null`.

### `types/retention-policy-merge`

When a type names a `retention_policy`, the server MUST store it and answer it on `GET /types/{id}` merged through the parent chain key by key, a `feed_days` the type names, `null` included, replacing its parents'.

**Reason:** a child that names `null` keeps its feed items although its parent expires them, and a type that names no `feed_days` takes its parent's.

**Tests:** `compliance/retention-policy.test.ts › reads back the window a parent declares, a child's own or null replacing it`, `› registers a policy on a child and answers it on a replacement`.

## Enforcement levers

`GET /config`, `PUT /config` and `PATCH /config` hold the instance's levers beside its retention settings.

### `types/config`

When a key holding `config.manage` sends `PUT /config`, the server MUST replace the configuration whole and answer it beside the instance's identity, as `GET /config` then reads it (`instance/config-takes-back-read`).

**Tests:** `compliance/schema-enforcement.test.ts › PUT replaces the configuration wholesale and GET reads it back`.

### `types/config-refused`

If `PUT /config` names a lever of the wrong shape, other than one missing a member it requires, or a key it does not know, then the server MUST answer `400 validation_error` and keep the configuration.

**Tests:** `compliance/schema-enforcement.test.ts › refuses a lever of the wrong shape`, `› refuses a configuration key it does not know, and keeps the configuration`.

### `types/config-lever-missing-field`

If `PUT /config` names `enforcement.strict_mode` without `types`, or `enforcement.source_allowlist` or `enforcement.source_filter` without `types` or `sources`, then the server MUST answer `400 missing_required_field` naming the missing member's path in `details.field`.

**Tests:** `compliance/instance-config.test.ts › names the field a lever lacks with missing_required_field, and keeps the configuration`.

### `types/config-permission`

If a key without `config.manage` sends `GET /config`, `PUT /config` or `PATCH /config`, then the server MUST answer `403 forbidden` with `details.required_scope` `config.manage`.

**Reason:** `config.manage` also sets how long the audit log, the trash, the versions and the other retained records are kept. A holder may shorten a retention, and the shortening stands: the next run of the cleanup job removes what is now older, and nothing asks the owner again. A key that may only read the audit log holds no `config.manage`, so it cannot shorten the trail it reads.

**Tests:** `compliance/schema-enforcement.test.ts › refuses all three doors to a key without config.manage`.

### `types/strict-mode`

Where the `enforcement.strict_mode` that holds for the writing key, its own override's if the override names one and else the instance's, names a type in `types`, the server MUST refuse a write of an item of exactly that type that names a property neither the type nor an ancestor declares, with `400 invalid_properties`.

**Tests:** `compliance/schema-enforcement.test.ts › strict-on rejects unknown property with invalid_properties`, `› default-off accepts unknown property on core.note write`, `› holds strict mode and the source allow-list to the type named, not its subtypes`, `› strict-on rejects the same unknown property through the bulk door, on both halves of an upsert`, `› strict-on rejects the same unknown property through the update door`, `› strict-on refuses the same unknown property per item of a bulk update_properties job`.

### `types/strict-mode-code`

When `enforcement.strict_mode` refuses a property that no type declares, the server MUST carry `details.code` of `unknown_property` beside the code `invalid_properties`.

**Tests:** `compliance/schema-enforcement.test.ts › strict-on rejects the same unknown property through the update door`, `› strict-on rejects the same unknown property arriving through the restore door`, `› strict-on refuses the same unknown property per item of a bulk update_properties job`.

### `types/strict-mode-declared`

Where `enforcement.strict_mode` names the type of an item, the server MUST take a patch that names only declared properties, whatever else the type requires.

**Reason:** the lever refuses an undeclared property and nothing else. A missing required property is the store's refusal and carries the store's reason, so a lever that read a patch as a complete set would refuse an ordinary update under a message naming the wrong cause. The lever judges the properties the caller sent and not the merge they land in, because a merge would freeze every item that already carries an undeclared property from before the lever was set.

**Tests:** `compliance/schema-enforcement.test.ts › takes a patch naming only declared properties, whatever else the type requires`.

### `types/strict-mode-off`

Where `enforcement.strict_mode` does not name the type of an item, the server MUST take a property that no type declares on `POST /items`, `POST /items/bulk` and `PATCH /items/{id}`, and serve it back.

**Tests:** `compliance/schema-enforcement.test.ts › default-off accepts unknown property on core.note write`, `› default-off accepts through the bulk and update doors as it does through the create door`.

### `types/strict-mode-job`

When a `POST /items/bulk-actions` job with `update_properties` writes an item, the server MUST ask `enforcement.strict_mode` as it stands then, for the credential that queued the job as that credential stands then.

**Reason:** every other operation asks when it writes, so a lever set while a job waits holds for it. A job whose queuing credential is gone writes nothing more (`items/job-credential-lost`).

**Tests:** `compliance/bulk-job-holds.test.ts › is asked of every item the job writes, as it stands then`, `› is asked for the credential as it stands then, so a key loosened while the job waits writes its items`.

### `types/source-allowlist`

Where the `enforcement.source_allowlist` that holds for the writing key, its own override's if the override names one and else the instance's, names a type in `types`, if `POST /items` or a `POST /items/bulk` entry writes an item of exactly that type under a source the list does not name, then the server MUST refuse it `403 forbidden` with `details.type`, `details.source` and `details.allowed`.

**Tests:** `compliance/schema-enforcement.test.ts › rejects writes from non-listed source`, `› accepts writes from listed source`, `› asks it of every bulk entry, under the source the entry resolves to`, `› holds strict mode and the source allow-list to the type named, not its subtypes`.

### `types/allowlist-writerless-stored`

When `PUT /config` or `PATCH /config` sets an `enforcement.source_allowlist` that leaves a listed type without a writer, the server MUST store the list as sent.

**Reason:** an owner may set a rule before the key it is meant for exists.

**Tests:** `compliance/enforcement-writes.test.ts › names each listed type that no key under a listed source may write, and keeps the list as sent`.

### `types/allowlist-writerless-named`

When `PUT /config` or `PATCH /config` sets `enforcement.source_allowlist`, or `POST /restore` adds the archive's, the server MUST name in the answer's `types_without_writer`, in the order listed, each listed type that no credential of `types/allowlist-writer` may create an item of under a listed source.

**Reason:** every app and key would be refused for such a type, the owner's own included, until the rule changes or such a credential exists.

**Tests:** `compliance/enforcement-writes.test.ts › names each listed type that no key under a listed source may write, and keeps the list as sent`, `› holds the settings tool to the revision it is sent`, `› names each type a restored allow-list leaves without a writer, and none once a key may write it`.

### `types/allowlist-writer`

When the server answers `types_without_writer`, the server MUST count as a credential that may write each key neither revoked nor expired and each app grant not ended, judged as an item write under that source would judge it on the state the configuration write or the restore commits.

**Reason:** that takes in the type permissions, wildcards and `app.*` included, the sources a key claims or may name for an import, and an allow-list the key's own override sets.

**Tests:** `compliance/enforcement-writes.test.ts › counts a grant through a wildcard, a claimed source and an import source`, `› judges a key by the allow-list its own override holds it to`, `› names a type once its only writer is revoked`, `› names a type once its only writer has expired`, `› judges the keys as they stand in the write, after a revoke queued ahead of it`, `› counts an app's grant, and not one the owner ended`.

### `types/allowlist-writers-quiet`

When a `PUT /config` or `PATCH /config` sets, or a `POST /restore` adds, no `enforcement.source_allowlist` or one whose listed types each have a writer, the server MUST NOT answer `types_without_writer`.

**Tests:** `compliance/enforcement-writes.test.ts › answers a write that removes the allow-list, or sets none, with no types_without_writer`, `› counts a grant through a wildcard, a claimed source and an import source`, `› answers a restore that adds no allow-list with no types_without_writer`, `› names each type a restored allow-list leaves without a writer, and none once a key may write it`.

### `types/source-filter`

Where the `enforcement.source_filter` that holds for the reading key, its own override's if the override names one and else the instance's, names types and sources, the server MUST leave out of every read that returns a set, a listing, search, export, stats and the tag counts among them, each item of a named type or a type under it whose source the filter does not name.

**Reason:** the event stream and webhook deliveries carry whole items too, and are held to the same filter by `events/source-filter-item` and `events/delivery-source-filter-item`.

**Tests:** `compliance/schema-enforcement.test.ts › narrows reads to listed sources`, `› narrows every read that returns a set, not just the list route`, `› narrows only the types the source filter names, and their subtypes`.

### `types/source-filter-missing-source`

The server MUST judge an item that carries no source, under a source filter, as an item whose source is `unknown`.

**Reason:** every read answers such an item's `source` as `unknown`, so a filter naming `unknown` names it.

**Tests:** `compliance/source-filter-missing-source.test.ts › is decided by the source filter as an item whose source is unknown`.

### `types/source-filter-by-id`

The server MUST NOT apply `enforcement.source_filter` to the item or edge a read by id names.

**Reason:** the filter narrows what a key's reads return, not whether a key can fetch an item it names, so what that item carries is narrowed as any read narrows it (`edges/read-source-filter`).

**Tests:** `compliance/schema-enforcement.test.ts › does not narrow a read by id`, `compliance/reach.test.ts › certifies a bulk read by id and answers listed for each item it returns, in order, false for a source-excluded one`, `compliance/edge-source-filter.test.ts › answers an edge by id whose from item the filter hides`.

## Shipped types

### `types/shipped`

The server MUST ship `core.bookmark`, `core.collection`, `core.conversation`, `core.entity`, `core.entity.person`, `core.entity.place`, `core.event`, `core.file`, `core.file.audio`, `core.file.image`, `core.file.video`, `core.file.webpage`, `core.highlight`, `core.media`, `core.media.album`, `core.media.article`, `core.media.book`, `core.media.episode`, `core.media.film`, `core.media.game`, `core.media.series`, `core.media.song`, `core.message`, `core.note`, `core.table` and `core.task`, each with fields and a label, and no other `core.*` type.

**Tests:** `compliance/types.test.ts › ships exactly the core types, each with fields and a label`, `compliance/type-registry.test.ts › lists registered types including core types`, `› gets a single type by type identifier`, `compliance/type-inheritance.test.ts › core entity/file/media subtypes resolve`, `compliance/type-label.test.ts › built-in types have labels`, `› get single type includes label`.

### `types/shipped-system`

The server MUST ship `system.connection`, `system.folder` and `system.view` and no other `system.*` type.

**Tests:** `compliance/system-types.test.ts › ships only the system types the server writes`, `› lists exactly the three system types the server writes`.

### `types/message`

The server MUST ship `core.message` requiring `from`, taking `to` as an optional list of identifiers in any format, and naming `body` its display body.

**Tests:** `compliance/core-message.test.ts › creates a message with body, from, and to`, `› creates with only the required from`, `› accepts participant identifiers in any format`, `› rejects a message missing from with invalid_properties naming it`, `› declares body as its display body field`, `› declares from, and not body, as required in the registry`.

### `types/collection`

The server MUST ship `core.collection` with no parent, declaring the `container` role, requiring `title` and taking `description`.

**Reason:** every other shipped container is a kind of media, so without it a person could gather notes, tasks or anything else into no collection.

**Tests:** `compliance/core-collection.test.ts › declares the container role, title required and description optional`, `› creates with only a title`, `› refuses a collection with no title, naming it`, `› holds items of any type through in-collection`.

### `types/body-optional`

The server MUST ship `core.note`, `core.media.article` and `core.message` with `body` declared and not required, so that a write to any of them without a `body` is accepted.

**Reason:** a note can be only a title, an article can be saved before its text is fetched, and a message can be only a photo or a file. A type requires only what it means nothing without.

**Tests:** `compliance/optional-body.test.ts › declares body as optional on core.note, core.media.article and core.message`, `› keeps the title of an article and the sender of a message required`, `› requires no field of a note`, `› creates with no properties at all`, `› creates with only a title, and takes a body later`, `› updates a note that has no body, leaving it without one`, `› creates through the bulk door`, `› still refuses a body of the wrong kind, naming it`, `› creates with only a title`, `› still refuses an article with no title, naming it`, `› creates with only a sender`, `› still refuses a message with no sender, naming it`.

### `types/article-doi`

The server MUST ship `core.media.article` with an optional `doi`, a `string` described as a Digital Object Identifier.

**Reason:** a DOI is how a paper or a journal article is cited, so an app that saves one can keep the identifier with it, as `core.media.book` keeps an `isbn`. The value is not checked for shape.

**Tests:** `compliance/field-rules.test.ts › lists doi as an optional string on core.media.article and keeps what an article writes`.

### `types/highlight`

The server MUST ship `core.highlight` requiring `text`, taking `note`, `color`, `start_location`, `end_location`, `locator_type`, `exact`, `prefix` and `suffix`, and declaring no `highlighted_at`.

**Reason:** the moment a highlight was made is the item's own `occurred_at`.

**Tests:** `compliance/highlight.test.ts › creates with only the required text property`, `› rejects a highlight missing the required text property`, `› roundtrips all optional properties`, `› keeps a quote anchor byte for byte, with spaces and line breaks at its ends`, `› accepts an optional note alongside text`, `› accepts each locator_type variant`, `› the moment the highlight was made is the system occurred_at`, `› has no highlighted_at property on item or properties`.

### `types/highlight-quote`

The server MUST ship `core.highlight` with `exact`, `prefix`, `suffix`, `start_location` and `end_location` as optional `string` fields that declare `searchable: false`.

**Reason:** `exact`, `prefix` and `suffix` are a W3C `TextQuoteSelector`, which finds a passage again in a source that changed. `text` already holds the passage, so the words around it would only match what the highlight does not say, and a position would make a search for a number find every highlight at that position.

**Tests:** `compliance/highlight.test.ts › lists exact, prefix, suffix, start_location and end_location as optional strings that search leaves out`, `› is not found by a word only its prefix or suffix holds, though another highlight is found by the same word in its text`, `› is not found by its start_location, though it is found by a word in its text and another highlight by the same number in its text`.

### `types/highlight-display`

The server MUST ship `core.highlight` with `display_hints.body_field` `text`, `display_hints.name_from_body` `false` and no `display_hints.title_field`.

**Reason:** a highlight's passage is what an app shows as its body, and never its name, however short. A highlight has no title of its own, so it is named after the item it is an excerpt of (`types/item-name-part`).

**Tests:** `compliance/highlight.test.ts › shows its passage as its body and has no title field`.

### `types/entity`

The server MUST ship `core.entity` requiring `name`, with `core.entity.person` and `core.entity.place` under it adding fields of their own.

**Tests:** `compliance/entity-subtypes.test.ts › creates a generic entity with required name field`, `› rejects entity without required name with invalid_properties naming it`, `› creates a person entity with person-specific fields`, `› creates a place entity with place-specific fields`, `› person inherits all entity fields`, `› requires an entity's name on a person and a place too`.

### `types/entity-contact-lists`

The server MUST ship `core.entity` with `emails`, `phones` and `addresses` as `array` fields of `object` entries and with no `email`, `phone` or `place` field, where an `emails` entry requires an `email` member `value` and takes a `string` member `label`, a `phones` entry requires a `string` member `value` whose `format` is `phone` and takes a `string` member `label`, and an `addresses` entry takes `label`, `street_address`, `locality`, `region`, `postal_code` and `country`, each a `string`.

**Reason:** a person or an organization has more than one email address, phone number and postal address, and a `label` says which is which in the writer's own words, such as work or home. A write that names `email`, `phone` or `place` is kept as any undeclared property is (`types/strict-mode-off`).

**Tests:** `compliance/contact-lists.test.ts › declares emails, phones and addresses as lists of entries, and no email, phone or place`, `› takes a person with two emails, two phones and an address`, `› refuses %s, naming the entry and the member`, `› keeps an email the type no longer declares as an undeclared property`.

### `types/core-labels`

The server MUST ship `core.entity.person` with the plural `People`, `core.media` with `Media`, `core.media.series` with `Series` and `core.file.audio` with `Audio`, each `url` field of a shipped type with the label `URL`, `core.entity`'s `phones` with `Phone Numbers`, and `core.task`'s `due_at` with `Due`.

**Reason:** a label or plural made from a name reads badly where the name abbreviates a word, as `url` would make `Url`, or where the regular rule gets the word wrong, as `Person` would make `Persons`; Marfa names these itself so that an app need not, and names others of the kind too, such as `Image URL` and `MIME Type`.

**Tests:** `compliance/type-label.test.ts › ships labels and plurals where a core field's name or type's label reads badly`.

### `types/entity-main-entry`

When an item of `core.entity` or a type under it is written with entries in `emails`, `phones` or `addresses`, the server MUST answer the entries in the order they were written.

**Reason:** the first entry is the main one, as each field's description says, so an app shows it where only one value fits.

**Tests:** `compliance/contact-lists.test.ts › takes a person with two emails, two phones and an address`.

### `types/connection`

The server MUST ship `system.connection` with `kind` taking `app` alone, a description that names no connector, and none of `attached_device`, `feed_activity`, `last_error_at`, `last_sync_at`, `mapping_reapply_until`, `next_run_at`, `runtime_status`, `triggers`, `connector_id`, `credential_id`, `configuration`, `direction` and `mapping`, in its fields, its description or an item it serves.

**Tests:** `compliance/system-types.test.ts › declares app as the only system.connection kind`, `› ships none of the system.connection fields no door accepts`, `› serves no system.connection carrying a field the type no longer declares`.

## Normalizing a candidate

### `types/normalize-authenticated`

When an authenticated caller sends `POST /types/normalize`, the server MUST admit the request without requiring type or metadata write permissions.

**Tests:** `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`.

### `types/normalize-answer`

When a valid candidate is sent to `POST /types/normalize`, the server MUST return its canonical declared definition in `type`, the canonical declared registered definition in `registered_type` and the canonical registered definition resolved as on `GET /types/{id}`, with the author's icon and not the owner's (`types/icon-read`), in `resolved_type`, from one registry view.

**Reason:** a connector compares what it would register with what is registered without write authority, so both come from one view of the registry.

**Tests:** `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`, `compliance/type-icons.test.ts › normalizes on the author's side, with the author's icon in resolved_type`.

### `types/normalize-declared-only`

When the server answers `POST /types/normalize`, the server MUST NOT include in `type`, `registered_type` or `resolved_type` a `plural`, or a label of a field or of a member of a field's entries, that no type in the chain declares (`types/plural`, `types/label-write-back`).

**Reason:** normalize answers what the server would store for a declaration, and a made plural or label is never stored. `GET /types/{id}` answers the made ones for display; a comparison of the two would otherwise find a difference no author made.

**Tests:** `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`.

### `types/normalize-absent`

When a candidate's identifier is not registered, the server MUST return `null` for `registered_type` and `resolved_type` from `POST /types/normalize`.

**Tests:** `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`.

### `types/normalize-defaults`

When `POST /types/normalize` returns a definition, the server MUST make field defaults explicit as `required: false` and `searchable: true`, derive a missing label as on registration and use registration's default version of 0.

**Tests:** `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`.

### `types/normalize-declared-refinements`

When `POST /types/normalize` returns `type` or `registered_type`, the server MUST preserve the leaf's own inherited-field refinements, policies, roles and version without adding fields declared only by its ancestors.

**Tests:** `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`.

### `types/normalize-inherited`

When a candidate sent to `POST /types/normalize` gives a field or a policy member that `types/inherited-not-stored` would leave out of the stored type, the server MUST leave it out of `type`.

**Reason:** a connector replaces a type whose `type` and `registered_type` differ, and would otherwise do so at every start.

**Tests:** `compliance/type-write-back.test.ts › normalizes a candidate as it would be stored`.

### `types/normalize-validation`

If a candidate sent to `POST /types/normalize` fails registration's schema or parent-chain validation, then the server MUST refuse it with the same validation status and code as registration.

**Tests:** `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`.

### `types/normalize-no-write`

When `POST /types/normalize` succeeds or is refused, the server MUST leave the type registry unchanged.

**Tests:** `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`.

### `types/normalize-no-audit`

When `POST /types/normalize` succeeds or is refused, the server MUST create no audit entry.

**Tests:** `compliance/connector-interfaces.test.ts › normalizes equivalent declarations without write authority and retains inherited refinements`.

## The owner's icon for a type

The owner can choose the icon any type is shown by, a core or connector type among them, without replacing its definition. The choice sits beside the definition, so the author's icon stays the default and a replacement of the definition leaves the choice alone. It is made at `PUT /types/{id}/icon` and cleared at `DELETE /types/{id}/icon`.

### `types/icon-set`

When a caller allowed by `types/icon-who` sends `PUT /types/{id}/icon` with an `icon` that is an ID `types/icon-name` accepts, for a registered type, the server MUST keep it as the owner's icon for that type and answer `200` with the type as `GET /types/{id}` now answers it, bare.

**Reason:** an owner tells types apart by their icons, and a core or connector type's author cannot know which icon its owner wants. A core type can't be replaced, and a connector writes its own types again when it starts, so a choice made in the definition would not last.

**Tests:** `compliance/type-icons.test.ts › sets the owner's icon for a type and reads it back`.

### `types/icon-clear`

When a caller allowed by `types/icon-who` sends `DELETE /types/{id}/icon` for a registered type, the server MUST remove the owner's icon for that type, whether or not one was set, and answer `200` with the type as `GET /types/{id}` now answers it, bare.

**Reason:** clearing restores the author's default, and a clear that failed for a type with no choice would make the call unsafe to repeat.

**Tests:** `compliance/type-icons.test.ts › clears the owner's icon, and clearing again changes nothing`.

### `types/icon-read`

While the owner has an icon for a type, the server MUST answer it as that type's `display_hints.icon` on `GET /types/{id}`, in the listing at `GET /types` and in the answer to `PUT /types/{id}`, in place of the icon the type's definition names.

**Reason:** an app reads one icon and has no second field to consult, and a subtype that sets no icon of its own takes the owner's icon for its parent, as `types/read-display-hint` says for any hint; a device reads the same answer from its catalog (`device/catalog-icon`).

**Tests:** `compliance/type-icons.test.ts › answers the owner's icon in place of the author's, on the read, the list and a subtype`.

### `types/icon-kept`

When a caller replaces a type with `PUT /types/{id}`, the server MUST keep the owner's icon for that type apart from the stored definition.

**Reason:** the replacement never copies the owner's icon into the definition, so clearing it shows the author's own icon again. A connector writes its types again at each release; a choice it wiped would be lost at the next update.

**Tests:** `compliance/type-icons.test.ts › keeps the owner's icon through a replacement of the type`.

### `types/icon-write-back`

When the `display_hints.icon` a caller submits to `PUT /types/{id}` equals the owner's icon for that type, the server MUST store the icon the definition already had, or none if it had none.

**Reason:** a caller that reads a type and writes the answer back sends the owner's icon as if the author had chosen it; storing it would make clearing the owner's icon show a name the author never wrote, and `types/icon-kept` could not hold.

**Tests:** `compliance/type-icons.test.ts › does not bake the owner's icon into the definition when a read is written back`.

### `types/hint-write-back`

When the definition stored for a type sets none of a display hint (`title_field`, `body_field`, `name_from_body` or `icon`) and the value a caller submits for it to `PUT /types/{id}` equals the value `GET /types/{id}` answers for that hint, the server MUST store no value for that hint.

**Reason:** a caller that reads a subtype and writes the answer back sends every hint the subtype takes from an ancestor, and the owner's icon an ancestor shows, as if the subtype had chosen it; storing them would stop the subtype following its ancestor (`types/read-display-hint`), and clearing the owner's icon would leave the subtype showing it. A subtype that sets a hint to a value other than the one it reads as keeps it.

**Tests:** `compliance/type-icons.test.ts › does not freeze the hints a subtype inherits when its read is written back`, `compliance/type-icons.test.ts › keeps a hint a subtype sets differently from its parent when its read is written back`.

### `types/label-write-back`

When the definition stored for a type names no `plural`, or no `label` for a field or a member of a field's entries, and the value a caller submits for it to `PUT /types/{id}` equals the value `GET /types/{id}` answers for it, the server MUST store no value for it.

**Reason:** a caller that reads a type and writes the answer back sends every plural and label the server made (`types/plural`, `types/field-label`) as if the author had chosen it; storing them would stop the plural following a later change of label and a field following a label an ancestor names. A value other than the one the type reads as is kept. So an author cannot fix a plural or label that equals the one the type already reads as: it goes on following its label, name or ancestor, and to keep it through a later change, the author names it after that change.

**Tests:** `compliance/type-label.test.ts › does not freeze a made plural or field label when a read is written back`.

### `types/icon-refused`

If `PUT /types/{id}/icon` names an `icon` that `types/icon-name` refuses, then the server MUST answer `400 invalid_schema` naming the member `icon`.

**Reason:** the owner's choice is drawn from the same sets as the author's, so it can hold no icon an app cannot draw; a refused call leaves the icon the type had.

**Tests:** `compliance/type-icons.test.ts › refuses an icon outside the pinned sets and a type nothing registered, and keeps the earlier choice`.

### `types/icon-missing-type`

If `PUT /types/{id}/icon` or `DELETE /types/{id}/icon` names a type nothing registered, then the server MUST answer `404 type_not_found`.

**Reason:** an icon belongs to a registered type, so a choice for a name nothing holds would wait for an unrelated type to be registered.

**Tests:** `compliance/type-icons.test.ts › refuses an icon outside the pinned sets and a type nothing registered, and keeps the earlier choice`.

### `types/icon-who`

When a local process, or a key holding `schema.write` and write on the type in its type map sends `PUT /types/{id}/icon` or `DELETE /types/{id}/icon`, the server MUST allow the call.

**Reason:** the icon is a presentation choice made over the author's, and who may set or clear it is exactly who may replace the type; a key that may not change a type's definition may not change how the owner sees it.

**Tests:** `compliance/type-icons.test.ts › allows a key with schema.write on the type and refuses one without`.

### `types/icon-who-refused`

If a key without `schema.write`, or without write on the type in its type map, sends `PUT /types/{id}/icon` or `DELETE /types/{id}/icon`, then the server MUST answer `403` (`forbidden` for the missing permission, `type_not_permitted` for the missing write on the type) and leave the owner's icon as it was.

**Reason:** changing the icon is replacing how the owner sees the type, so it needs what replacing the type needs, and a key that is a connector's gets no more and no less than any other.

**Tests:** `compliance/type-icons.test.ts › allows a key with schema.write on the type and refuses one without`.

### `types/icon-deleted`

When `DELETE /types/{id}` removes a type, the server MUST discard the owner's icon for it.

**Reason:** a type later registered under the same identifier starts without one, because a stale choice would give an unrelated type the icon the owner chose for a type that no longer exists.

**Tests:** `compliance/type-icons.test.ts › discards the owner's icon with the type`.

### `types/icon-audit`

When `PUT /types/{id}/icon` or `DELETE /types/{id}/icon` succeeds, the server MUST record an audit entry with the action `type.icon.set` or `type.icon.clear` and the type's identifier as the resource.

**Reason:** a presentation choice made over an author's default is a change to the registry that the owner can later account for.

**Tests:** `compliance/type-icons.test.ts › records the owner's icon change in the audit log`.

## Item names

In these statements, whitespace is a character with the Unicode property `White_Space`, a line ends at CR LF, LF, CR, U+2028 or U+2029, and a control character is one in the Unicode general category `Cc`. So U+0085 is whitespace and a control character but not a line end, and U+FEFF is none of the three. The server, in its summaries and in an item's `display` (`items/display-name`), and a device's working copy are held to the cases in `conformance/fixtures/item-display.json`.

### `types/item-name-fields`

When computing the name of an item that `types/item-name-part` does not name, the server MUST use the first property among its effective `display_hints.title_field`, `title`, `name`, effective `display_hints.body_field`, `body`, `text`, `filename`, `url` and `address`, in that order, leaving out effective `display_hints.body_field`, `body` and `text` where its effective `display_hints.name_from_body` is `false`, whose value is a string that produces nonblank text by `types/item-name-markdown` and `types/item-name-text`.

**Reason:** Existing display hints, inherited as in `types/read-display-hint`, let a custom type choose its name without a second naming configuration; a file's existing `title` also holds its filename. A highlight's passage is its body but never its name, however short, so `core.highlight` sets `name_from_body` to `false` and nothing names a highlight whose source cannot name it.

**Tests:** `compliance/item-summaries.test.ts › names every built-in and custom type with bounded plain text and fallback fields`, `compliance/item-summaries-display.test.ts › names every shared display case as a device does, and Untitled where a device answers no name`, `compliance/item-summaries.test.ts › names a highlight after the item it is an excerpt of, and never by its passage`, `compliance/item-display.test.ts › names and previews every shared case and part as a device does, null included`.

### `types/item-name-part`

When computing the name of an item that is the from item of an edge of a `with-hosts` type and whose effective `display_hints.title_field`, `title` and `name` produce no nonblank text, the server MUST name it `<label> <host name>`, by `types/item-name-text`, from the edge type's `label` and the name by `types/item-name-fields` and `types/item-name-empty` of the to item of the oldest such edge, by `created_at` and then `id`, whose to item is out of the bin and of a type the credential may read.

**Reason:** a comment or an attached file is read beside its host, so "Comment On Plan" says what it is where its first line would not. An excerpt has no title of its own either, so a highlight is "Excerpt From Thinking, Fast and Slow" rather than its passage, and several highlights may share that name. With no such host, its own fields name it, and then a host in the bin (`types/item-name-binned-host`). A device names a part by the same rule (`device/item-name-part`).

**Tests:** `compliance/item-summaries.test.ts › names a part with no title after its oldest host out of the bin, at read time`, `› names every shared part case as a device does`, `› names a highlight after the item it is an excerpt of, and never by its passage`, `› names a part after a host only for a credential that reads the host's type, in the summaries, the bin and a q match`, `compliance/mcp.test.ts › names a part after a host the caller may read, and never after one it may not`, `› names a part by the types the caller may read, whatever its edge access`, `› names a part in the bin after its host out of the bin, as the owner's bin does`, `› names a part after its oldest host when it has more hosts than an item read carries`, `compliance/item-display.test.ts › names and previews every shared case and part as a device does, null included`, `› names a part after a host only for a credential that reads the host's type, at each operation`, `› names a part in the bin after its host, and by its own fields once the host is in the bin`.

### `types/item-name-binned-host`

When computing the name of an item that `types/item-name-part` does not name and whose fields give no name by `types/item-name-fields`, the server MUST name it `<label> <host name>`, as `types/item-name-part` does, after the to item of the oldest edge of a `with-hosts` type from it, by `created_at` and then `id`, whose to item is in the bin and of a type the credential may read.

**Reason:** a book goes to the bin with its highlights, and a highlight has no name of its own, so without its book each one would be a row of "Untitled". A comment has words of its own, which say more once the item it is on is in the bin too. A device names a part by the same rule (`device/item-name-binned-host`).

**Tests:** `compliance/item-summaries.test.ts › names every shared part case as a device does`, `› names a part after a host only for a credential that reads the host's type, in the summaries, the bin and a q match`, `compliance/item-display.test.ts › names and previews every shared case and part as a device does, null included`, `› names a part after a host in the bin only for a credential that reads the host's type`, `compliance/mcp.test.ts › names a highlight in the bin after its source in the bin only for a caller that may read the source`, `cli/item-summaries.test.ts › lists a highlight in the bin by the name of the source it went there with`.

### `types/item-name-text`

When a name field contains text, the server MUST trim its surrounding whitespace, take its first line, replace each control character with a space, collapse each run of whitespace to one space and trim the result, limited to 120 Unicode code points with the last point replaced by `…` when shortened.

**Reason:** A device names an item by the same rule (`device/item-name`), so the server and a device show one name for one item.

**Tests:** `compliance/item-summaries.test.ts › names every built-in and custom type with bounded plain text and fallback fields`, `compliance/item-summaries-display.test.ts › names every shared display case as a device does, and Untitled where a device answers no name`, `compliance/item-display.test.ts › names and previews every shared case and part as a device does, null included`.

### `types/item-name-markdown`

When computing an item's name from its effective `display_hints.body_field`, `body` or `text`, the server MUST apply `types/item-name-text` to that property's value with its Markdown removed as `device/item-preview-frontmatter` through `device/item-preview-unclosed` remove it, each line inside a fence kept as written.

**Reason:** A body is Markdown, so a note whose body starts `# Plan` is named `Plan`, and a body that is only Markdown syntax gives no name. The other name fields hold plain text and keep every character.

**Tests:** `compliance/item-summaries-display.test.ts › names every shared display case as a device does, and Untitled where a device answers no name`, `compliance/item-display.test.ts › names and previews every shared case and part as a device does, null included`.

### `types/item-name-empty`

When no name candidate produces nonblank text, the server MUST return `Untitled` as the item's name everywhere but in the item's own `display`, where `items/display-name-none` holds.

**Reason:** a summary and the name of a part say something for an item nothing names, and an item's `display` leaves the placeholder to the app.

**Tests:** `compliance/item-summaries.test.ts › names every built-in and custom type with bounded plain text and fallback fields`, `compliance/item-summaries-display.test.ts › names every shared display case as a device does, and Untitled where a device answers no name`, `compliance/item-display.test.ts › names a part of a host with no name by the host's placeholder, and an empty item by null`.

### `types/delete-owner`

When the private local command sends `DELETE /types/{id}`, the server MUST apply the built-in type, existing-item, setting and subtype checks before removing an unused custom type.

**Tests:** `compliance/owner-trash.test.ts › lets the owner remove only unused custom types`.

### `types/delete-owner-force`

If the private local command sends `DELETE /types/{id}?force=true`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/owner-trash.test.ts › lets the owner remove only unused custom types`.

## Type provenance

### `types/creator-snapshot`

When a caller registers a type, the server MUST retain its canonical sign-in ID, kind and readable name in `provenance.created_by`, independently of the submitted definition and later replacements.

**Tests:** `compliance/types.test.ts › reports the creator after replacement and distinguishes built-in types`, `compliance/user-types.test.ts › registers a user type for an app the owner granted user.* write, recording the app as its creator`.

### `types/provenance-read`

When a caller reads or lists types, the server MUST return `provenance.origin` as `platform` for built-in types, `registered` for a type registered through `POST /types` or a restore, `plugin` for a type a plugin installed, or `unknown` for an unrecorded origin, with `provenance.plugin` naming the plugin's `name` and `version` for `plugin` and `null` otherwise, and `created_by` set to `null` where no creator is recorded.

**Reason:** A registered type can belong to any namespace that permits registration.

**Tests:** `compliance/types.test.ts › reports the creator after replacement and distinguishes built-in types`, `compliance/plugins.test.ts › reads a type a plugin installed with origin plugin, naming the plugin and its version`.

### `types/creator-archive`

When the server restores an accepted archive, the server MUST preserve a valid recorded type creator and leave an absent creator unknown, rather than attribute the type to the restoring sign-in.

**Tests:** `compliance/restore-archive.test.ts › preserves a recorded creator and leaves an absent creator unknown`.
