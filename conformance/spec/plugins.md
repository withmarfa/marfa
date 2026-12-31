# Plugins

A plugin is what an owner adds to Marfa: types under `common.*` or a root of its own, the edge types they use and, optionally, a connector. It arrives as a bundle, one JSON file named `<name>.plugin.json`, which `POST /plugins` installs. The server makes no request of its own to fetch one: the CLI or an app fetches the bundle and sends it (`cli/plugins-install-name`).

A bundle sets `format` to 1 and identifies the plugin by its `name`, `title`, `description`, `mark`, `maker` and `version`. The `marfa` field names the oldest Marfa release it supports. The `types` array holds type definitions with their guidance, and `edge_types` holds edge type definitions. The optional `connector` object describes the plugin's connector: its source, its kinds, its settings, its sign-in and where it runs. `PluginBundle` and `PluginConnector` in `openapi.json` define each field.

`POST /plugins` judges a bundle in this order and answers the first refusal: the bundle's shape, its connector section included, a type under a reserved root, the Marfa release it needs, the caller's permission, a connector without `connectors.manage`, the version installed, a newer version's connector source, the caller's sign-in for a newer version that changes its connector's `sign_in`, or its `code` beyond the `url`, the connector's source held elsewhere, a type the plugin did not install, a clash with a type below, a parent outside the bundle the caller may not write, each type's definition and the guidance it adds, changes or removes, what a newer version narrows, each edge type, and each kind's `default_mapping` against the types as installed.

## Installing

### `plugins/install-created`

When a caller holding `schema.write` and write on every type and edge type of a bundle sends `POST /plugins` with a plugin not installed, the server MUST answer `201` with the plugin's `name`, `version`, `title`, `description`, `mark`, `maker`, `marfa`, `types`, `edge_types`, `connector`, `connector_host`, `fingerprint`, `installed_at`, `installed_by`, `updated_at` and `outcome` `installed`.

**Tests:** `compliance/plugins.test.ts › installs a bundle and answers 201 with the plugin, its types and its edge types`.

### `plugins/install-one-write`

If `POST /plugins` would refuse any type or edge type of a bundle, then the server MUST register none of the bundle's types and edge types and keep no install record.

**Reason:** a plugin's types name each other, so half a plugin is a plugin that does not work.

**Tests:** `compliance/plugins.test.ts › registers neither type of a bundle whose second type is refused, though the bundle without it installs`.

### `plugins/install-type-refused`

If `POST /plugins` sends a bundle with a type `POST /types` would refuse for its definition, then the server MUST answer with the status and code that registration answers, with `details.type_id` naming the type.

**Reason:** installing uses the rules of registration, which the CLI shares (`cli/plugins-check-judges`). The types of one bundle are judged together, so they may name each other in any order.

**Tests:** `compliance/plugins.test.ts › registers neither type of a bundle whose second type is refused, though the bundle without it installs`, `› refuses 409 conflict a bundle whose edge type redefines a shipped one, and 400 missing_required_field a type with no fields, as registration does`.

### `plugins/install-unknown-key`

If `POST /plugins` sends a bundle with a top-level key outside `format`, `name`, `title`, `description`, `mark`, `maker`, `marfa`, `version`, `types`, `edge_types` and `connector`, then the server MUST answer `400 validation_error` with `details.errors` naming the key.

**Tests:** `compliance/plugins.test.ts › refuses 400 validation_error a bundle with a key it does not hold, a missing field or another format`.

### `plugins/install-shape`

If `POST /plugins` sends a bundle that lacks a field `plugins/install-unknown-key` lists other than `connector`, names a `format` other than 1, or gives a field another shape than `PluginBundle` in `openapi.json`, then the server MUST answer `400 validation_error` with `details.errors` naming each field.

**Tests:** `compliance/plugins.test.ts › refuses 400 validation_error a bundle with a key it does not hold, a missing field or another format`.

### `plugins/install-reserved-root`

If `POST /plugins` sends a bundle with a type whose identifier starts `core`, `system`, `marfa`, `app` or `user`, then the server MUST answer `403 forbidden` with `details.namespace` naming that root.

**Reason:** `core`, `system` and `marfa` are Marfa's, `app` holds an app's hidden machinery and `user` the owner's own types. A plugin's types sit under `common` or a root of its own.

**Tests:** `compliance/plugins.test.ts › refuses 403 forbidden a bundle with a type under a root kept for Marfa, apps or the owner, naming the namespace`, `› answers the first refusal in order: the bundle's shape before a reserved root, and a reserved root before the permission`.

### `plugins/install-newer-marfa`

While the server runs a release other than `0.0.0`, if `POST /plugins` sends a bundle whose `marfa` is a later release than the server's, then the server MUST answer `409 plugin_needs_newer_server` with `details.marfa` and `details.server`.

**Tests:** `compliance/plugins.test.ts › installs a bundle whose marfa is the release the server runs, and refuses 409 one whose marfa is later, naming both and installing nothing`.

### `plugins/install-development-any`

While the server runs the release `0.0.0`, a development build, when `POST /plugins` sends a bundle with any `marfa`, the server MUST install the bundle as it would one whose `marfa` it runs.

**Tests:** `compliance/plugins.test.ts › installs a bundle that names any Marfa on a development build`.

### `plugins/install-permission`

If a caller without `schema.write` sends `POST /plugins`, then the server MUST answer `403 forbidden` with `details.required_scope` `schema.write`.

**Reason:** installing registers and changes types and their guidance, as an owner does, so it takes the owner's schema permission.

**Tests:** `compliance/plugins.test.ts › refuses 403 a key without schema.write, one without write on a type of the bundle, and one without write on an edge type`, `› answers the first refusal in order: the bundle's shape before a reserved root, and a reserved root before the permission`.

### `plugins/install-type-write`

If a caller whose type map does not grant write on a type of the bundle sends `POST /plugins`, then the server MUST answer `403 type_not_permitted`.

**Tests:** `compliance/plugins.test.ts › refuses 403 a key without schema.write, one without write on a type of the bundle, and one without write on an edge type`.

### `plugins/install-edge-write`

If a caller whose edge map does not grant write on the `id` or the `reverse_name` of an edge type of the bundle, or on the reverse name of an edge type the instance holds under that `id`, sends `POST /plugins`, then the server MUST answer `403 edge_type_not_permitted`.

**Reason:** `POST /edge-types` checks both names of an edge type (`edges/types-register-id`), and installing registers edge types as it does.

**Tests:** `compliance/plugins.test.ts › refuses 403 a key without schema.write, one without write on a type of the bundle, and one without write on an edge type`, `› refuses 403 a key without write on an edge type's reverse name, as registering the edge type does`, `› refuses 403 the same or an older version to a key without write on an edge type's stored reverse name`.

### `plugins/install-parent-reach`

If a bundle gives a type a parent outside the bundle that Marfa does not ship and that is not under `common`, and the caller's type map does not grant write on that parent, then the server MUST answer `403 type_not_permitted`.

**Reason:** a plugin's type may build on a common type another plugin installed with no write on it, since installing already takes the owner's schema permission; a parent the owner made stays theirs, as `types/parent-reach` holds for registration.

**Tests:** `compliance/plugins.test.ts › installs a type under another plugin's common type with no write on it, and refuses one under an owner's type`.

### `plugins/install-type-exists`

If a bundle holds a type the instance holds that the same plugin did not install, then the server MUST answer `409 type_exists` with `details.type_id` naming it.

**Tests:** `compliance/plugins.test.ts › refuses 409 type_exists a bundle with a type the plugin did not install`.

### `plugins/install-provenance`

When `POST /plugins` installs or updates a type, the server MUST record the plugin's `name` and `version` as the type's provenance, which a read answers as `types/provenance-read` says.

**Tests:** `compliance/plugins.test.ts › reads a type a plugin installed with origin plugin, naming the plugin and its version`, `› takes a version that adds a field and an enum value, and reads the new version on its types`.

### `plugins/install-guidance`

When the local socket, a key the owner made that holds `schema.write`, or an app's access token that holds `schema.write` and whose browser session began at most 900 seconds before the request sends `POST /plugins` with a type whose definition carries `guidance`, the server MUST store the guidance as the bundle gives it.

**Reason:** installing a plugin is the owner's way to give a type guidance, besides writing it directly. Agents read guidance as instructions, so a person decides what it says, and a recent sign-in proves the owner is present at this app now (`types/guidance-app-recent`).

**Tests:** `compliance/plugins.test.ts › reads a type a plugin installed with origin plugin, naming the plugin and its version`, `compliance/guidance-step-up.test.ts › installs five guided types, an edge type and a connector when its owner signed in just now, and a challenged install writes no type, edge type, connector or plugin record`, `› is challenged at an upgrade that changes or removes guidance and writes nothing, upgrades for a recent sign-in, and is never challenged at an upgrade that leaves guidance as stored`.

### `plugins/install-guidance-app`

If an app's access token that holds `schema.write` and whose browser session began more than 900 seconds before the request, or after it, sends `POST /plugins` with a bundle that would add, change or remove a type's `guidance`, then the server MUST answer `401 insufficient_user_authentication` with `details.max_age` set to `900` and write no type, edge type, connector or plugin record.

**Reason:** the app sends the person to sign in again and installs the whole bundle with the new token (`types/guidance-app-challenge`, `keys-and-oauth/step-up-writes-nothing`). A bundle installs whole or not at all, so one guided type holds back the rest.

**Tests:** `compliance/guidance-step-up.test.ts › installs five guided types, an edge type and a connector when its owner signed in just now, and a challenged install writes no type, edge type, connector or plugin record`, `› is challenged at an upgrade that changes or removes guidance and writes nothing, upgrades for a recent sign-in, and is never challenged at an upgrade that leaves guidance as stored`.

### `plugins/install-guidance-key`

If a key an app made, including an owner's key an app minted, or a key of unknown maker (`keys-and-oauth/unknown-maker`) sends `POST /plugins` with a bundle that would add, change or remove a type's `guidance`, then the server MUST answer `403 forbidden` with `details.changes` listing `guidance` and write nothing.

**Reason:** a key has no sign-in to renew, so only a key the owner made writes guidance (`types/guidance-app-made`). The same key installs the same plugin without guidance.

**Tests:** `compliance/plugins.test.ts › refuses guidance to an owner's key an app minted, on registration and on install, and takes both without it`, `compliance/guidance-step-up.test.ts › writes guidance through a key the owner made, and refuses a key an app made 403 with details.changes at a registration and an install`.

### `plugins/install-guidance-unchanged`

When a caller sends `POST /plugins` with a version whose types carry the `guidance` already stored for them, the server MUST judge the install without regard to who may write guidance.

**Reason:** guidance a version leaves as it is was already decided by a person; only a change to it needs one.

**Tests:** `compliance/guidance-step-up.test.ts › is challenged at an upgrade that changes or removes guidance and writes nothing, upgrades for a recent sign-in, and is never challenged at an upgrade that leaves guidance as stored`.

### `plugins/install-connector-permission`

If a caller without `connectors.manage` sends `POST /plugins` with a bundle that has a `connector` object, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`, and write nothing.

**Reason:** a connector reaches outside the instance on the owner's behalf, which `connectors.manage` grants; installing types alone keeps needing `schema.write`. Any credential holding both may install it.

**Tests:** `compliance/plugins.test.ts › refuses 403 a bundle with a connector to a key without connectors.manage, which installs the same bundle without one, and takes it with both, recording the SHA-256 of the bytes sent`.

### `plugins/install-fingerprint`

When `POST /plugins` installs or updates a plugin, the server MUST record as its `fingerprint` the SHA-256 of the request body's bytes as received, in lowercase hexadecimal, and answer it as `fingerprint` from `POST /plugins`, `GET /plugins` and `GET /plugins/{name}`.

**Reason:** a connector host checks later that the bundle it runs is the one installed. The digest is of the bytes the server received, so it equals another digest only of the same bytes.

**Tests:** `compliance/plugins.test.ts › refuses 403 a bundle with a connector to a key without connectors.manage, which installs the same bundle without one, and takes it with both, recording the SHA-256 of the bytes sent`, `› keeps plugin provenance and the install record through an export and a restore`.

### `plugins/install-edge-types`

When `POST /plugins` installs a bundle, the server MUST register each of its edge types the instance does not hold, keep one the instance holds alike, and widen one that differs only by taking more types at its ends.

**Tests:** `compliance/plugins.test.ts › installs a bundle and answers 201 with the plugin, its types and its edge types`.

### `plugins/install-edge-conflict`

If a bundle holds an edge type that Marfa ships, one whose `id` or `reverse_name` another edge type holds as a name, or one the instance holds that differs beyond the types its ends take and the words `plugins/update-edge-words` lets the plugin change, its `description`, `label` and `reverse_label` included, other than one `plugins/update-edge-unchanged` keeps, then the server MUST answer `409 conflict` with `details.edge_type` naming it.

**Reason:** a plugin names its edge types plainly, and the plugins repository keeps those names from clashing; an edge type registered in another shape, or in other words by someone other than the plugin, is someone else's. Its cardinality, names, properties and what a deletion does decide how edges already stored are read, so no version changes them.

**Tests:** `compliance/plugins.test.ts › refuses 409 conflict an edge type the instance holds in another shape`, `› refuses 409 conflict a bundle whose edge type redefines a shipped one, and 400 missing_required_field a type with no fields, as registration does`, `› refuses 409 conflict a bundle that changes the label of an edge type another source registered, and takes it with the labels as registered`, `› takes from the plugin that registered it a version that changes its description and labels, over a label the owner gave, and again once removed and installed, and refuses any other change`, `› refuses a version that changes the words of an edge type a person or another plugin registered, and keeps who registered it through an export and a restore`.

### `plugins/update-edge-unchanged`

When `POST /plugins` updates a plugin whose bundle defines an edge type the instance holds as the installed version of the plugin defined it, the server MUST keep the edge type as the instance holds it.

**Reason:** more than one plugin may bring an edge type. Once one of them corrects its words or widens its ends, or a person does, the others hold an older definition that they did not change, and it stops none of their updates. A first install, and one after the plugin was removed, has no installed version and is judged by `plugins/install-edge-conflict`.

**Tests:** `compliance/plugins.test.ts › takes a version that leaves its own definition of an edge type as it was, once another plugin corrected the words or widened the ends, and keeps the edge type as it stands`.

### `plugins/update-edge-words`

When `POST /plugins` installs or updates a plugin whose bundle gives an edge type that an install of the same plugin registered another `description`, `label` or `reverse_label`, the server MUST store the bundle's in their place, whoever last changed them, unless `plugins/update-edge-unchanged` keeps the edge type.

**Reason:** the words are the plugin's to correct, and a correction replaces a person's words as an update replaces a type's (`plugins/update-adds`). Who registered an edge type outlives the plugin's removal, as a type's provenance does, so the plugin installed again may still correct it. An edge type deleted and registered again belongs to who registered it last.

**Tests:** `compliance/plugins.test.ts › takes from the plugin that registered it a version that changes its description and labels, over a label the owner gave, and again once removed and installed, and refuses any other change`, `› refuses a version that changes the words of an edge type a person or another plugin registered, and keeps who registered it through an export and a restore`.

### `plugins/install-edge-refused`

If a bundle holds an edge type `POST /edge-types` would refuse for its definition, such as an identifier outside the edge type grammar or a key it does not read, then the server MUST answer with the status and code that registration answers, with `details.edge_type` naming it.

**Reason:** installing, registration and `marfa plugins check` judge an edge type by the same rules (`cli/plugins-check-judges`).

**Tests:** `device/plugins-check.test.ts › refuses an edge type that redefines a shipped one, or names a shipped edge as its reverse, as installing does`.

### `plugins/install-edge-stored`

If `POST /plugins` would register an edge type that `edges/types-register-cascade-to` or `edges/types-register-hosts-from` refuses at `POST /edge-types`, then the server MUST answer `403 type_not_permitted` with `details.edge_type` naming it.

**Reason:** installing registers edge types as `POST /edge-types` does, and a removed edge type can have left its edges (`edges/types-delete-force-keeps`).

**Tests:** `compliance/plugins.test.ts › refuses 403 a new plugin and a newer version whose edge type would take an item the key may not write to the bin with another, naming the edge type and not the item's type, and takes each from a key that may write it`.

## A plugin's connector

A plugin's connector is described by the bundle's `connector` object and recorded when the plugin is installed. Its `source` is the source the connector writes under, which belongs to the plugin from then on: one source has one connector.

### `plugins/connector-shape`

If `POST /plugins` sends a bundle whose `connector` object lacks a field `PluginConnector` in `openapi.json` requires, holds a key it does not define at any level, or gives a field another shape than it defines, then the server MUST answer `400 validation_error` with `details.errors` naming the path of each, such as `/connector/kinds` or `/connector/runs/where`.

**Reason:** a field the server does not read is one a connector host would act on without the owner's knowing, so a later field is a change to the contract, not something a bundle adds.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector section with an unknown key, no kinds, a kind type outside the bundle, a choice with no choices, a secret with a default or a sign-in naming an undeclared setting, naming each path and installing nothing`, `compliance/inbound-receipt.test.ts › refuses an inbound object with no signature, an unknown algorithm or an unknown key, naming each path and installing nothing`.

### `plugins/inbound-names`

If a bundle's `connector.inbound` names a kind the connector does not declare, or names in `signature.secret` a setting that is not one of the connector's secret settings, then the server MUST answer `400 validation_error` with `details.errors` naming that path, and install nothing.

**Tests:** `compliance/inbound-receipt.test.ts › refuses an inbound declaration that names an unknown kind, a setting that is not secret or an unread event a kind reads, naming each path and installing nothing`.

### `plugins/inbound-unread-read`

If a bundle's `connector.inbound` lists in `unread` an event that it also lists in `events` or `when_any_kind`, then the server MUST answer `400 validation_error` with `details.errors` naming that entry of `unread`, and write nothing.

**Reason:** the server declines an `unread` event whatever kinds are on (`inbound-webhooks/unread-declined`), so a kind that reads it would never see it.

**Tests:** `compliance/inbound-receipt.test.ts › refuses an inbound declaration that names an unknown kind, a setting that is not secret or an unread event a kind reads, naming each path and installing nothing`, `› declines a verified delivery whose event no kind reads whether its kinds are on or off, and stores the next once a newer version has a kind read it`.

### `plugins/inbound-header-dropped`

If a bundle's `connector.inbound` names as `event_header` or `signature.header` a header whose name begins with `Tailscale-`, in any case, then the server MUST answer `400 validation_error` with `details.errors` naming that path, and install nothing.

**Reason:** the server drops such a header from every delivery (`inbound-webhooks/receipt-no-tailscale`), so a check that reads it would never see it.

**Tests:** `compliance/inbound-receipt.test.ts › refuses an inbound declaration whose event or signature header is one the server drops, or whose two headers are one, naming each path and installing nothing`.

### `plugins/inbound-header-same`

If a bundle's `connector.inbound` names the same header, in any case, as `event_header` and as `signature.header`, then the server MUST answer `400 validation_error` with `details.errors` naming `/connector/inbound/signature/header`, and install nothing.

**Reason:** a delivery's one header cannot carry both the event and the signature.

**Tests:** `compliance/inbound-receipt.test.ts › refuses an inbound declaration whose event or signature header is one the server drops, or whose two headers are one, naming each path and installing nothing`.

### `plugins/connector-interval`

If a bundle's `connector.runs.every_minutes` is present and is not a whole number from 5 to 1440, then the server MUST answer `400 validation_error` with `details.errors` naming `/connector/runs/every_minutes`, and install nothing.

**Reason:** the interval is how often a connector host starts the connector, so a bundle declares it as a whole number of minutes, and the bounds keep a connector from running more than every five minutes or less than daily. A bundle that declares none runs every 15 minutes.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector's runs.every_minutes that is not a whole number from 5 to 1440, naming its path and installing nothing, and installs it at both bounds`.

### `plugins/connector-source`

If a bundle's `connector.source` has Unicode `White_Space` at either end, is empty, is longer than 200 characters, is `.` or `..`, or, ignoring case, starts with `oauth:`, `restored:`, `connector-host:` or `import:`, then the server MUST answer `400 validation_error` with `details.errors` naming `/connector/source`.

**Reason:** the connector's key holds the source as its own, so it follows the rules a key's source follows (`keys-and-oauth/claims-reserved`).

**Tests:** `compliance/plugin-connectors.test.ts › refuses a source a key could not hold, two kinds or settings of one name, and a default that does not fit its kind`.

### `plugins/connector-kind-type`

If a kind in a bundle's `connector.kinds` names as its `type` an identifier that is not the `id` of one of the bundle's `types`, then the server MUST answer `400 validation_error` with `details.errors` naming the kind's `type`.

**Reason:** a kind is what the connector brings, written as the plugin's own type; a type the plugin does not bring is mapped to, not brought.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector section with an unknown key, no kinds, a kind type outside the bundle, a choice with no choices, a secret with a default or a sign-in naming an undeclared setting, naming each path and installing nothing`.

### `plugins/connector-edge-types`

If a bundle's `connector.edge_types` is not an array, or holds an entry that is not an edge type identifier, names an edge type a second time, names one under `core`, `system`, `marfa`, `app` or `user`, names one whose `from_type_constraints` or `to_type_constraints` holds a `system` type, or names one that is neither the `id` of one of the bundle's `edge_types` nor an edge type Marfa ships, then the server MUST answer `400 validation_error` with `details.errors` naming `/connector/edge_types`, or `/connector/edge_types/<index>` for each such entry.

**Reason:** the connector's key writes each edge type the list names (`plugins/host-mint-holds`), so the list holds only edge types a connector may write: its plugin's own, or ones Marfa ships whose ends are not the server's own types, such as `in-folder`.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error an edge type the connector names that is unknown, named twice, reserved or on a system type, naming each path, and installs the bundle without them`, `device/plugins-check.test.ts › refuses a connector edge type that is unknown, named twice or on a system type, as installing does`.

### `plugins/connector-edge-types-dropped`

When `POST /plugins` sends a later version of an installed plugin whose connector keeps its `source` and names fewer `edge_types` than the version installed, the server MUST answer `200` with `outcome` `updated`.

**Reason:** a connector's `edge_types` is held as its kinds and settings are: a newer version may drop one. The key its host minted keeps what it holds until its host mints again (`plugins/host-mint-holds`).

**Tests:** `compliance/connector-reach.test.ts › mints a connector key holding write on the edge types its connector names, own and shipped, which writes both from its own item and no other`.

### `plugins/connector-names-unique`

If two kinds of a bundle's connector share a `name`, or two of its settings share a `name`, then the server MUST answer `400 validation_error` with `details.errors` naming the second.

**Tests:** `compliance/plugin-connectors.test.ts › refuses a source a key could not hold, two kinds or settings of one name, and a default that does not fit its kind`.

### `plugins/connector-setting-default`

If a setting of a bundle's connector gives a `default` that is not of its `kind`, is not one of its `choices`, or is given for a setting whose `secret` is `true`, then the server MUST answer `400 validation_error` with `details.errors` naming the setting's `default`.

**Reason:** a secret is set by the owner and never shipped in a bundle, which anyone can read.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector section with an unknown key, no kinds, a kind type outside the bundle, a choice with no choices, a secret with a default or a sign-in naming an undeclared setting, naming each path and installing nothing`, `› refuses a source a key could not hold, two kinds or settings of one name, and a default that does not fit its kind`.

### `plugins/connector-setting-secret-text`

If a setting of a bundle's connector whose `secret` is `true` has a `kind` other than `text`, then the server MUST answer `400 validation_error` with `details.errors` naming the setting's `secret`.

**Reason:** a secret is a credential the owner pastes in, which the command line reads as text from standard input (`cli/plugins-secret-stdin`), so a secret of another kind could never be set.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a secret setting of a kind other than text, naming its secret, and installs the same setting as text`.

### `plugins/connector-setting-choices`

If a setting of a bundle's connector of `kind` `choice` gives no `choices`, or a setting of another `kind` gives `choices`, then the server MUST answer `400 validation_error` with `details.errors` naming the setting's `choices`.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector section with an unknown key, no kinds, a kind type outside the bundle, a choice with no choices, a secret with a default or a sign-in naming an undeclared setting, naming each path and installing nothing`.

### `plugins/connector-setting-multiline`

If a setting of a bundle's connector gives a `multiline` that is not `true` or `false`, or gives `true` for a setting whose `kind` is not `text`, then the server MUST answer `400 validation_error` with `details.errors` naming the setting's `multiline`.

**Reason:** an app draws a multi-line field, secure for a secret, for a value such as a private key in PEM form, which a one-line field cannot hold.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a multiline on a setting that is not text or that is not true or false, naming its multiline, and installs a multiline text and secret`.

### `plugins/connector-sign-in`

If a bundle's `connector.sign_in` names in `client_id_setting`, `client_secret_setting` or `token_setting` a setting the connector does not declare, or names in `client_secret_setting` or `token_setting` a setting whose `secret` is not `true`, then the server MUST answer `400 validation_error` with `details.errors` naming that field of `/connector/sign_in`.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector section with an unknown key, no kinds, a kind type outside the bundle, a choice with no choices, a secret with a default or a sign-in naming an undeclared setting, naming each path and installing nothing`.

### `plugins/connector-sign-in-client-id`

If a bundle's `connector.sign_in` names in `client_id_setting` a setting whose `secret` is `true`, then the server MUST answer `400 validation_error` with `details.errors` naming `/connector/sign_in/client_id_setting`.

**Reason:** the address a sign-in starts at shows the client ID (`plugins/sign-in-url`), and the value of a secret setting is shown nowhere.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a sign-in whose client ID is a secret setting, or two of whose settings are one, naming the field and installing nothing`.

### `plugins/connector-sign-in-distinct`

If a bundle's `connector.sign_in` names one setting in both `client_secret_setting` and `token_setting`, then the server MUST answer `400 validation_error` with `details.errors` naming `/connector/sign_in/token_setting`.

**Reason:** the refresh token a sign-in stores would replace the client secret that the next request to the provider needs.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a sign-in whose client ID is a secret setting, or two of whose settings are one, naming the field and installing nothing`.

### `plugins/connector-code-url`

If a bundle's `connector.code` gives a `url` that is not an absolute address with the scheme `https` and a host, that holds a user name or a password, or that is longer than 2048 characters, then the server MUST answer `400 validation_error` with `details.errors` naming `/connector/code/url`.

**Reason:** a connector host fetches the connector's code from this address. `https` keeps the code from being changed on the way, and a bundle anyone can read carries no credential.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector code that is not https, a sha256 that is not 64 lowercase hex characters or a size out of range, naming each path and installing nothing`, `device/plugins-check.test.ts › refuses a connector code that is not https, or a sha256 that is not 64 hex characters, as installing does`.

### `plugins/connector-code-sha256`

If a bundle's `connector.code` gives a `sha256` that is not 64 characters, each a digit or a lowercase letter from `a` to `f`, then the server MUST answer `400 validation_error` with `details.errors` naming `/connector/code/sha256`.

**Reason:** a connector host runs the code it fetched only when its SHA-256 matches this one, and the bundle's `fingerprint` (`plugins/install-fingerprint`) covers it.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector code that is not https, a sha256 that is not 64 lowercase hex characters or a size out of range, naming each path and installing nothing`, `device/plugins-check.test.ts › refuses a connector code that is not https, or a sha256 that is not 64 hex characters, as installing does`.

### `plugins/connector-code-size`

If a bundle's `connector.code` gives a `size` that is not an integer from 1 to 268435456, then the server MUST answer `400 validation_error` with `details.errors` naming `/connector/code/size`.

**Reason:** a connector host stops a fetch that passes the size, so a wrong address cannot fill its disk.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector code that is not https, a sha256 that is not 64 lowercase hex characters or a size out of range, naming each path and installing nothing`, `device/plugins-check.test.ts › refuses a connector code that is not https, or a sha256 that is not 64 hex characters, as installing does`.

### `plugins/connector-code-update`

When the server takes a later version of an installed plugin for `POST /plugins` whose connector keeps its `source` and gives another `connector.code`, or none, the server MUST answer `200` with `outcome` `updated`.

**Reason:** each version of a plugin carries its own code, so its address and digest may change with the version, unlike its source (`plugins/connector-source-same`). Who may send such a version is in `plugins/code-step-up-key` and `plugins/code-step-up-challenge`.

**Tests:** `compliance/plugin-connectors.test.ts › answers a connector's code unchanged to its host, and takes a newer version that changes or drops it`.

### `plugins/connector-default-mapping`

If a kind in a bundle's `connector.kinds` gives a `default_mapping` that holds a member other than `enabled`, `tier`, `status_overrides` and `fields`, such as `tags` or `favorite`, or an `enabled` that is not a boolean, or that `PUT /plugins/{name}/connector/mapping` would refuse as the kind's entry with its own type as `target_type`, then the server MUST answer `400 validation_error` with `details.errors` naming each fault as a `path` under `/connector/kinds/<index>/default_mapping`.

**Reason:** a default lands a kind on its own type, where the key's type map alone decides what the connector writes (`plugins/reach-own-types`). A default the server takes is the one it answers, gives tiers by and reaches by, so the three never disagree. A default that turns the kind off is judged by shape alone, as a saved kind that is off is (`plugins/mapping-disabled-shape`). The owner's `tags` and `favorite` are not a default: a kind that does not want them does not declare them (`plugins/connector-kind-flags`).

**Tests:** `compliance/connector-mapping.test.ts › refuses at install a default_mapping that names a target type or a member a kind's mapping does not hold, or a field its own type refuses, naming each path`, `compliance/connector-mapping-choices.test.ts › refuses at install a default_mapping holding tags, favorite or an enabled that is not a boolean, naming each path`, `› answers the kind off at version 0, judges its default by shape alone, and stores the default for an enabled a save leaves out`.

### `plugins/connector-kind-flags`

If a kind in a bundle's `connector.kinds` gives `tags` or `favorite` that is not a boolean, then the server MUST answer `400 validation_error` with `details.errors` naming each path, such as `/connector/kinds/<index>/tags`.

**Reason:** `tags` and `favorite` on a kind say that the kind brings the person's own tags and favorite flag, so the owner's mapping offers a choice for each (`plugins/mapping-tags-default`).

**Tests:** `compliance/connector-mapping-choices.test.ts › refuses at install a kind whose tags or favorite is not a boolean, naming each path`.

### `plugins/connector-refused-nothing`

If `POST /plugins` refuses a bundle for its connector section, then the server MUST register none of its types and keep no install record.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 400 validation_error a connector section with an unknown key, no kinds, a kind type outside the bundle, a choice with no choices, a secret with a default or a sign-in naming an undeclared setting, naming each path and installing nothing`.

### `plugins/connector-kept`

When `POST /plugins` installs a bundle with a `connector` object, the server MUST answer the object as the bundle gives it as `connector` from `POST /plugins`, `GET /plugins` and `GET /plugins/{name}`.

**Tests:** `compliance/plugin-connectors.test.ts › installs a bundle with a well-formed connector, keeps the section as sent and records the connector with no host`, `› answers a connector's code unchanged to its host, and takes a newer version that changes or drops it`.

### `plugins/connector-recorded`

When `POST /plugins` installs a plugin with a connector, the server MUST record the connector with no host, so that the plugin reads `connector_host` `null` and no connector host lists it.

**Tests:** `compliance/plugin-connectors.test.ts › installs a bundle with a well-formed connector, keeps the section as sent and records the connector with no host`.

### `plugins/connector-host-field`

The server MUST answer a plugin's `connector_host` as the `id` of the connector host its connector is assigned to, or `null` for a plugin with no connector or a connector assigned to no host.

**Tests:** `compliance/plugin-connectors.test.ts › installs a bundle with a well-formed connector, keeps the section as sent and records the connector with no host`, `compliance/connector-hosts.test.ts › answers a host only the connectors assigned to it, and records when it was last seen`.

### `plugins/connector-source-plugin`

If `POST /plugins` sends a bundle whose `connector.source` is the source of another installed plugin's connector, and the plugin is not installed or its installed version has no connector, then the server MUST answer `409 connector_source_held` with `details.source` and `details.plugin` naming the plugin that holds it.

**Reason:** a source is where a connector keeps its state and writes its items, so two connectors under one source would write over each other.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 409 connector_source_held a second plugin with the same source, naming the plugin that holds it`.

### `plugins/connector-source-key`

If `POST /plugins` sends a bundle whose `connector.source` a live key holds as its own source or claims, and the plugin is not installed or its installed version has no connector, then the server MUST answer `409 connector_source_held` with `details.source` and `details.key_id` naming the oldest such key.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 409 connector_source_held a source a live key holds, naming the key, and installs once the key is revoked`.

### `plugins/connector-source-same`

If `POST /plugins` sends a later version of an installed plugin with a connector whose `connector.source` differs from the installed version's, or that has no `connector`, then the server MUST answer `409 plugin_narrows` with `details.changes` holding an entry whose `path` is `connector.source` or `connector`, and write nothing.

**Reason:** the source holds the connector's state, items and key, so a newer version keeps it, as it keeps every published type.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 409 plugin_narrows a newer version that changes the connector's source or drops the connector, and takes one that keeps it`.

### `plugins/connector-update-keeps`

When `POST /plugins` updates a plugin whose connector keeps its source, the server MUST keep the connector's host and the key its host minted.

**Tests:** `compliance/connector-hosts.test.ts › keeps a connector's host and key through a newer version of its plugin`.

## Changing a connector's code

A connector's settings, its secrets included, follow a newer version of its plugin (`plugins/settings-update-keeps`), and its host runs the code that version names. So a newer version of a plugin whose installed version has a connector, where the new connector gives another `sign_in` than the version installed, or a `code` that differs in more than its `url`, or gives either one where the version installed gave none or the other way round, asks for a recent sign-in, as the acts of `keys-and-oauth/step-up-recent` do. Installing a plugin that is not installed, a newer version that adds a connector to a plugin installed without one, a newer version that keeps its `sign_in` and every member of its `code` but `url`, removing a plugin and assigning its connector ask for none.

### `plugins/code-step-up-key`

If an API key that holds `schema.write` and `connectors.manage` sends `POST /plugins` with a later version of an installed plugin whose installed version has a connector, and whose `connector.sign_in`, or any member of `connector.code` other than `url`, differs from the version installed, then the server MUST answer `403 app_sign_in_required` with no `WWW-Authenticate` header.

**Reason:** a key has no sign-in to renew (`keys-and-oauth/step-up-key-refused`). A newer version keeps the secrets the owner gave the version installed, so other code would read secrets given to the code installed. A connector host runs only code with the digest the plugin names (`plugins/connector-code-sha256`), so equal digests mean the same code reads them, whatever the address. The refusal holds whether or not a secret is set when the version is sent, so clearing one first changes nothing. A person installs such a version from an app they signed in to, or with the private local command.

**Tests:** `compliance/plugin-code-step-up.test.ts › is refused a newer version that changes its connector's code or sign-in with 403 app_sign_in_required, whether or not a secret is set, and writes nothing`, `› is refused other code for a connector after a version that leaves out its connector, or after its code was taken away`.

### `plugins/code-step-up-challenge`

If an app's access token that holds `schema.write` and `connectors.manage`, and whose browser session began more than 900 seconds before the request or after it, sends `POST /plugins` with a later version of an installed plugin whose installed version has a connector, and whose `connector.sign_in`, or any member of `connector.code` other than `url`, differs from the version installed, then the server MUST answer `401 insufficient_user_authentication` with `details.max_age` set to `900`.

**Reason:** the app sends the person to sign in again and installs the version with the new token, as for the acts of `keys-and-oauth/step-up-challenge`, and the answer carries the header of `keys-and-oauth/step-up-challenge-header`.

**Tests:** `compliance/plugin-code-step-up.test.ts › takes a newer version that changes its connector's code when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, writing nothing`.

### `plugins/code-step-up-unchanged`

When the server refuses a request under `plugins/code-step-up-key` or `plugins/code-step-up-challenge`, the server MUST write nothing, so that the plugin answers the version installed and its `connector`, and each of its connector's settings keeps the value set for it.

**Tests:** `compliance/plugin-code-step-up.test.ts › is refused a newer version that changes its connector's code or sign-in with 403 app_sign_in_required, whether or not a secret is set, and writes nothing`, `compliance/plugin-code-step-up.test.ts › takes a newer version that changes its connector's code when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, writing nothing`.

### `plugins/code-step-up-recent`

When an app's access token that holds `schema.write` and `connectors.manage`, and whose browser session began at most 900 seconds before the request, sends `POST /plugins` with a later version of an installed plugin whose installed version has a connector, and whose `connector.code` or `connector.sign_in` differs from the version installed, the server MUST take the version as `plugins/connector-code-update` says.

**Tests:** `compliance/plugin-code-step-up.test.ts › takes a newer version that changes its connector's code when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, writing nothing`.

### `plugins/code-step-up-socket`

When the private local command sends `POST /plugins` with a later version of an installed plugin whose installed version has a connector, and whose `connector.code` or `connector.sign_in` differs from the version installed, the server MUST take the version without asking for any sign-in.

**Tests:** `compliance/plugin-code-step-up.test.ts › takes a newer version that changes its connector's code or sign-in with no sign-in`.

### `plugins/code-step-up-not-asked`

When a caller holding `schema.write` and `connectors.manage` sends `POST /plugins` with a plugin with a connector that is not installed, with a later version that adds a connector to a plugin installed without one, or with a later version of an installed plugin whose `connector.sign_in`, and every member of `connector.code` other than `url`, equal those of the version installed, the server MUST NOT ask for a recent sign-in for it.

**Reason:** a plugin that is not installed, or installed without a connector, holds no value for any setting (`plugins/settings-removed`), so its code reaches only what the owner sets once it is installed, and a newer version that keeps its sign-in and its code's digest runs the code the owner already gave its settings to, at whatever address (`plugins/connector-code-sha256`).

**Tests:** `compliance/plugin-code-step-up.test.ts › installs a plugin with a connector, takes a newer version that keeps its connector's code and sign-in, and takes a version that adds a connector, with no sign-in asked`, `› takes a newer version that gives its connector's code a new address and keeps its digest, with no sign-in asked, and keeps each setting and secret`.

## A newer version

### `plugins/update-same-version`

When `POST /plugins` sends a bundle of the version of the plugin installed whose SHA-256 equals the installed `fingerprint`, the server MUST answer `200` with the installed plugin and `outcome` `unchanged`, and write nothing.

**Tests:** `compliance/plugins.test.ts › answers 200 unchanged to the same version again, and 409 plugin_version_older to an older one`.

### `plugins/update-same-version-changed`

If `POST /plugins` sends a bundle of the version of the plugin installed whose SHA-256 differs from the installed `fingerprint`, then the server MUST answer `409 plugin_version_installed` with `details.installed` the version, `details.fingerprint` the installed digest and `details.sent` the bundle's, and write nothing.

**Reason:** a version names one set of bytes, so an edit installs only as a later version; answering `unchanged` would drop the edit without a word. The check holds for every client and every version, `0.0.0` included.

**Tests:** `compliance/plugins.test.ts › refuses 409 plugin_version_installed a bundle of the installed version with other contents, and writes nothing`.

### `plugins/update-older`

If `POST /plugins` sends a bundle of an earlier version than the plugin installed, then the server MUST answer `409 plugin_version_older` with `details.installed` and `details.version`.

**Tests:** `compliance/plugins.test.ts › answers 200 unchanged to the same version again, and 409 plugin_version_older to an older one`.

### `plugins/update-only-adds`

If `POST /plugins` sends a later version of an installed plugin that, compared with the bundle of the version installed or with the type as stored, would remove a field other than one `plugins/update-drops-reserved-name` names, a list member, a status word, an enum value, a table or a column, move a status word to another group, change a field's, member's or column's kind, lower a limit or raise a minimum anywhere, take fewer types at an item field or column, make a field, member or column required or add one as required, change a type's parent, or leave out a type the version installed published, then the server MUST answer `409 plugin_narrows` with `details.changes` naming each `type` and `path`, and write nothing.

**Reason:** an app or another plugin builds on a published type, so a newer version only adds. A field is required when the type's `required` list names it or the field sets `required`, so moving the requirement between the two narrows nothing. The version installed is what was published, so a type it held stays refused to drop even after the owner deletes it. The owner can still change a type with `PUT /types/{id}`, and installing protects that change too by comparing with the type as stored.

**Tests:** `compliance/plugins.test.ts › refuses 409 plugin_narrows a version that drops a field or a type, naming each, and keeps the type as installed`, `› refuses 409 plugin_narrows a version that adds a required field, makes a list member required, lowers a table column's limit or moves a status word to another group`, `› refuses 409 plugin_narrows a version that drops a type the owner already deleted, naming it`, `› takes a version that moves a requirement from the type's required list to the field`.

### `plugins/update-drops-reserved-name`

When `POST /plugins` sends a later version of an installed plugin that leaves out a type's field whose name `types/field-shadows-item` lists, the server MUST NOT name that field in `details.changes` of a `409 plugin_narrows`.

**Reason:** a new install refuses such a name, so the maker of a plugin that used it before a release reserved it has to drop it for one version to install everywhere. The items keep the value (`types/field-removed`).

**Tests:** `compliance/restore-definitions.test.ts › takes a plugin's newer version that drops a field of a reserved name, and refuses one that drops another field`.

### `plugins/update-adds`

When `POST /plugins` sends a later version of an installed plugin that only adds optional fields, list members, columns, status words or enum values to its types, widens a limit, or adds types, the server MUST answer `200` with `outcome` `updated` and replace each type with the bundle's, except the windows that `plugins/update-owner-windows` keeps.

**Reason:** a status word or an enum value is a schema change beyond `types/evolve-free`, and installing already holds `schema.write`, the owner's permission for it.

**Tests:** `compliance/plugins.test.ts › takes a version that adds a field and an enum value, and reads the new version on its types`, `› takes a version that adds a field, a status word, an enum value and an optional list member`.

### `plugins/update-keeps-less`

If `POST /plugins` sends a later version of an installed plugin whose `version_policy` or `retention_policy` on a type, beside the windows the server keeps as the type holds them (`plugins/update-owner-windows`, `plugins/update-owner-windows-order`, `plugins/install-again-windows`), would make that type or a type below it keep fewer versions of an item, or keep an item in the feed for less time, than it does as stored, then the server MUST answer `409 plugin_narrows` with `details.changes` naming the `type` whose member the version changes, the `path` of the member, such as `version_policy.max_versions`, and in `message` the type below where only that one would keep less, and write nothing.

**Reason:** the `version-thinning` job removes for good what a shorter window no longer keeps. What each type keeps is compared as the jobs read it, through its parents and the instance's settings, and not by the numbers: a `feed_days` of `null` and a `weekly_snapshot_days` of 0 keep the most, so a member the version leaves out or names for the first time is refused only where the type then keeps less. The windows and `max_versions` are compared each on its own, so a longer window under the same `max_versions` can fill it with newer versions and push out older ones.

**Tests:** `compliance/plugin-windows.test.ts › refuses 409 plugin_narrows a version whose windows would keep less than the type's do, naming each member on the type that changes it, and writes nothing`, `› takes a version that shortens a window the owner set, and refuses it where they did not`, `› refuses a version that makes the owner's own type below keep less, naming that type in the message where only it would`, `› takes a version whose windows keep as much or more, by what they keep and not by their numbers`.

### `plugins/update-owner-windows`

When `POST /plugins` updates a type on which a member of `version_policy` or `retention_policy` differs from the bundle of the version installed, one added or removed included, the server MUST keep that member as the type holds it.

**Reason:** the difference is taken as the owner's own choice of what to keep, longer or shorter. A window kept by `plugins/install-again-windows` or `plugins/update-owner-windows-order` differs too, so it also stays through later versions until the owner changes it. A member that equals the installed version's is not told apart from one the owner never changed, so it takes the newer version's value, which keeps as much or more (`plugins/update-keeps-less`).

**Tests:** `compliance/plugin-windows.test.ts › keeps each window the owner changed or added through newer versions, with the versions and feed items it keeps`, `› takes a version that shortens a window the owner set, and refuses it where they did not`, `› gives a window the owner did not change the newer version's beside one they removed`.

### `plugins/update-owner-windows-order`

If a member of `version_policy` that `plugins/update-owner-windows` keeps and a member of the newer version's would together break `types/version-policy-order`, then the server MUST keep the type's whole `version_policy` as the type holds it.

**Tests:** `compliance/plugin-windows.test.ts › keeps the owner's whole version_policy where the newer version's windows and the owner's would end out of order`.

### `plugins/install-again-windows`

When `POST /plugins` replaces a type that was not installed by the version of the plugin installed, such as one a removed plugin left, the server MUST keep the type's `version_policy` and `retention_policy` as the type holds them.

**Reason:** with no bundle of the version that installed the type, the server cannot tell which windows the owner chose.

**Tests:** `compliance/plugin-windows.test.ts › keeps every window of the types it finds when a removed plugin is installed again`.

### `plugins/update-child-clash`

If a later version of an installed plugin would give a type a field or a status word that a type below it, outside the bundle, declares in another shape (`types/child-shape`, `types/status-word-redeclared`), and that type below did not already conflict so, then the server MUST answer `409 plugin_child_conflict` with a message naming each such type and `details.conflicts` holding, for each field, its `type`, `field`, `attribute`, `inherited_from` naming the type above that declares the field or the status word, `inherited` and `declared`, and write nothing.

**Reason:** an owner extends a plugin's type with a child of their own, and an update must not leave that child in conflict. The entry has the shape of `types/conflict-listed` with the child named, so the owner changes or removes the field on the child and installs again.

**Tests:** `compliance/plugins.test.ts › refuses 409 plugin_child_conflict a version that gives a field an owner's child declares in another shape, naming the child`, `› names the type that declared a status word when a newer version adds it to a type two generations above an owner's type that declares it`.

## Reading and removing

### `plugins/list`

When a caller sends `GET /plugins`, the server MUST answer `200` with `data` holding each installed plugin by name, as `plugins/install-created` gives it without `outcome`, and `next_cursor` `null`.

**Tests:** `compliance/plugins.test.ts › lists and reads installed plugins, and answers 404 plugin_not_found for one not installed`.

### `plugins/get`

When a caller sends `GET /plugins/{name}` for an installed plugin, the server MUST answer `200` with the plugin as `plugins/list` gives it.

**Tests:** `compliance/plugins.test.ts › lists and reads installed plugins, and answers 404 plugin_not_found for one not installed`.

### `plugins/not-found`

If a caller sends `GET /plugins/{name}` or `DELETE /plugins/{name}` for a name no installed plugin has, then the server MUST answer `404 plugin_not_found`.

**Tests:** `compliance/plugins.test.ts › lists and reads installed plugins, and answers 404 plugin_not_found for one not installed`, `› removes a plugin's record and keeps its types, which keep their provenance, saying what it removed and kept`.

### `plugins/remove-keeps-types`

When a caller holding `schema.write` sends `DELETE /plugins/{name}`, the server MUST remove the plugin's install record, keep every type and edge type it installed with their items, edges and provenance, and answer `200` with `removed` naming its `name` and `version` and `kept` listing the `types` from the plugin and the `edge_types` any of its installed versions brought that the instance holds.

**Reason:** removing a plugin never deletes a type. The owner deletes one with `DELETE /types/{id}`, refused while items or a child type hold it, as for any type, so an edge type or type the owner already deleted is not listed.

**Tests:** `compliance/plugins.test.ts › removes a plugin's record and keeps its types, which keep their provenance, saying what it removed and kept`, `› reports as kept only the edge types the instance still holds`, `› keeps reporting an edge type a newer version omits, through an export, a restore and the removal`.

### `plugins/remove-permission`

If a caller without `schema.write` sends `DELETE /plugins/{name}`, then the server MUST answer `403 forbidden` with `details.required_scope` `schema.write` and keep the plugin.

**Tests:** `compliance/plugins.test.ts › removes a plugin's record and keeps its types, which keep their provenance, saying what it removed and kept`.

### `plugins/remove-connector-permission`

If a caller without `connectors.manage` sends `DELETE /plugins/{name}` for a plugin with a connector, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage` and keep the plugin.

**Reason:** removing the plugin stops its connector, which `connectors.manage` administers. A caller with `schema.write` alone removes a plugin with no connector.

**Tests:** `compliance/plugin-connectors.test.ts › refuses 403 removing a plugin with a connector to a key without connectors.manage, and keeps it`.

### `plugins/remove-connector-key`

When the server removes a plugin with a connector, the server MUST revoke the key its connector host minted for the connector in the same write.

**Tests:** `compliance/plugin-connectors.test.ts › removes a plugin's connector: revokes its key, removes its registration and record, keeps its types, items, state and agreements, and says which`.

### `plugins/remove-connector-registration`

When the server removes a plugin with a connector, the server MUST delete in the same write the registration of the connector's source, as `DELETE /connectors/{id}` deletes one, with its runs, its hold and its inbound endpoints.

**Tests:** `compliance/plugin-connectors.test.ts › removes a plugin's connector: revokes its key, removes its registration and record, keeps its types, items, state and agreements, and says which`, `compliance/connector-successor.test.ts › keeps one registration as its connector moves to another host and its host is removed, and starts another once the plugin is installed again`.

### `plugins/remove-connector-keeps`

When the server removes a plugin with a connector, the server MUST keep the state document, the agreements and the purged links of the connector's source and the items written under it.

**Reason:** they belong to the source, as `connectors/delete-keeps-state` keeps them, so the plugin installed again takes them up. An owner who is done with them clears them (`connectors/kept-clear`).

**Tests:** `compliance/connector-purged-links.test.ts › keeps purged links through the plugin's removal for the source's next key, adds none while it is removed, and removes them with the source's state`, `compliance/plugin-connectors.test.ts › removes a plugin's connector: revokes its key, removes its registration and record, keeps its types, items, state and agreements, and says which`.

### `plugins/remove-connector-answer`

When the server removes a plugin with a connector, the server MUST answer `removed.connector` with its `source`, the `key_id` of the key it revoked or `null`, and `registrations` listing the `id` of each registration it deleted, and `kept.connector` with its `source`, `state` saying whether the source keeps a state document, `agreements` counting its agreements and `purged_links` counting its purged links.

**Reason:** an app's removal sheet shows what goes and what stays, and `kept.connector.source` is the source `DELETE /connectors/kept/{source}` takes.

**Tests:** `compliance/connector-purged-links.test.ts › keeps purged links through the plugin's removal for the source's next key, adds none while it is removed, and removes them with the source's state`, `compliance/plugin-connectors.test.ts › removes a plugin's connector: revokes its key, removes its registration and record, keeps its types, items, state and agreements, and says which`.

### `plugins/remove-no-connector`

When the server removes a plugin with no connector, the server MUST answer `removed.connector` and `kept.connector` as `null`.

**Tests:** `compliance/plugins.test.ts › removes a plugin's record and keeps its types, which keep their provenance, saying what it removed and kept`.

## Archive

### `plugins/restore-connector`

When `POST /restore` restores a plugin with a connector that the instance does not hold, the server MUST record its connector with no host and no key.

**Reason:** a host, its link and every key it holds belong to the machine and the instance they were made on, so none travels in an archive.

**Tests:** `compliance/plugin-connectors.test.ts › restores a plugin with a connector with its record and no host or key`.

### `plugins/restore-default-enabled`

When `POST /restore` restores a plugin whose connector names a `default_mapping` that holds `enabled` and no member that `plugins/connector-default-mapping` refuses a default to hold, the server MUST restore the plugin and answer that kind's `enabled` as the default gives it, as `plugins/mapping-default-enabled` does.

**Tests:** `compliance/connector-mapping-choices.test.ts › accepts a restore of a plugin whose default_mapping holds enabled, and answers that kind off on the instance it lands on`.

### `plugins/restore-connector-held`

If `POST /restore` would restore a plugin with a connector whose source another installed plugin's connector or a live key on the instance holds, then the server MUST answer `409 connector_source_held` with `details.source` and restore nothing.

**Tests:** `compliance/plugin-connectors.test.ts › restores a plugin with a connector with its record and no host or key`.

### `plugins/restore-connector-permission`

If an app's access token that `keys-and-oauth/step-up-recent` admits to `POST /restore` or `POST /backups/{instance_id}/{name}/restore`, and that does not hold `connectors.manage`, sends that restore for an archive that would keep the install record of a plugin with a connector the instance has no record of, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage` and `details.plugins` naming each such plugin.

**Reason:** installing a plugin with a connector needs `connectors.manage` (`plugins/install-connector-permission`), and a restore is not a way around it.

**Tests:** `compliance/connector-settings.test.ts › refuses an app without connectors.manage an archive that would restore a plugin with a connector, writing nothing, which an app holding it restores`.

### `plugins/restore-connector-permission-unwritten`

When the server refuses a restore under `plugins/restore-connector-permission` or `archive/restore-connector-settings-permission`, the server MUST write none of the archive's items, files, plugins and settings.

**Tests:** `compliance/connector-settings.test.ts › refuses an app without connectors.manage an archive that would restore a plugin with a connector, writing nothing, which an app holding it restores`, `› refuses an app without connectors.manage an archive that would store a connector's settings and a secret to set again, writing nothing, which an app holding it restores`.

## Connector hosts

A connector host is one machine that runs connectors. The owner makes a host and links it once with a one-time link; the host then holds a key of its own and mints a key for each connector assigned to it. Every door in this section but `POST /connector-hosts/redeem` and the operations under `/connector-hosts/self` needs `connectors.manage`.

The doors judge in this order and answer the first refusal. `POST /connector-hosts`: the caller's permission, the body, then the caller's sign-in. `POST /connector-hosts/{id}/link`: the caller's permission, the host, then the caller's sign-in. `GET /connector-hosts/{id}` and `DELETE /connector-hosts/{id}`: the caller's permission, then the host. `PUT /plugins/{name}/connector`: the caller's permission, the body, the plugin, its connector, then the host. `PUT /plugins/{name}/connector/interval`: the caller's permission, the body, the plugin, then its connector. `POST /connector-hosts/redeem`: the rate limit, the instance `X-Marfa-Instance-Id` names, the body, then the code. `GET /connector-hosts/self`: the credential. `POST /connector-hosts/self/connectors/{plugin}/key`: the credential, then the plugin. `PUT /connector-hosts/self/connectors/{plugin}/sandbox`: the credential, the body, then the assignment and its current key.

### `plugins/host-create`

When the server makes a host for `POST /connector-hosts` with a `name`, the server MUST answer `201` with `host`, holding the host as `plugins/host-read` gives it, and the one-time link as `link`, `code` and `expires_at`.

**Tests:** `compliance/connector-hosts.test.ts › makes a host and a one-time link that answers the code once, in the link's fragment, for 15 minutes`.

### `plugins/host-name`

If `POST /connector-hosts` names no `name`, or a `name` that is not text of 1 to 100 characters once trimmed, then the server MUST answer `400 validation_error` with `details.errors` naming `/name`.

**Tests:** `compliance/connector-hosts.test.ts › makes a host and a one-time link that answers the code once, in the link's fragment, for 15 minutes`.

### `plugins/host-permission`

If a caller without `connectors.manage` sends `POST /connector-hosts`, `GET /connector-hosts`, `GET /connector-hosts/{id}`, `POST /connector-hosts/{id}/link`, `DELETE /connector-hosts/{id}` or `PUT /plugins/{name}/connector`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage` and change nothing.

**Tests:** `compliance/connector-hosts.test.ts › refuses 403 every host door to a key without connectors.manage`.

### `plugins/host-not-found`

If a caller sends `GET /connector-hosts/{id}`, `POST /connector-hosts/{id}/link` or `DELETE /connector-hosts/{id}` for an id no connector host has, or `PUT /plugins/{name}/connector` naming such an id as `host`, then the server MUST answer `404 connector_host_not_found`.

**Tests:** `compliance/connector-hosts.test.ts › lists and reads hosts with their connectors, and answers 404 connector_host_not_found for one that does not exist`, `› refuses 404 assigning a plugin with no connector or a host that does not exist`.

### `plugins/host-read`

When a caller holding `connectors.manage` sends `GET /connector-hosts/{id}`, the server MUST answer `200` with the host's `id`, `name`, `created_at`, `updated_at`, `last_seen_at`, `linked` saying whether it holds a live key, `link_expires_at` naming when its unredeemed link ends or `null`, and `connectors` listing each assigned plugin's `plugin`, `version` and `key_minted`.

**Tests:** `compliance/connector-hosts.test.ts › lists and reads hosts with their connectors, and answers 404 connector_host_not_found for one that does not exist`.

### `plugins/host-list`

When a caller holding `connectors.manage` sends `GET /connector-hosts`, the server MUST answer `200` with `data` holding every host as `plugins/host-read` gives it, oldest first, and `next_cursor` `null`.

**Tests:** `compliance/connector-hosts.test.ts › lists and reads hosts with their connectors, and answers 404 connector_host_not_found for one that does not exist`.

### `plugins/host-last-seen`

When a host's key sends `GET /connector-hosts/self`, the server MUST record the time as the host's `last_seen_at`.

**Tests:** `compliance/connector-hosts.test.ts › answers a host only the connectors assigned to it, and records when it was last seen`.

## One-time links

### `plugins/link-form`

When the server answers a one-time link, the server MUST answer `link` as the origin of the instance's sign-in address followed by `/connect#` and the `code`.

**Reason:** a fragment reaches no server, so the code is in no access log of a proxy the link passes. The host program reads the instance and the code from the link, or the CLI builds it from the `code`.

**Tests:** `compliance/connector-hosts.test.ts › makes a host and a one-time link that answers the code once, in the link's fragment, for 15 minutes`.

### `plugins/link-life`

When the server makes a one-time link, the server MUST answer `expires_at` 15 minutes after it made the link.

**Tests:** `compliance/connector-hosts.test.ts › makes a host and a one-time link that answers the code once, in the link's fragment, for 15 minutes`.

### `plugins/link-answered-once`

The server MUST NOT answer a one-time link's `code` again in any answer after the one that made the link.

**Reason:** the server keeps only a digest of the code.

**Tests:** `compliance/connector-hosts.test.ts › makes a host and a one-time link that answers the code once, in the link's fragment, for 15 minutes`.

### `plugins/link-fresh`

When the server makes a fresh link for `POST /connector-hosts/{id}/link`, the server MUST answer `200` with `host` and a new one-time link as `link`, `code` and `expires_at`.

**Reason:** a fresh link moves a host to a new machine.

**Tests:** `compliance/connector-hosts.test.ts › revokes the host's old key when a fresh link is redeemed`.

### `plugins/link-replaces`

When the server makes a one-time link for a host, the server MUST end the host's unredeemed link, so that its code redeems nothing.

**Tests:** `compliance/connector-hosts.test.ts › answers 404 connector_link_not_found to an expired code, a code whose host was removed, a replaced code and a made-up one, and mints nothing`.

### `plugins/redeem`

When a request with no credential sends `POST /connector-hosts/redeem` with the `code` of a one-time link that has not ended, the server MUST answer `201` with `host` holding the host's `id` and `name`, the host's new key as `key` and its id as `key_id`.

**Tests:** `compliance/connector-hosts.test.ts › redeems a link once, minting a key that holds connectors.host alone, and answers 404 connector_link_not_found to a second use and nothing else minted`.

### `plugins/redeem-once`

If `POST /connector-hosts/redeem` sends the code of a link already redeemed, then the server MUST answer `404 connector_link_not_found`.

**Tests:** `compliance/connector-hosts.test.ts › redeems a link once, minting a key that holds connectors.host alone, and answers 404 connector_link_not_found to a second use and nothing else minted`.

### `plugins/redeem-refused`

If `POST /connector-hosts/redeem` sends a code past its `expires_at`, the code of a link whose host was removed or that a fresh link replaced, or a code the server never made, then the server MUST answer `404 connector_link_not_found`.

**Reason:** one answer for every code that does not redeem, so a guess learns nothing of the codes the server made.

**Tests:** `compliance/connector-hosts.test.ts › answers 404 connector_link_not_found to an expired code, a code whose host was removed, a replaced code and a made-up one, and mints nothing`.

### `plugins/redeem-refused-nothing`

If the server refuses `POST /connector-hosts/redeem`, then the server MUST mint no key and leave every host as it was.

**Tests:** `compliance/connector-hosts.test.ts › redeems a link once, minting a key that holds connectors.host alone, and answers 404 connector_link_not_found to a second use and nothing else minted`, `› answers 404 connector_link_not_found to an expired code, a code whose host was removed, a replaced code and a made-up one, and mints nothing`.

### `plugins/redeem-body`

If `POST /connector-hosts/redeem` names no `code`, or a `code` that is not text, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-hosts.test.ts › answers 404 connector_link_not_found to an expired code, a code whose host was removed, a replaced code and a made-up one, and mints nothing`.

### `plugins/redeem-replaces-key`

When `POST /connector-hosts/redeem` redeems a link for a host that holds a live key, the server MUST revoke that key in the same write.

**Tests:** `compliance/connector-hosts.test.ts › revokes the host's old key when a fresh link is redeemed`.

### `plugins/redeem-ends-connector-keys`

When `POST /connector-hosts/redeem` redeems a link for a host that holds a live key, the server MUST revoke in the same write every live key that host minted for a connector.

**Reason:** a fresh link replaces that machine's key (`plugins/redeem-replaces-key`), so the connector keys minted under it stop with it.

**Tests:** `compliance/connector-hosts.test.ts › revokes the connector keys minted under a host's old key when a fresh link is redeemed`.

### `plugins/redeem-rate`

Where the limiter is on, when the requests to `POST /connector-hosts/redeem` from one address pass 10 within 15 minutes, the server MUST answer each further request in that window `429 rate_limited`.

**Reason:** the door takes no credential, so it is held to the caller's address as the device grant's code lookup is.

**Tests:** `compliance/connector-hosts.test.ts › refuses 429 rate_limited redemptions from one address past ten in fifteen minutes`.

## Adding or relinking a host

A host's key mints the key of every connector assigned to that host, and that key reads the connector's secrets. Making a host and making a fresh link for one each hand a machine a host's key, so each asks for a recent sign-in as the acts of `keys-and-oauth/step-up-recent` do. Assigning a connector to a host, or to none, asks for none.

### `plugins/host-step-up-key`

If an API key that holds `connectors.manage` sends `POST /connector-hosts` with a valid `name`, or `POST /connector-hosts/{id}/link` for a host that exists, then the server MUST answer `403 app_sign_in_required` with no `WWW-Authenticate` header.

**Reason:** a key has no sign-in to renew (`keys-and-oauth/step-up-key-refused`). A person adds or relinks a host from an app they signed in to, or with the private local command.

**Tests:** `compliance/connector-host-step-up.test.ts › is refused making a host or a fresh link with 403 app_sign_in_required, and makes neither, so it never holds a host's key`.

### `plugins/host-step-up-challenge`

If an app's access token that holds `connectors.manage`, and whose browser session began more than 900 seconds before the request or after it, sends `POST /connector-hosts` with a valid `name`, or `POST /connector-hosts/{id}/link` for a host that exists, then the server MUST answer `401 insufficient_user_authentication` with `details.max_age` set to `900`.

**Reason:** the app sends the person to sign in again and retries with the new token, as for the acts of `keys-and-oauth/step-up-challenge`, and the answer carries the header of `keys-and-oauth/step-up-challenge-header`.

**Tests:** `compliance/connector-host-step-up.test.ts › makes a host and a fresh link when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, making neither`.

### `plugins/host-step-up-unchanged`

When the server refuses a request under `plugins/host-step-up-key` or `plugins/host-step-up-challenge`, the server MUST make no host and no link, and leave the host's key and unredeemed link as they were.

**Tests:** `compliance/connector-host-step-up.test.ts › is refused making a host or a fresh link with 403 app_sign_in_required, and makes neither, so it never holds a host's key`, `compliance/connector-host-step-up.test.ts › makes a host and a fresh link when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, making neither`.

### `plugins/host-step-up-recent`

When an app's access token that holds `connectors.manage`, and whose browser session began at most 900 seconds before the request, sends `POST /connector-hosts` with a valid `name`, or `POST /connector-hosts/{id}/link` for a host that exists, the server MUST make the host or the link.

**Tests:** `compliance/connector-host-step-up.test.ts › makes a host and a fresh link when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, making neither`.

### `plugins/host-step-up-socket`

When the private local command sends `POST /connector-hosts` with a valid `name`, or `POST /connector-hosts/{id}/link` for a host that exists, the server MUST make the host or the link without asking for any sign-in.

**Tests:** `compliance/connector-host-step-up.test.ts › makes a host and a fresh link with no sign-in`.

## A host's key

### `plugins/host-key-holds`

When `POST /connector-hosts/redeem` mints a host's key, the server MUST give it the permission `connectors.host` alone, no entry in any map, no claimed source, and as its own source `connector-host:` followed by the host's `id`.

**Reason:** the key reaches only its own host's doors, and the source names the host where a key is listed.

**Tests:** `compliance/connector-hosts.test.ts › redeems a link once, minting a key that holds connectors.host alone, and answers 404 connector_link_not_found to a second use and nothing else minted`.

### `plugins/host-key-only-own-doors`

If a host's key sends a request to an operation other than `GET /connector-hosts/self`, `POST /connector-hosts/self/connectors/{plugin}/key` or `PUT /connector-hosts/self/connectors/{plugin}/sandbox`, then the server MUST answer `401 unauthorized`, as to a request with no credential.

**Reason:** a host is a machine the owner may not watch, so its key cannot act as the owner or an app, whatever a door's own rule would allow. Every other door takes it for no credential, as a door group that does not take a credential does.

**Tests:** `compliance/connector-hosts.test.ts › refuses the host's key 401 on every door but its own, and its own doors 403 to every other credential`.

### `plugins/host-doors-host-only`

If a valid credential other than a host's key sends `GET /connector-hosts/self`, `POST /connector-hosts/self/connectors/{plugin}/key` or `PUT /connector-hosts/self/connectors/{plugin}/sandbox`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/connector-hosts.test.ts › refuses the host's key 401 on every door but its own, and its own doors 403 to every other credential`.

### `plugins/host-self`

When a host's key sends `GET /connector-hosts/self`, the server MUST answer `200` with the host's `id` and `name`, and `connectors` listing, for each plugin whose connector is assigned to the host, its `plugin`, `version`, `fingerprint`, its connector section as `connector`, `registration_id` naming the registration the connector's current key holds or `null`, `key_minted`, `key_id` naming its live minted key or `null`, `sandbox_start_sequence` as `plugins/host-sandbox-sequence` gives it, and `paused`, `run_requested_at` and `run_every_minutes` as `plugins/control-read` gives them.

**Reason:** a host skips starting a connector the owner paused, starts one the owner asked to run now, and starts each at the interval in force.

**Tests:** `compliance/connector-hosts.test.ts › answers a host only the connectors assigned to it, and records when it was last seen`, `compliance/connector-control.test.ts › stores a pause, a resume and a run request, answering each on the connector's door and to its host`, `› answers the interval in force, the plugin's default and the owner's choice, and gives the host the interval in force`, `compliance/plugin-connectors.test.ts › answers a connector's code unchanged to its host, and takes a newer version that changes or drops it`.

### `plugins/host-mint`

When a host's key sends `POST /connector-hosts/self/connectors/{plugin}/key` for a plugin whose connector is assigned to the host, the server MUST answer `201` with `plugin`, the new key as `key`, its id as `key_id` and its `source`.

**Tests:** `compliance/connector-hosts.test.ts › mints a connector key with the manifest's source and write on its kinds' types, which registers itself and writes its types`.

### `plugins/host-mint-holds`

When the server mints a connector's key for its host, the server MUST give the key the connector's `source` as its own source, no permission, write in its type map on the type of each of the connector's kinds that the instance holds from that plugin (`plugins/install-provenance`), write in its edge map on each edge type the connector's `edge_types` names, no other entry in any map, no claimed source, and `default_tier` `feed`.

**Reason:** the key holds what its connector writes, and a connector's own types are the ones its plugin brought. A type of the same ID that the owner registered is the owner's. A key holds the maps it was minted with until its host mints again, through a newer version of the plugin as before one, less a type deleted since (`plugins/connector-key-type-deleted`).

**Tests:** `compliance/connector-hosts.test.ts › mints a connector key with the manifest's source and write on its kinds' types, which registers itself and writes its types`, `› takes a type its plugin brought out of a connector's key when the type is deleted, so neither that key nor the next reaches the owner's type of the same ID`, `› lists a type its plugin brought that a connector's key does not hold, until the owner revokes the key and the host mints another`, `compliance/connector-reach.test.ts › mints a connector key holding write on the edge types its connector names, own and shipped, which writes both from its own item and no other`.

### `plugins/connector-key-type-deleted`

When the server deletes a type that a plugin brought, the server MUST remove in the same write that type's entry from the type map of the plugin's connector key.

**Reason:** a type of the same ID that the owner registers afterwards is the owner's, and the key reaches it no more than a key minted then would (`plugins/host-mint-holds`).

**Tests:** `compliance/connector-hosts.test.ts › takes a type its plugin brought out of a connector's key when the type is deleted, so neither that key nor the next reaches the owner's type of the same ID`.

### `plugins/host-mint-revokes`

When the server mints a connector's key for its host, the server MUST revoke in the same write the key it minted for that connector before.

**Reason:** the source is unique among live keys, and the new key takes the source's registration over as `connectors/register-takes-over` says.

**Tests:** `compliance/connector-hosts.test.ts › revokes the connector key a host minted when it mints again, and when the connector moves to another host or is unassigned`.

### `plugins/host-mint-unassigned`

If a host's key sends `POST /connector-hosts/self/connectors/{plugin}/key` for a plugin that is not installed or whose connector is not assigned to the host, then the server MUST answer `404 plugin_not_found` and mint nothing.

**Tests:** `compliance/connector-hosts.test.ts › answers 404 plugin_not_found to a host minting for a plugin not assigned to it`.

## The sandbox used for a connector

### `plugins/host-sandbox-report`

When the assigned host's key sends `PUT /connector-hosts/self/connectors/{plugin}/sandbox` with the live connector key's `key_id`, a `mode` of `on` or `off` and a valid `start_sequence` higher than `sandbox_start_sequence`, the server MUST record that sequence and mode and answer `200` with the mode and its `warning` as `plugins/host-sandbox-warning` gives it, including before the connector registers.

**Tests:** `compliance/connector-sandbox.test.ts › shows the current host report before registration and on registration reads, replacing the warning after a sandboxed start`.

### `plugins/host-sandbox-warning`

When the server answers a host's sandbox report, the server MUST give `warning` as `null` for `on` or `"At its last reported start, this connector ran without the operating-system sandbox. The host's usual limits still applied."` for `off`.

**Tests:** `compliance/connector-sandbox.test.ts › shows the current host report before registration and on registration reads, replacing the warning after a sandboxed start`.

### `plugins/host-sandbox-current`

When the server answers a plugin's connector controls or a connector registration, the server MUST give `host_sandbox` as the report with the highest accepted start sequence for that installation, its assigned host and its current connector key, or `null` if it has no report from the host's current live credential for that live key.

**Tests:** `compliance/connector-sandbox.test.ts › shows the current host report before registration and on registration reads, replacing the warning after a sandboxed start`, `› accepts reports only from the current host for its live connector key and forgets status on reassignment, remint and reinstall`.

### `plugins/host-sandbox-bad-report`

If the sandbox report body does not contain exactly a nonempty text `key_id`, a `mode` of `on` or `off` and an integer `start_sequence` from 1 through 9007199254740991, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-sandbox.test.ts › accepts reports only from the current host for its live connector key and forgets status on reassignment, remint and reinstall`.

### `plugins/host-sandbox-unassigned`

If a host reports sandbox status for a plugin that has no connector assigned to that host under the supplied live connector key ID, then the server MUST answer `404 plugin_not_found`.

**Tests:** `compliance/connector-sandbox.test.ts › accepts reports only from the current host for its live connector key and forgets status on reassignment, remint and reinstall`.

### `plugins/host-sandbox-sequence`

When a host reads an assigned connector through `GET /connector-hosts/self`, the server MUST give `sandbox_start_sequence` as the highest start sequence accepted for this installation, host credential and live connector key, or 0 if there is no such report or no live connector key.

**Tests:** `compliance/connector-sandbox.test.ts › orders starts by sequence and audits only changes of mode`, `› accepts reports only from the current host for its live connector key and forgets status on reassignment, remint and reinstall`, `› starts the sequence again when the assigned host redeems a new link`.

### `plugins/host-sandbox-repeat`

When the assigned host repeats the latest accepted `start_sequence` and `mode` for its live connector key, the server MUST return the same `200` report without writing.

**Tests:** `compliance/connector-sandbox.test.ts › orders starts by sequence and audits only changes of mode`.

### `plugins/host-sandbox-conflict`

If the assigned host reports a lower `start_sequence` for its live connector key or repeats its latest accepted sequence with a different mode, then the server MUST answer `409 conflict` and leave the report, sequence and audit history unchanged.

**Tests:** `compliance/connector-sandbox.test.ts › orders starts by sequence and audits only changes of mode`.

### `plugins/host-sandbox-credential`

If a caller reports sandbox status without a valid credential, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/connector-sandbox.test.ts › accepts reports only from the current host for its live connector key and forgets status on reassignment, remint and reinstall`.

### `plugins/host-sandbox-isolated`

When the assigned host reports sandbox status, the server MUST preserve the connector's checkpoint, problems, agreements, hold and runs, including a reset the owner makes alongside the report.

**Tests:** `compliance/connector-sandbox.test.ts › preserves a full checkpoint, its exact integer cursor, agreements, hold and run when the host reports alongside an owner reset`.

### `plugins/host-sandbox-survives-save`

When a connector saves its state or problems, or the owner resets them, the server MUST preserve the current host sandbox report.

**Tests:** `compliance/connector-sandbox.test.ts › preserves a full checkpoint, its exact integer cursor, agreements, hold and run when the host reports alongside an owner reset`.

### `plugins/host-sandbox-audited`

When the server accepts a first sandbox report or a change of mode for the current host credential and connector key, the server MUST record one `connector_host.sandbox` audit entry against the plugin with the host ID and mode.

**Tests:** `compliance/connector-sandbox.test.ts › shows the current host report before registration and on registration reads, replacing the warning after a sandboxed start`.

## Assigning a connector

### `plugins/assign`

When a caller holding `connectors.manage` sends `PUT /plugins/{name}/connector` with `host` naming a connector host's `id`, or `null`, the server MUST assign the plugin's connector to that host, or to none, and answer `200` with `plugin`, `source`, `host` and `key_minted`.

**Tests:** `compliance/connector-hosts.test.ts › answers a host only the connectors assigned to it, and records when it was last seen`.

### `plugins/assign-revokes`

When `PUT /plugins/{name}/connector` moves a connector to another host or to none, the server MUST revoke in the same write the key its former host minted for it.

**Tests:** `compliance/connector-hosts.test.ts › revokes the connector key a host minted when it mints again, and when the connector moves to another host or is unassigned`.

### `plugins/assign-same`

When `PUT /plugins/{name}/connector` names the host the connector is already assigned to, the server MUST keep the key that host minted for it.

**Tests:** `compliance/connector-hosts.test.ts › revokes the connector key a host minted when it mints again, and when the connector moves to another host or is unassigned`.

### `plugins/assign-no-connector`

If a caller sends `PUT /plugins/{name}/connector` for an installed plugin with no connector, then the server MUST answer `404 connector_not_found` with `details.plugin`.

**Tests:** `compliance/connector-hosts.test.ts › refuses 404 assigning a plugin with no connector or a host that does not exist`.

### `plugins/assign-body`

If `PUT /plugins/{name}/connector` names no `host`, or a `host` that is neither text nor `null`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-hosts.test.ts › refuses 404 assigning a plugin with no connector or a host that does not exist`.

## A connector's settings

Each setting a plugin's connector section declares holds the value the owner sets, or its `default` while none is set. A secret setting's value is sealed, never answered to the owner, and read only by the connector's own key (`connectors/settings-read`), except the refresh token and client secret a sign-in holds, which no request reads (`connectors/settings-refresh-token-withheld`, `connectors/settings-client-secret-withheld`).

`GET /plugins/{name}/connector/settings` judges the caller's permission, the plugin, then its connector. `PATCH /plugins/{name}/connector/settings` judges the caller's permission, the body, the plugin, its connector, then each setting the body names.

### `plugins/settings-list`

When a caller holding `connectors.manage` sends `GET /plugins/{name}/connector/settings` for a plugin with a connector, the server MUST answer `200` with `plugin`, `settings` holding an entry for each setting the connector declares, in the order it declares them, with its `name`, `label`, `kind`, `choices`, `secret`, `required`, `multiline`, `default`, `value`, `set` and `unreadable`, and `missing`, where `multiline` is `true` only for a setting that declares it.

**Reason:** an app draws a multi-line field, secure for a secret, such as a private key in PEM form.

**Tests:** `compliance/connector-settings.test.ts › lists each declared setting with its default, sets values of each kind, clears one with null, and names a required setting with no value as missing`, `› answers multiline true for a text setting that declares it and false for every other, on both settings doors, and stores a value with line breaks as written`.

### `plugins/settings-value`

When the server answers a setting of a plugin's connector that is not secret, the server MUST answer `value` as the value set for it, or its `default` while none is set, and `set` saying whether a value is set.

**Tests:** `compliance/connector-settings.test.ts › lists each declared setting with its default, sets values of each kind, clears one with null, and names a required setting with no value as missing`.

### `plugins/settings-secret-listed`

When the server answers a secret setting of a plugin's connector to `GET /plugins/{name}/connector/settings` or `PATCH /plugins/{name}/connector/settings`, the server MUST answer `value` and `default` as `null`, and `set` saying whether a value the server can open is set.

**Tests:** `compliance/connector-settings.test.ts › lists each declared setting with its default, sets values of each kind, clears one with null, and names a required setting with no value as missing`.

### `plugins/settings-missing`

When the server answers the settings of a plugin's connector, the server MUST answer `missing` naming each setting whose `required` is `true` that has no value set it can read and no `default`, in the order the connector declares them.

**Reason:** a connector told a required setting is missing says so to its owner rather than run without it.

**Tests:** `compliance/connector-settings.test.ts › lists each declared setting with its default, sets values of each kind, clears one with null, and names a required setting with no value as missing`.

### `plugins/settings-set`

When a caller holding `connectors.manage` sends `PATCH /plugins/{name}/connector/settings` with an object whose keys name settings the plugin's connector declares, the server MUST store each value the object gives and answer `200` as `plugins/settings-list` says.

**Tests:** `compliance/connector-settings.test.ts › lists each declared setting with its default, sets values of each kind, clears one with null, and names a required setting with no value as missing`.

### `plugins/settings-clear`

When `PATCH /plugins/{name}/connector/settings` gives `null` for a setting, the server MUST remove the value set for it, so that the setting answers `set` `false`, whether or not it is required.

**Tests:** `compliance/connector-settings.test.ts › lists each declared setting with its default, sets values of each kind, clears one with null, and names a required setting with no value as missing`.

### `plugins/settings-unknown`

If `PATCH /plugins/{name}/connector/settings` names a setting the plugin's connector does not declare, then the server MUST answer `400 validation_error` with `details.errors` holding an entry whose `path` is each such name.

**Tests:** `compliance/connector-settings.test.ts › refuses 400 validation_error an unknown setting, a value of another kind, a choice outside its choices and a padded secret, naming each setting and storing nothing`.

### `plugins/settings-kind`

If `PATCH /plugins/{name}/connector/settings` gives a setting a value other than `null` that does not fit its `kind`, being for `text` other than text of 1 to 65536 characters, for `number` other than a number, for `boolean` other than `true` or `false`, and for `choice` other than one of its `choices`, then the server MUST answer `400 validation_error` with `details.errors` holding an entry whose `path` is the setting's name.

**Reason:** a connector keeps a list, such as many feed addresses or repositories, in one text setting.

**Tests:** `compliance/connector-settings.test.ts › refuses 400 validation_error an unknown setting, a value of another kind, a choice outside its choices and a padded secret, naming each setting and storing nothing`, `› takes a text value of 65536 characters, carries it through an export and a restore, and refuses one of 65537`.

### `plugins/settings-secret-padded`

If `PATCH /plugins/{name}/connector/settings` gives a secret setting text with Unicode `White_Space` at either end, then the server MUST answer `400 validation_error` with `details.errors` holding an entry whose `path` is the setting's name.

**Reason:** a secret is used as written, so white space a paste carried would make it fail at the service, far from where it was set.

**Tests:** `compliance/connector-settings.test.ts › refuses 400 validation_error an unknown setting, a value of another kind, a choice outside its choices and a padded secret, naming each setting and storing nothing`.

### `plugins/settings-body`

If `PATCH /plugins/{name}/connector/settings` sends a body that is not a JSON object, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-settings.test.ts › refuses 400 validation_error an unknown setting, a value of another kind, a choice outside its choices and a padded secret, naming each setting and storing nothing`.

### `plugins/settings-refused-nothing`

If the server refuses `PATCH /plugins/{name}/connector/settings`, then the server MUST store none of the values the body gives.

**Tests:** `compliance/connector-settings.test.ts › refuses 400 validation_error an unknown setting, a value of another kind, a choice outside its choices and a padded secret, naming each setting and storing nothing`.

### `plugins/settings-permission`

If a caller without `connectors.manage` sends `GET /plugins/{name}/connector/settings` or `PATCH /plugins/{name}/connector/settings`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`.

**Tests:** `compliance/connector-settings.test.ts › refuses 403 the settings doors to a key without connectors.manage, and 404 a plugin not installed or with no connector`.

### `plugins/settings-no-plugin`

If a caller sends `GET /plugins/{name}/connector/settings` or `PATCH /plugins/{name}/connector/settings` for a plugin that is not installed, then the server MUST answer `404 plugin_not_found`.

**Tests:** `compliance/connector-settings.test.ts › refuses 403 the settings doors to a key without connectors.manage, and 404 a plugin not installed or with no connector`.

### `plugins/settings-no-connector`

If a caller sends `GET /plugins/{name}/connector/settings` or `PATCH /plugins/{name}/connector/settings` for an installed plugin with no connector, then the server MUST answer `404 connector_not_found` with `details.plugin`.

**Tests:** `compliance/connector-settings.test.ts › refuses 403 the settings doors to a key without connectors.manage, and 404 a plugin not installed or with no connector`.

### `plugins/settings-audited`

When the server stores a `PATCH /plugins/{name}/connector/settings` that names a setting, the server MUST record one `connector.settings_change` audit entry against the plugin's name whose `details.settings` names each setting the write set or cleared.

**Tests:** `compliance/connector-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds a connector's secret, where a setting that is no secret is shown`.

### `plugins/settings-update-keeps`

When `POST /plugins` updates a plugin with a connector, the server MUST keep the value set for each setting the newer version declares with the same `kind` and `secret` and, for a `choice`, among its `choices`, unless `plugins/settings-update-drops-grant` or `plugins/settings-update-drops-secret` names it, and remove every other value set.

**Reason:** a value kept under a setting that changed its kind or secrecy would reach the connector as something it no longer is.

**Tests:** `compliance/connector-settings.test.ts › keeps through a newer version each value whose setting keeps its kind and secrecy, and drops the rest`, `› keeps the value of a text setting a newer version changes only in multiline`.

### `plugins/settings-update-drops-grant`

When `POST /plugins` updates a plugin whose earlier version declared `sign_in`, and the newer version declares no `sign_in` or one whose `token_setting` names another setting, the server MUST remove the value set for the earlier version's `token_setting`.

**Reason:** a refresh token the newer version no longer declares as a sign-in's grant would otherwise reach the connector as an ordinary secret setting.

**Tests:** `compliance/connector-access-token.test.ts › drops the grant when a newer version declares no sign-in, so the connector's settings answer it unset and the provider is asked nothing more`, `› drops the grant when a newer version names another secret setting as the token setting, so the old one answers unset and no access token is issued`, `› keeps the grant and the client secret when a newer version keeps the sign-in and the settings it names`.

### `plugins/update-clears-refusal`

When `POST /plugins` updates a plugin whose sign-in the provider refused (`connectors/access-token-refused`), and the newer version declares no `sign_in` or one whose `token_setting` names another setting, the server MUST clear the refusal, so that `GET /attention` no longer lists it and `GET /plugins/{name}/connector/sign-in` answers `refused_reason` and `refused_at` `null` where a `sign_in` is declared.

**Reason:** the refusal is about a grant the update removes (`plugins/settings-update-drops-grant`), and with no `sign_in` left no new sign-in could clear it.

**Tests:** `compliance/connector-access-token.test.ts › clears the provider's refusal when a newer version drops the grant, keeps it while the sign-in stays declared, and marks nothing for a refusal that arrives after the update`.

### `plugins/update-refusal-late`

If the provider refuses a refresh the server sent before an update that `plugins/update-clears-refusal` describes, then the server MUST NOT mark the plugin's sign-in as refused.

**Tests:** `compliance/connector-access-token.test.ts › clears the provider's refusal when a newer version drops the grant, keeps it while the sign-in stays declared, and marks nothing for a refusal that arrives after the update`.

### `plugins/settings-update-drops-secret`

When `POST /plugins` updates a plugin whose earlier version declared `sign_in`, and the newer version declares no `sign_in` or one whose `client_secret_setting` names another setting, the server MUST remove the value set for the earlier version's `client_secret_setting`.

**Reason:** the server keeps a sign-in's client secret from the connector (`connectors/settings-client-secret-withheld`), so a value the owner gave as one never becomes an ordinary secret setting.

**Tests:** `compliance/connector-access-token.test.ts › drops the client secret when a newer version declares no sign-in, so the connector's settings answer it unset, where they withheld it before`, `› drops the client secret when a newer version names another secret setting as the client secret setting, keeps the refresh token, and answers an access token once the owner sets the new one`, `› drops the client secret and the refresh token when a newer version names each one's setting for the other, so both answer unset`, `› keeps the grant and the client secret when a newer version keeps the sign-in and the settings it names`.

### `plugins/settings-removed`

When the server removes a plugin with a connector, the server MUST remove every value set for its connector's settings in the same write, so that the plugin installed again answers each setting `set` `false`.

**Tests:** `compliance/connector-settings.test.ts › removes every setting and secret with the plugin, so the plugin installed again starts with none`.

## A connector's secrets

### `plugins/secret-sealed`

The server MUST NOT write the value of a secret setting of a plugin's connector into its database file other than sealed with the settings key it keeps in `marfa.settings.key` beside the database.

**Tests:** `compliance/connector-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds a connector's secret, where a setting that is no secret is shown`.

### `plugins/secret-bound`

If the value stored for a secret setting of a plugin's connector was sealed for another setting, for another plugin's connector, or for the connector of an earlier install of the plugin, then the server MUST answer the setting with `set` `false` and `unreadable` `true`.

**Reason:** a sealed value is bound to the setting it was set for and to the one install of the connector, so a copy of the database edited by hand cannot move a secret to a connector the owner did not give it to.

**Tests:** `compliance/connector-settings.test.ts › does not open a sealed value copied to another setting's row or to another plugin's connector`.

### `plugins/secret-unreadable`

If the server cannot open the value stored for a secret setting of a plugin's connector with its settings key, then the server MUST answer the setting's entry in `GET /plugins/{name}/connector/settings` with `set` `false` and `unreadable` `true`.

**Reason:** the value came from another machine, or the key was lost, and a secret the server cannot read is never reported as set. The row stays, so a key put back opens it again.

**Tests:** `compliance/connector-settings.test.ts › carries the settings in an archive, names each secret without its value, and after a restore onto another machine lists the secret unreadable, on the attention list and unset to the connector`, `› does not open a sealed value copied to another setting's row or to another plugin's connector`.

### `plugins/attention-secret-to-set`

While a secret setting of a plugin's connector holds a stored value the server cannot open, when `GET /attention` completes its checks, the server MUST include one entry of kind `setting` whose `reference` is the plugin's name, `/`, and the setting's name.

**Tests:** `compliance/connector-settings.test.ts › carries the settings in an archive, names each secret without its value, and after a restore onto another machine lists the secret unreadable, on the attention list and unset to the connector`, `› lists every other entry when the record or settings of one plugin's connector do not read, the unreadable secret of a connector that reads among them`.

### `plugins/attention-connector-unread`

If the server cannot read the record or the declared settings of one plugin's connector when `GET /attention` runs its checks, then the server MUST leave that connector's settings out of the entries and include every other entry its checks find.

**Reason:** one record that a hand edit or a fault left unreadable does not hide what else needs the owner.

**Tests:** `compliance/connector-settings.test.ts › lists every other entry when the record or settings of one plugin's connector do not read, the unreadable secret of a connector that reads among them`, `compliance/connector-attention.test.ts › judges each connector when the times in another's record do not read`.

## A connector's sign-in

A plugin's connector whose section declares `sign_in` is signed in to its provider through the owner's browser. `POST /plugins/{name}/connector/sign-in` answers the provider's authorization address, the provider sends the browser back to `GET /connect/oauth/callback`, and the server exchanges the code at the provider's token address and seals the refresh token into the setting `token_setting` names. The client ID and client secret are the owner's own, held in the settings `client_id_setting` and `client_secret_setting` name. The one provider is `google`, whose authorization address is `https://accounts.google.com/o/oauth2/v2/auth` and whose token address is `https://oauth2.googleapis.com/token`. A sign-in is pending from its start until a callback ends it, a later start replaces it, or ten minutes pass. Each start answers an `id` naming its sign-in, so a caller that waits can tell its own sign-in from a later one. A sign-in that fails records one outcome word saying why, which the owner and an app read in the audit entry and the status; no text the provider wrote is kept or shown.

`POST /plugins/{name}/connector/sign-in` judges the caller's permission, the body, the plugin, its connector, its `sign_in`, then the client settings. `GET /plugins/{name}/connector/sign-in` judges the caller's permission, the plugin, its connector, then its `sign_in`.

### `plugins/sign-in-start`

When a caller holding `connectors.manage` sends `POST /plugins/{name}/connector/sign-in` for a plugin whose connector declares `sign_in` with a `client_id_setting` that names no secret setting, and the settings `client_id_setting` and `client_secret_setting` name hold values the server can read, the server MUST answer `201` with `id`, `url`, and `expires_at` ten minutes after the start.

**Tests:** `compliance/connector-sign-in.test.ts › starts a sign-in answering the provider's address with every parameter, a state and an S256 challenge, ten minutes to finish`.

### `plugins/sign-in-url`

When the server answers `POST /plugins/{name}/connector/sign-in` with `201`, the server MUST answer `url` as the provider's authorization address with the query parameters `client_id` holding the value of the setting `client_id_setting` names, `redirect_uri` holding the origin of the server's sign-in address followed by `/connect/oauth/callback`, `response_type` `code`, `scope` holding the `scopes` of `sign_in` separated by spaces, `state`, `code_challenge`, `code_challenge_method` `S256`, `access_type` `offline` and `prompt` `consent`.

**Reason:** `access_type` `offline` and `prompt` `consent` make Google answer a refresh token at every sign-in, not only the first.

**Tests:** `compliance/connector-sign-in.test.ts › starts a sign-in answering the provider's address with every parameter, a state and an S256 challenge, ten minutes to finish`.

### `plugins/sign-in-google-address`

Where the server was built without test hooks, the server MUST answer the `url` of a sign-in whose `provider` is `google` at `https://accounts.google.com/o/oauth2/v2/auth`.

**Reason:** no setting, request or fault moves a provider's addresses, so the owner's browser and client secret go only to the provider.

**Tests:** `compliance/hook-free-server.test.ts › starts a connector's sign-in at Google's own authorization address, where a hooked server's fault names another`.

### `plugins/sign-in-not-declared`

If a caller sends `POST /plugins/{name}/connector/sign-in` or `GET /plugins/{name}/connector/sign-in` for a plugin whose connector declares no `sign_in`, then the server MUST answer `409 connector_sign_in_not_declared` with `details.plugin`.

**Tests:** `compliance/connector-sign-in.test.ts › refuses 409 a start while the client ID or secret is unset, naming each, and for a connector that declares no sign-in`.

### `plugins/sign-in-client-id-secret`

If a caller holding `connectors.manage` sends `POST /plugins/{name}/connector/sign-in` for a plugin whose connector's `client_id_setting` names a setting whose `secret` is `true`, then the server MUST answer `409 connector_sign_in_not_declared` with `details.plugin`.

**Reason:** an install refuses such a plugin (`plugins/connector-sign-in-client-id`), but a restore keeps one (`archive/restore-plugin-history`). The server runs it and every other plugin, and a sign-in for it waits for a newer version that names another setting.

**Tests:** `compliance/connector-sign-in.test.ts › answers 409 connector_sign_in_not_declared to a start for a plugin a restore brought whose client ID is a secret setting, showing nothing of it, and starts the sign-in of the plugin beside it`.

### `plugins/sign-in-settings-missing`

If a caller sends `POST /plugins/{name}/connector/sign-in` while the setting `client_id_setting` or `client_secret_setting` names holds no value the server can read, then the server MUST answer `409 connector_sign_in_settings_missing` with `details.settings` naming each such setting.

**Tests:** `compliance/connector-sign-in.test.ts › refuses 409 a start while the client ID or secret is unset, naming each, and for a connector that declares no sign-in`.

### `plugins/sign-in-return-to`

If the body of `POST /plugins/{name}/connector/sign-in` gives a `return_to` that is not text of 1 to 2048 characters naming a path, an address on the origin of the server's sign-in address, or a redirect URI as `plugins/sign-in-return-to-app` allows, then the server MUST answer `400 validation_error` with `details.errors` holding an entry whose `path` is `/return_to`.

**Reason:** the callback sends the owner's browser to `return_to` with no credential, so it goes nowhere but the server's own pages and the calling app.

**Tests:** `compliance/connector-sign-in.test.ts › refuses 400 a return_to off the server's own address and a body that is not an object, 403 a key without connectors.manage, and 404 a plugin not installed or with no connector`, `› accepts as return_to a redirect URI the calling app's own OAuth client registered, and refuses another app's, an unregistered one, and one from a caller that is no app`.

### `plugins/sign-in-return-to-app`

When an app's OAuth access token sends `POST /plugins/{name}/connector/sign-in` with a `return_to` equal, character for character, to one of the redirect URIs that app's OAuth client registered, the server MUST accept that `return_to`.

**Reason:** a native app signs in through the system's web authentication sheet, which ends only on the app's own registered address, such as a private-use scheme.

**Tests:** `compliance/connector-sign-in.test.ts › accepts as return_to a redirect URI the calling app's own OAuth client registered, and refuses another app's, an unregistered one, and one from a caller that is no app`.

### `plugins/sign-in-body`

If `POST /plugins/{name}/connector/sign-in` sends a body that is not a JSON object, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-sign-in.test.ts › refuses 400 a return_to off the server's own address and a body that is not an object, 403 a key without connectors.manage, and 404 a plugin not installed or with no connector`.

### `plugins/sign-in-permission`

If a caller without `connectors.manage` sends `POST /plugins/{name}/connector/sign-in` or `GET /plugins/{name}/connector/sign-in`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`.

**Tests:** `compliance/connector-sign-in.test.ts › refuses 400 a return_to off the server's own address and a body that is not an object, 403 a key without connectors.manage, and 404 a plugin not installed or with no connector`.

### `plugins/sign-in-no-plugin`

If a caller sends `POST /plugins/{name}/connector/sign-in` or `GET /plugins/{name}/connector/sign-in` for a plugin that is not installed, then the server MUST answer `404 plugin_not_found`.

**Tests:** `compliance/connector-sign-in.test.ts › refuses 400 a return_to off the server's own address and a body that is not an object, 403 a key without connectors.manage, and 404 a plugin not installed or with no connector`.

### `plugins/sign-in-no-connector`

If a caller sends `POST /plugins/{name}/connector/sign-in` or `GET /plugins/{name}/connector/sign-in` for an installed plugin with no connector, then the server MUST answer `404 connector_not_found` with `details.plugin`.

**Tests:** `compliance/connector-sign-in.test.ts › refuses 400 a return_to off the server's own address and a body that is not an object, 403 a key without connectors.manage, and 404 a plugin not installed or with no connector`.

### `plugins/sign-in-replaces`

When the server answers `POST /plugins/{name}/connector/sign-in` with `201` for a plugin with a pending sign-in, the server MUST end the earlier sign-in, so that a callback with its `state` is answered as `plugins/sign-in-state-unknown` says.

**Tests:** `compliance/connector-sign-in.test.ts › finishes nothing for a wrong, replayed, expired or replaced state, showing each the page that says the sign-in did not finish, storing nothing and asking the provider nothing`.

### `plugins/sign-in-status`

When a caller holding `connectors.manage` sends `GET /plugins/{name}/connector/sign-in` for a plugin whose connector declares `sign_in`, the server MUST answer `200` with `plugin`, `status`, `reason`, and the `id`, `started_at`, `expires_at`, and `ended_at` of the latest sign-in started for the plugin's connector, each `null` when no sign-in was started, `id` as its start answered it, and `refused_reason` and `refused_at` as `connectors/access-token-refused-status` says, each `null` while the provider has refused no sign-in.

**Tests:** `compliance/connector-sign-in.test.ts › answers the latest sign-in's status: none, pending, signed in, failed and expired`, `compliance/connector-access-token.test.ts › marks the sign-in as needing the owner when the provider answers invalid_grant, invalid_client or unauthorized_client, on its status and on the attention list, and asks the provider no more until a new sign-in finishes`.

### `plugins/sign-in-status-words`

When the server answers `GET /plugins/{name}/connector/sign-in`, the server MUST answer `status` as `none` when no sign-in was started for the plugin's connector, `pending` while the latest is pending, `signed_in` once its callback stored the refresh token and the setting `token_setting` names still holds a value the server can read, `expired` once its ten minutes passed with no callback ending it, and `failed` once it ended any other way.

**Reason:** an app or the command line waiting on the owner's browser reads here whether this sign-in finished, which a token already set from an earlier sign-in cannot tell it.

**Tests:** `compliance/connector-sign-in.test.ts › answers the latest sign-in's status: none, pending, signed in, failed and expired`.

### `plugins/sign-in-status-no-grant`

While the latest sign-in for the plugin's connector ended by storing a refresh token and the setting `token_setting` names holds no value the server can read, when the server answers `GET /plugins/{name}/connector/sign-in`, the server MUST answer `status` as `none`.

**Reason:** an owner or an app that reads the status to decide whether to sign in again is told the connector is signed in only while the server can still open the refresh token.

**Tests:** `compliance/connector-access-token.test.ts › answers the sign-in as none once the refresh token is cleared, where it was signed in`, `› answers the sign-in as none once an update names another token setting, where it was signed in`, `› answers the sign-in as none once the server can no longer open the refresh token, where it was signed in and a restart alone kept it`.

### `plugins/sign-in-status-reason`

When the server answers `GET /plugins/{name}/connector/sign-in` with `status` `failed`, the server MUST answer `reason` as the outcome word the sign-in's `connector.sign_in_failed` audit entry records, and as `null` for every other `status`.

**Reason:** the owner and an app tell a wrong client secret from a provider that did not answer without reading the audit log.

**Tests:** `compliance/connector-sign-in.test.ts › answers the latest sign-in's status: none, pending, signed in, failed and expired`, `› records the provider's own word for each of the six token errors of RFC 6749, keeping none of the provider's text`.

### `plugins/sign-in-exchange`

When a browser sends `GET /connect/oauth/callback` with the `state` of a pending sign-in and a `code`, the server MUST send the provider's token address one `POST` with the form fields `grant_type` `authorization_code`, `code`, `redirect_uri` as the start's `url` gave it, `client_id`, `client_secret` and `code_verifier`, whose SHA-256 in unpadded base64url is the start's `code_challenge`.

**Tests:** `compliance/connector-sign-in.test.ts › finishes at the callback: the provider gets the code, the verifier, the client ID and secret, the refresh token is sealed into the token setting, and the browser goes back to return_to with signed_in`.

### `plugins/sign-in-token-stored`

When the provider answers the token request `200` with a JSON object whose `refresh_token` is text, and the plugin has stayed installed since the start and its `sign_in` names the `token_setting` it named when the server sent that request, the server MUST store that text as the value of the setting `token_setting` names.

**Tests:** `compliance/connector-sign-in.test.ts › finishes at the callback: the provider gets the code, the verifier, the client ID and secret, the refresh token is sealed into the token setting, and the browser goes back to return_to with signed_in`.

### `plugins/sign-in-return`

When the server stores the refresh token of a sign-in started with `return_to`, the server MUST answer the callback `303` with `Location` holding the `return_to` with the query parameter `signed_in` holding the plugin's name.

**Tests:** `compliance/connector-sign-in.test.ts › finishes at the callback: the provider gets the code, the verifier, the client ID and secret, the refresh token is sealed into the token setting, and the browser goes back to return_to with signed_in`.

### `plugins/sign-in-finished-page`

When the server stores the refresh token of a sign-in started with no `return_to`, the server MUST answer the callback `200` with an HTML page.

**Tests:** `compliance/connector-sign-in.test.ts › shows a page saying the owner can return to their app when the sign-in gave no return_to`.

### `plugins/sign-in-ended`

When the server answers `GET /connect/oauth/callback` with the `state` of a pending sign-in, the server MUST end that sign-in, so that a later callback with the same `state` is answered as `plugins/sign-in-state-unknown` says.

**Tests:** `compliance/connector-sign-in.test.ts › finishes nothing for a wrong, replayed, expired or replaced state, showing each the page that says the sign-in did not finish, storing nothing and asking the provider nothing`, `› ends the sign-in on an error from the provider, showing the page that says it did not finish and storing nothing`.

### `plugins/sign-in-state-unknown`

If a browser sends `GET /connect/oauth/callback` whose `state` names no pending sign-in, being missing, one no start answered, one a callback already ended, one a later start replaced, or one whose ten minutes have passed, then the server MUST answer `400` with an HTML page.

**Tests:** `compliance/connector-sign-in.test.ts › finishes nothing for a wrong, replayed, expired or replaced state, showing each the page that says the sign-in did not finish, storing nothing and asking the provider nothing`.

### `plugins/sign-in-provider-error`

If a browser sends `GET /connect/oauth/callback` with the `state` of a pending sign-in and an `error`, or with no `code`, then the server MUST answer `400` with an HTML page.

**Tests:** `compliance/connector-sign-in.test.ts › ends the sign-in on an error from the provider, showing the page that says it did not finish and storing nothing`.

### `plugins/sign-in-token-refused`

If the provider answers the token request other than `200` with a JSON object whose `refresh_token` is text the token setting takes, then the server MUST answer the callback `502` with an HTML page.

**Tests:** `compliance/connector-sign-in.test.ts › stores nothing when the provider answers without a refresh token, and shows a page saying the sign-in failed`.

### `plugins/sign-in-provider-slow`

If the provider's token address does not answer the token request within 15 seconds, then the server MUST answer the callback `502` with an HTML page.

**Reason:** an owner whose browser waits on a provider that never answers is told so, and the sign-in ends rather than hang.

**Tests:** `compliance/connector-sign-in.test.ts › ends the sign-in as failed when the provider does not answer within the bound`.

### `plugins/sign-in-unfinished-nothing`

If the server answers `GET /connect/oauth/callback` other than as `plugins/sign-in-return` or `plugins/sign-in-finished-page` says, then the server MUST NOT change the value of any setting.

**Tests:** `compliance/connector-sign-in.test.ts › finishes nothing for a wrong, replayed, expired or replaced state, showing each the page that says the sign-in did not finish, storing nothing and asking the provider nothing`, `› ends the sign-in on an error from the provider, showing the page that says it did not finish and storing nothing`, `› stores nothing when the provider answers without a refresh token, and shows a page saying the sign-in failed`, `› ends the sign-in as failed when the provider does not answer within the bound`, `› records changed_since_start and stores nothing when a newer version that declares no sign-in, or names another token setting, lands while the provider answers, and stores the token when the newer version names the same one`.

### `plugins/sign-in-only-request`

The server MUST NOT send a request to a provider's address other than the token request `plugins/sign-in-exchange` says and the token request `connectors/access-token-refresh-request` says.

**Reason:** a request to a provider leaves the owner's machine only because the owner started a sign-in, or because a connector the owner signed in asked for an access token, and nothing else does.

**Tests:** `compliance/connector-sign-in.test.ts › starts a sign-in answering the provider's address with every parameter, a state and an S256 challenge, ten minutes to finish`, `› finishes nothing for a wrong, replayed, expired or replaced state, showing each the page that says the sign-in did not finish, storing nothing and asking the provider nothing`, `compliance/connector-access-token.test.ts › asks the provider nothing for a connector the owner has not signed in, answers 409 for one that declares no sign-in or lacks a client setting, and asks once the owner signs in`.

### `plugins/sign-in-page-own`

When the server answers `GET /connect/oauth/callback` with an HTML page, the server MUST send a `Content-Security-Policy` whose `default-src` is `'none'` and that names no other origin.

**Reason:** the page's address holds the code the provider sent, and nothing on it loads from anywhere else.

**Tests:** `compliance/connector-sign-in.test.ts › answers each of its pages with nothing from another origin`.

### `plugins/sign-in-not-shown`

The server MUST NOT include the code a provider sent or a token the provider answered in any answer, page, `Location` or refusal, nor the client secret in any of them other than an answer to `GET /connectors/{id}/settings` from the key `connectors/settings-read` names.

**Tests:** `compliance/connector-sign-in.test.ts › shows the code, the tokens and the client secret nowhere: no answer, page, redirect, audit entry or log line, and that key's settings answer no refresh token and no client secret`.

### `plugins/sign-in-not-logged`

The server MUST NOT write the code a provider sent, a token the provider answered or the client secret to its log or its standard error.

**Tests:** `compliance/connector-sign-in.test.ts › shows the code, the tokens and the client secret nowhere: no answer, page, redirect, audit entry or log line, and that key's settings answer no refresh token and no client secret`.

### `plugins/sign-in-not-audited`

The server MUST NOT include the code a provider sent, a token the provider answered or the client secret in an audit entry.

**Tests:** `compliance/connector-sign-in.test.ts › shows the code, the tokens and the client secret nowhere: no answer, page, redirect, audit entry or log line, and that key's settings answer no refresh token and no client secret`.

### `plugins/sign-in-audited`

When the server answers `POST /plugins/{name}/connector/sign-in` with `201`, the server MUST record one `connector.sign_in` audit entry against the plugin's name.

**Tests:** `compliance/connector-sign-in.test.ts › audits the start and the end of each sign-in against the plugin's name`.

### `plugins/sign-in-end-audited`

When the server ends a pending sign-in at its callback, the server MUST record one audit entry against the plugin's name, `connector.signed_in` when it stored the refresh token and `connector.sign_in_failed` otherwise.

**Tests:** `compliance/connector-sign-in.test.ts › audits the start and the end of each sign-in against the plugin's name`.

### `plugins/sign-in-failed-outcome`

When the server records `connector.sign_in_failed`, the server MUST record in `details.outcome` the one outcome word that a statement from `plugins/sign-in-outcome-token-error` to `plugins/sign-in-outcome-changed` names for how the sign-in failed.

**Tests:** `compliance/connector-sign-in.test.ts › records the provider's own word for each of the six token errors of RFC 6749, keeping none of the provider's text`.

### `plugins/sign-in-outcome-token-error`

When the provider answers the token request with a status other than `200` and a JSON object whose `error` is `invalid_request`, `invalid_client`, `invalid_grant`, `unauthorized_client`, `unsupported_grant_type`, or `invalid_scope`, the server MUST record that `error` as the outcome.

**Reason:** RFC 6749 section 5.2 fixes these words, so each says why the provider refused without carrying text the provider wrote. `invalid_client` tells the owner the client ID or secret is wrong.

**Tests:** `compliance/connector-sign-in.test.ts › records the provider's own word for each of the six token errors of RFC 6749, keeping none of the provider's text`.

### `plugins/sign-in-outcome-status`

When the provider answers the token request with a status other than `200` and no `error` that `plugins/sign-in-outcome-token-error` names, the server MUST record `status_` followed by that status as the outcome.

**Tests:** `compliance/connector-sign-in.test.ts › records status_ and the status for a refusal with no token error it names`.

### `plugins/sign-in-outcome-timeout`

If the provider does not answer the token request within the bound `plugins/sign-in-provider-slow` states, then the server MUST record `timeout` as the outcome.

**Tests:** `compliance/connector-sign-in.test.ts › ends the sign-in as failed when the provider does not answer within the bound`.

### `plugins/sign-in-outcome-unreachable`

If the server cannot connect to the provider's token address, then the server MUST record `unreachable` as the outcome.

**Tests:** `compliance/connector-sign-in.test.ts › records unreachable when nothing answers at the provider's token address`.

### `plugins/sign-in-outcome-no-refresh-token`

When the provider answers the token request `200` with a JSON object that has no `refresh_token`, the server MUST record `no_refresh_token` as the outcome.

**Tests:** `compliance/connector-sign-in.test.ts › stores nothing when the provider answers without a refresh token, and shows a page saying the sign-in failed`.

### `plugins/sign-in-outcome-unreadable`

When the provider answers the token request `200` with a body that is not a JSON object of at most 64 KiB, or with a `refresh_token` that is not text the token setting takes, the server MUST record `unreadable_answer` as the outcome.

**Tests:** `compliance/connector-sign-in.test.ts › stores nothing when the provider answers without a refresh token, and shows a page saying the sign-in failed`.

### `plugins/sign-in-outcome-browser-error`

When a browser sends `GET /connect/oauth/callback` with the `state` of a pending sign-in and an `error` that is `invalid_request`, `unauthorized_client`, `access_denied`, `unsupported_response_type`, `invalid_scope`, `server_error`, or `temporarily_unavailable`, the server MUST record that `error` as the outcome.

**Reason:** RFC 6749 section 4.1.2.1 fixes these words. `access_denied` tells the owner they declined at the provider.

**Tests:** `compliance/connector-sign-in.test.ts › ends the sign-in on an error from the provider, showing the page that says it did not finish and storing nothing`.

### `plugins/sign-in-outcome-browser-other`

When a browser sends `GET /connect/oauth/callback` with the `state` of a pending sign-in and an `error` that `plugins/sign-in-outcome-browser-error` does not name, the server MUST record `provider_error` as the outcome.

**Tests:** `compliance/connector-sign-in.test.ts › ends the sign-in on an error from the provider, showing the page that says it did not finish and storing nothing`.

### `plugins/sign-in-outcome-no-code`

When a browser sends `GET /connect/oauth/callback` with the `state` of a pending sign-in and neither an `error` nor a `code`, the server MUST record `no_code` as the outcome.

**Tests:** `compliance/connector-sign-in.test.ts › ends the sign-in on an error from the provider, showing the page that says it did not finish and storing nothing`.

### `plugins/sign-in-outcome-changed-waiting`

If the provider answers the token request with a `refresh_token` that is text, and the plugin's connector then declares no `sign_in`, or one whose `token_setting` names another setting than when the server sent that request, then the server MUST record `changed_since_start` as the outcome.

**Reason:** a refresh token stored in a setting the installed version does not name as its sign-in's grant would reach the connector as an ordinary secret setting (`plugins/settings-update-drops-grant`). A newer version that names other client settings keeps a stored refresh token, so it keeps this one.

**Tests:** `compliance/connector-sign-in.test.ts › records changed_since_start and stores nothing when a newer version that declares no sign-in, or names another token setting, lands while the provider answers, and stores the token when the newer version names the same one`.

### `plugins/sign-in-outcome-changed`

When a browser sends `GET /connect/oauth/callback` with the `state` and a `code` of a pending sign-in whose plugin's connector no longer declares `sign_in` or whose client ID or client secret setting no longer holds a value the server can read, the server MUST record `changed_since_start` as the outcome.

**Tests:** `compliance/connector-sign-in.test.ts › records changed_since_start when the client secret was cleared between the start and the callback`.

### `plugins/sign-in-provider-text`

The server MUST NOT include text the provider sent in an answer, a page, a `Location`, an audit entry, or its log, other than an outcome word a statement from `plugins/sign-in-outcome-token-error` to `plugins/sign-in-outcome-changed` names.

**Reason:** a provider's `error_description` and its other text are the provider's to write, so the owner reads only words Marfa fixes.

**Tests:** `compliance/connector-sign-in.test.ts › records the provider's own word for each of the six token errors of RFC 6749, keeping none of the provider's text`, `› ends the sign-in on an error from the provider, showing the page that says it did not finish and storing nothing`, `› shows the code, the tokens and the client secret nowhere: no answer, page, redirect, audit entry or log line, and that key's settings answer no refresh token and no client secret`.

### `plugins/sign-in-removed`

When the server removes a plugin with a pending sign-in, the server MUST end the sign-in, so that a callback with its `state` is answered as `plugins/sign-in-state-unknown` says.

**Tests:** `compliance/connector-sign-in.test.ts › ends a pending sign-in with its plugin's removal, and carries none in an archive`.

### `plugins/sign-in-not-archived`

The server MUST NOT put a sign-in, its `state` or its PKCE verifier in an archive or a backup.

**Reason:** a pending sign-in holds what would finish it, and a restore onto another machine starts its own.

**Tests:** `compliance/connector-sign-in.test.ts › ends a pending sign-in with its plugin's removal, and carries none in an archive`.

### `plugins/sign-in-callback-limit`

Where the limiter is on, when the requests to `GET /connect/oauth/callback` from one address pass 10 within 15 minutes, the server MUST answer each further request in that window `429 rate_limited`.

**Tests:** `compliance/connector-sign-in.test.ts › refuses 429 rate_limited callbacks from one address past ten in fifteen minutes`.

## Removing a host

### `plugins/host-remove`

When a caller holding `connectors.manage` sends `DELETE /connector-hosts/{id}`, the server MUST remove the host and its link and answer `200` with `removed` holding its `id` and `name`, `revoked_keys` counting the keys it revoked and `unassigned` listing the plugins whose connectors it unassigned.

**Tests:** `compliance/connector-hosts.test.ts › removes a host: revokes its key and every connector key it minted, and unassigns its connectors`.

### `plugins/host-remove-keys`

When the server removes a connector host, the server MUST revoke in the same write the host's key and every live key the host minted for a connector.

**Tests:** `compliance/connector-hosts.test.ts › removes a host: revokes its key and every connector key it minted, and unassigns its connectors`.

### `plugins/host-key-revoke-ends-keys`

When `DELETE /keys/{id}` revokes a connector host's key, the server MUST revoke in the same write every live key that host minted for a connector.

**Reason:** revoking the host's key cuts off that machine, so the connector keys it minted stop with it.

**Tests:** `compliance/connector-hosts.test.ts › revokes the connector keys a host minted when its key is revoked, and a second revoke answers as an unknown key`.

### `plugins/host-remove-unassigns`

When the server removes a connector host, the server MUST leave each connector assigned to it assigned to no host.

**Tests:** `compliance/connector-hosts.test.ts › removes a host: revokes its key and every connector key it minted, and unassigns its connectors`.

## Audit

### `plugins/host-audited`

When the server makes, links, removes or redeems a link for a connector host, the server MUST record a `connector_host.create`, `connector_host.link`, `connector_host.remove` or `connector_host.redeem` audit entry against the host's id.

**Tests:** `compliance/connector-hosts.test.ts › audits making, linking, redeeming and removing a host, assigning a connector and minting its key`.

### `plugins/assign-audited`

When the server assigns a plugin's connector, the server MUST record a `plugin.connector_assign` audit entry against the plugin's name whose `details` name the `host` or `null`.

**Tests:** `compliance/connector-hosts.test.ts › audits making, linking, redeeming and removing a host, assigning a connector and minting its key`.

### `plugins/mint-audited`

When the server mints a connector's key for its host, the server MUST record a `connector.key_mint` audit entry against the plugin's name whose `details` name the host and the new key's `key_id`.

**Tests:** `compliance/connector-hosts.test.ts › audits making, linking, redeeming and removing a host, assigning a connector and minting its key`.

### `plugins/host-secrets-kept`

The server MUST NOT write a one-time link's code, a host's key or a connector's key into an audit entry, a log line or a refusal.

**Tests:** `compliance/connector-hosts.test.ts › keeps every link code, host key and connector key out of audit entries, the log and refusals`.

## A connector's mapping

A plugin's `connector` object names its `source` and its `kinds`. Each kind has a `name`, its own `type` (one of the bundle's types), a `direction` (`in`, `out` or `both`) and, optionally, a `default_mapping`: an object with any of `enabled`, `tier`, `status_overrides` and `fields` of one kind's entry below (`plugins/connector-default-mapping`). A kind may also declare `tags` and `favorite`, each `true` or `false`, which say that it brings the person's own tags and favorite flag (`plugins/connector-kind-flags`). A plugin's connector key is a live key whose own `source` is the source the server recorded for an installed plugin's connector (`plugins/connector-recorded`), which one plugin alone holds (`plugins/connector-source-plugin`).

The mapping is the owner's choice of what each kind brings: `{ version, kinds, rewrites }`, where `kinds` holds one entry per kind of the connector, `{ enabled, target_type, tier, status_overrides, fields }`, on a kind that declares them, `tags` (`"marfa"`, `"none"` or `{ "field": <field of target_type> }`) and `favorite` (a boolean), and, on a kind whose `direction` is `both`, `owner_items` (a boolean), the owner's choice that their own items of `target_type` sync with the connector too (`plugins/reach-owner-write`). `fields` is keyed by a field of `target_type`, each `{ "from": <field of the kind's own type> }`, `{ "fixed": <value> }` or `{ "template": <Jinja text> }`. `status_overrides` maps a status word of the kind's own type to a status word of `target_type`. The connector applies the mapping as it writes; the server stores it, judges it and decides from it what the connector's key may write.

### `plugins/mapping-read`

When a caller holding `connectors.manage`, or the plugin's connector key, sends `GET /plugins/{name}/connector/mapping` for an installed plugin with a `connector`, the server MUST answer `200` with `version`, `kinds` holding one entry for each kind the plugin's `connector` names, each with `enabled`, `target_type`, `tier`, `status_overrides` and `fields`, with `tags` where the kind declares `tags` and `favorite` where it declares `favorite` (`plugins/mapping-tags-default`), with `owner_items` where the kind's `direction` is `both` (`plugins/mapping-owner-items-default`), and `rewrites`.

**Reason:** the connector reads its mapping as it runs, and an app draws the owner's mapping page from the same answer.

**Tests:** `compliance/connector-mapping.test.ts › answers the default mapping to connectors.manage and to the connector's own key, and 403 to another key`.

### `plugins/mapping-default`

While no mapping has been saved for a plugin, the server MUST answer `GET /plugins/{name}/connector/mapping` with `version` `0` and each kind's entry holding `enabled` as `plugins/mapping-default-enabled` gives it, `target_type` the kind's own type, and each member its `default_mapping` names, and otherwise `tier` `feed`, `status_overrides` `{}` and `fields` holding `{ "from": <field> }` for each field the kind's own type declares.

**Reason:** a new connector starts at the feed under its own types, as the plugin's author meant it, until the owner chooses otherwise.

**Tests:** `compliance/connector-mapping.test.ts › answers the default mapping to connectors.manage and to the connector's own key, and 403 to another key`.

### `plugins/mapping-kinds-from-plugin`

When the server answers or judges a mapping, the server MUST hold an entry for each kind the installed plugin's `connector` names and none for a kind it does not name, giving a kind no saved entry holds its default entry (`plugins/mapping-default`).

**Reason:** a newer version of the plugin may add a kind; the owner's choices for the kinds it keeps stand.

**Tests:** `compliance/connector-mapping.test.ts › saves a mapping that fills a required field with a fixed value, and fills a kind it leaves out with its default`.

### `plugins/mapping-read-permission`

If a caller that neither holds `connectors.manage` nor is the plugin's connector key sends `GET /plugins/{name}/connector/mapping`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`.

**Tests:** `compliance/connector-mapping.test.ts › answers the default mapping to connectors.manage and to the connector's own key, and 403 to another key`.

### `plugins/mapping-not-found`

If a caller holding `connectors.manage` sends `GET` or `PUT` to `/plugins/{name}/connector/mapping`, or `POST` to `/plugins/{name}/connector/mapping/rewrite`, for a name no installed plugin has, then the server MUST answer `404 plugin_not_found`, and for an installed plugin whose bundle holds no `connector` object naming a `source` and `kinds` as this section describes, `404 plugin_connector_not_found`.

**Reason:** a stored `connector` object that does not read is no connector to map.

**Tests:** `compliance/connector-mapping.test.ts › answers 404 plugin_not_found for a plugin not installed and 404 plugin_connector_not_found for one with no connector`.

### `plugins/mapping-save`

When a caller holding `connectors.manage` sends `PUT /plugins/{name}/connector/mapping` with `version` equal to the mapping's current `version` and `kinds` the server takes, the server MUST store the mapping at the next `version` and answer `200` with it as `plugins/mapping-read` gives it.

**Tests:** `compliance/connector-mapping.test.ts › saves a mapping that fills a required field with a fixed value, and fills a kind it leaves out with its default`.

### `plugins/mapping-save-defaults`

When `PUT /plugins/{name}/connector/mapping` leaves out a kind, or a member of a kind's entry, the server MUST store that kind or member as its default (`plugins/mapping-default`) gives it, including `enabled` as the plugin's default gives it, other than where `plugins/mapping-save-fields-fill`, `plugins/mapping-save-overrides-fill` or `plugins/mapping-save-tags-fields` says otherwise.

**Reason:** a save is the whole mapping, so a member it leaves out does not keep the value an earlier save gave it.

**Tests:** `compliance/connector-mapping.test.ts › saves a mapping that fills a required field with a fixed value, and fills a kind it leaves out with its default`, `compliance/connector-mapping-choices.test.ts › answers the kind off at version 0, judges its default by shape alone, and stores the default for an enabled a save leaves out`.

### `plugins/mapping-save-tags-default`

When `PUT /plugins/{name}/connector/mapping` leaves out `tags` or `favorite` of a kind that declares it, the server MUST store `tags` as `"marfa"` and `favorite` as `true`, whatever an earlier save stored.

**Reason:** the owner's choice is what the save names, as for any member (`plugins/mapping-save-defaults`), and an app that does not know the members resets them rather than keeps them.

**Tests:** `compliance/connector-mapping-choices.test.ts › stores a tags field and a favorite choice, fills fields without the field tags names, and stores the defaults for a save that leaves each out`.

### `plugins/mapping-owner-items-save-default`

When `PUT /plugins/{name}/connector/mapping` leaves out `owner_items` of a kind whose `direction` is `both`, the server MUST store `owner_items` as `false`, whatever an earlier save stored.

**Reason:** the choice opens the owner's items to the connector, so an app that does not know the member closes them rather than keeps them open.

**Tests:** `compliance/connector-reach-owner.test.ts › stores the choice off for a save that leaves it out`.

### `plugins/mapping-save-fields-fill`

When `PUT /plugins/{name}/connector/mapping` leaves out `fields` in an entry whose `target_type` is not the kind's own type, the server MUST store `{ "from": <field> }` for each field that `target_type` and the kind's own type both declare, other than one that `plugins/mapping-fill-fit` leaves out.

**Reason:** a kind's default `fields` are made for its own type, and on another target they would name fields that type may not declare.

**Tests:** `compliance/connector-mapping.test.ts › stores the fields both types declare for a target type a saved kind names without fields, and its own defaults once it lands back`.

### `plugins/mapping-fill-fit`

When the server fills `fields` as `plugins/mapping-save-fields-fill` says, the server MUST leave out each field, other than a `status` filled from a `status`, whose definition on the kind's own type allows a value that the type, `format`, words or list entries of the target field refuse.

**Reason:** one such value has the target type refuse the whole item, as an event's `confirmed` in a task's `status` does. The owner sees that a field was left out by its absence from the `fields` answered, and may fill it another way, or name it where `plugins/mapping-from-fit` and `plugins/mapping-from-words` allow. A length, a count or a range is left to each value, and one status maps to another through its group (`plugins/mapping-status-override`).

**Tests:** `compliance/connector-mapping.test.ts › leaves out of the fields it fills one whose values the target field refuses, answers it absent, and takes an item that holds the rest`, `› refuses a mapping that names no fields where the one a required field shares a name with is left out, naming the field`.

### `plugins/mapping-save-overrides-fill`

When `PUT /plugins/{name}/connector/mapping` leaves out `status_overrides` in an entry whose `target_type` is not the kind's own type, the server MUST store `status_overrides` as `{}`.

**Reason:** a kind's default `status_overrides` name status words of its own type, which another target type may not declare.

**Tests:** `compliance/connector-mapping.test.ts › stores no status overrides for a target type a saved kind names without them, and its own defaults once it lands back`.

### `plugins/mapping-save-tags-fields`

When `PUT /plugins/{name}/connector/mapping` leaves out `fields` in an entry whose `tags` is `{ "field": <name> }`, the server MUST store `fields` without an entry for `<name>`, whether `fields` would be the plugin's own `default_mapping.fields` or the fields `plugins/mapping-save-fields-fill` stores.

**Reason:** a field has one writer (`plugins/mapping-tags-field-once`), so a save that sent no `fields` is never refused for the field its tags fill. A save that names `<name>` in `fields` is refused.

**Tests:** `compliance/connector-mapping-choices.test.ts › leaves the tags field out of the fields a save that sends none gets, a plugin's own default fields included, and still refuses a save that names it`, `› stores a tags field and a favorite choice, fills fields without the field tags names, and stores the defaults for a save that leaves each out`.

### `plugins/mapping-stale`

If `PUT /plugins/{name}/connector/mapping` names a `version` other than the mapping's current `version`, then the server MUST answer `409 connector_mapping_stale` with `details.version` holding the current `version`, and store nothing.

**Reason:** two apps editing one mapping would otherwise lose the first one's change without a word.

**Tests:** `compliance/connector-mapping.test.ts › refuses 409 connector_mapping_stale a save naming a version that is no longer current`.

### `plugins/mapping-save-permission`

If a caller without `connectors.manage` sends `PUT /plugins/{name}/connector/mapping`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`, and store nothing.

**Reason:** the connector reads its mapping but never sets it; the owner's choice is the owner's.

**Tests:** `compliance/connector-mapping.test.ts › refuses 403 a save from the connector's own key and from a key without connectors.manage`.

### `plugins/mapping-shape`

If `PUT /plugins/{name}/connector/mapping` sends a body that is not an object holding `version` as a whole number and `kinds` as an object, a member other than `version` and `kinds`, a kind's entry that is not an object or holds a member other than `enabled`, `target_type`, `tier`, `status_overrides`, `fields`, `tags`, `favorite` and `owner_items`, an `enabled`, a `favorite` or an `owner_items` that is not a boolean, a `tags` that is not `"marfa"`, `"none"` or an object holding exactly `field` as text, a `target_type` that is not text, a `tier` other than `feed` or `library`, a `status_overrides` that is not an object of text, or a field entry that is not an object holding exactly one of `from` as text, `fixed` or `template` as text, then the server MUST answer `400 validation_error` with `details.errors` naming the `path` of each.

**Tests:** `compliance/connector-mapping.test.ts › refuses 400 validation_error a mapping whose shape is wrong, naming each path`, `compliance/connector-mapping-choices.test.ts › refuses tags or favorite on a kind that does not declare it, and a favorite or tags of the wrong shape, naming each path`.

### `plugins/mapping-unknown-kind`

If `PUT /plugins/{name}/connector/mapping` names in `kinds` a kind the plugin's `connector` does not name, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>`.

**Tests:** `compliance/connector-mapping.test.ts › refuses 400 validation_error a mapping whose shape is wrong, naming each path`.

### `plugins/mapping-target-type`

If `PUT /plugins/{name}/connector/mapping` gives an enabled kind a `target_type` that names no registered type, that sits under `system`, or that the caller's type map does not grant write on, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/target_type`.

**Reason:** a mapping gives the connector's key write on its target type for the connector's own items (`plugins/reach-target-own-source`), and with `owner_items` for the owner's items too (`plugins/reach-owner-write`), so no caller hands on a write it does not hold.

**Tests:** `compliance/connector-mapping.test.ts › refuses a target type that is not registered, is a system type or that the caller may not write`.

### `plugins/mapping-required-field`

If `PUT /plugins/{name}/connector/mapping` gives an enabled kind a `target_type` with a required field that no entry in its `fields` fills with `from`, `fixed` or, for a field of type `string`, `template`, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/fields/<field>`.

**Reason:** the connector could not write an item the target type takes. The owner fills such a field with a fixed value.

**Tests:** `compliance/connector-mapping.test.ts › refuses a mapping that leaves a required field of the target type unfilled, naming the field`, `› refuses a mapping that names no fields where the one a required field shares a name with is left out, naming the field`, `› saves a mapping that fills a required field with a fixed value, and fills a kind it leaves out with its default`.

### `plugins/mapping-field-unknown`

If `PUT /plugins/{name}/connector/mapping` names in an enabled kind's `fields` a field its `target_type` does not declare, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/fields/<field>`.

**Tests:** `compliance/connector-mapping.test.ts › refuses a from naming no field of the kind's own type, a fixed value the field refuses, a template on a field that is not text and an unknown field`.

### `plugins/mapping-from-unknown`

If an entry of an enabled kind's `fields` holds a `from` naming a field the kind's own type does not declare, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/fields/<field>/from`.

**Tests:** `compliance/connector-mapping.test.ts › refuses a from naming no field of the kind's own type, a fixed value the field refuses, a template on a field that is not text and an unknown field`.

### `plugins/mapping-from-fit`

If an entry of an enabled kind's `fields`, other than a `status` filled from a `status`, holds a `from` naming a field whose definition allows no value, an empty list aside, that the type, `format`, words and list entries of the target field take, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/fields/<field>/from`.

**Reason:** the target type would refuse every item that holds the field. A field of free values, such as text into an enumeration, that fits for some of them is the owner's choice.

**Tests:** `compliance/connector-mapping.test.ts › refuses a from whose values the target field never takes, naming it, and takes free values it takes some of`.

### `plugins/mapping-from-words`

If an entry of an enabled kind's `fields`, other than a `status` filled from a `status`, holds a `from` naming a field that declares its words, as an enumeration, a `status` or a list of enumeration values does, and the target field refuses one of those words, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/fields/<field>/from`, its `message` naming up to three of the refused words and counting the rest.

**Reason:** the declared words are the ones the connector will send, so the target type would refuse items as an event's `confirmed` in a task's `status` is refused, and the owner would see nothing arrive.

**Tests:** `compliance/connector-mapping.test.ts › refuses a from whose field declares a word the target field refuses, naming the words, and takes it where the target takes each`.

### `plugins/mapping-from-kept`

While the stored mapping holds a kind enabled, when `PUT /plugins/{name}/connector/mapping` gives that kind the same `target_type` and one of its `fields` the same `from` as stored, the server MUST NOT refuse that `from` by `plugins/mapping-from-fit` or `plugins/mapping-from-words`.

**Reason:** a type that changed since, or a word an update of the plugin added, does not stop an owner from saving another choice. A kind that is off was stored unjudged (`plugins/mapping-disabled-shape`), so turning it on judges it.

**Tests:** `compliance/connector-mapping.test.ts › takes a save and a preview that repeat a from the stored mapping holds, whose words the target field refuses, and refuses it once the kind is off, moved or filled from it anew`.

### `plugins/mapping-fixed-fit`

If an entry of an enabled kind's `fields` holds a `fixed` value that the target field would refuse in an item of `target_type`, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/fields/<field>/fixed`.

**Tests:** `compliance/connector-mapping.test.ts › refuses a from naming no field of the kind's own type, a fixed value the field refuses, a template on a field that is not text and an unknown field`.

### `plugins/mapping-template-text`

If an entry of an enabled kind's `fields` holds a `template` for a target field whose type is not `string`, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/fields/<field>/template`.

**Reason:** a template renders text. The server stores it and never renders it: the connector does, as it writes.

**Tests:** `compliance/connector-mapping.test.ts › refuses a from naming no field of the kind's own type, a fixed value the field refuses, a template on a field that is not text and an unknown field`.

### `plugins/mapping-status-override`

If an enabled kind's `status_overrides` names a word that the kind's own type does not declare as a status word, or maps a word to one that `target_type` does not declare as a status word, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/status_overrides/<word>`.

**Reason:** status words map through their group, and an override replaces that for one word, into any group the target type holds.

**Tests:** `compliance/connector-mapping.test.ts › refuses a status override naming a word either type does not declare`.

### `plugins/mapping-disabled-shape`

When `PUT /plugins/{name}/connector/mapping` holds a kind with `enabled` `false`, the server MUST judge that kind's entry only by `plugins/mapping-shape`.

**Reason:** a kind that brings nothing gives no reach, so a target type deleted since it was chosen does not stop the owner saving the rest. Turning the kind on again is a save, judged whole.

**Tests:** `compliance/connector-mapping.test.ts › saves a disabled kind whose target type is not registered, and refuses the same kind enabled`, `compliance/connector-mapping-choices.test.ts › refuses a target type without the tags field when the kind is on, and takes it when the kind is off`, `compliance/connector-mapping-choices.test.ts › answers the kind off at version 0, judges its default by shape alone, and stores the default for an enabled a save leaves out`.

### `plugins/mapping-default-enabled`

While no mapping has been saved for a plugin, the server MUST answer each kind's `enabled` as its `default_mapping` gives it, and `true` for a kind whose `default_mapping` leaves it out.

**Reason:** an author may ship a kind turned off, such as one that brings the pictures of a bookmark, for the owner to turn on.

**Tests:** `compliance/connector-mapping-choices.test.ts › answers the kind off at version 0, judges its default by shape alone, and stores the default for an enabled a save leaves out`.

### `plugins/mapping-default-kept`

When a later version of an installed plugin changes a kind's `default_mapping` after the owner saved a mapping, the server MUST keep answering that kind's entry as the owner saved it.

**Reason:** a saved mapping is the owner's choice, so a plugin's new default reaches only a kind no mapping holds. The same change does change the answer for a plugin with no saved mapping (`plugins/mapping-default`).

**Tests:** `compliance/connector-mapping-choices.test.ts › keeps the entry the owner saved as it was, and changes the answer where no mapping was saved`.

### `plugins/mapping-tags-default`

While no mapping has been saved for a plugin, the server MUST answer `tags` `"marfa"` for each kind that declares `tags` and `favorite` `true` for each kind that declares `favorite`.

**Tests:** `compliance/connector-mapping-choices.test.ts › answers tags marfa and favorite true for a kind that declares them, and neither for one that does not, before a mapping is saved`.

### `plugins/mapping-tags-absent`

The server MUST NOT answer `tags` for a kind that does not declare `tags`, nor `favorite` for a kind that does not declare `favorite`, whatever a stored mapping holds.

**Reason:** a choice is the owner's answer to something the plugin offers, so a kind that offers nothing has none to show. A newer version that stops declaring a member leaves a stored choice unanswered, as an entry for a kind it no longer names is (`plugins/mapping-kinds-from-plugin`).

**Tests:** `compliance/connector-mapping-choices.test.ts › answers tags marfa and favorite true for a kind that declares them, and neither for one that does not, before a mapping is saved`, `compliance/connector-mapping-choices.test.ts › answers neither member for a kind whose plugin declares them false`, `compliance/connector-mapping-choices.test.ts › stops answering a choice for a member it no longer declares, refuses a save that names it, and takes a save that leaves it out`.

### `plugins/mapping-tags-undeclared`

If `PUT /plugins/{name}/connector/mapping` gives `tags` or `favorite` to a kind that does not declare it, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/tags` or `/kinds/<kind>/favorite`.

**Tests:** `compliance/connector-mapping-choices.test.ts › refuses tags or favorite on a kind that does not declare it, and a favorite or tags of the wrong shape, naming each path`.

### `plugins/mapping-tags-field`

If `PUT /plugins/{name}/connector/mapping` gives an enabled kind `tags` of `{ "field": <name> }` where its `target_type` declares no field of that name or one that is not a list of text, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/tags/field`.

**Reason:** a comma-joined text cannot be carried back to the service, so only a list of text holds the tags. A kind that is off is judged by shape alone (`plugins/mapping-disabled-shape`), so a target type that lost the field does not stop the owner turning the kind off.

**Tests:** `compliance/connector-mapping-choices.test.ts › refuses a tags field that is not a list of text, that the target type does not declare, or that fields also fills, naming the path`, `compliance/connector-mapping-choices.test.ts › refuses a target type without the tags field when the kind is on, and takes it when the kind is off`.

### `plugins/mapping-tags-field-once`

If `PUT /plugins/{name}/connector/mapping` gives an enabled kind `tags` of `{ "field": <name> }` and also an entry for `<name>` in its `fields`, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/fields/<name>`.

**Reason:** a field has one writer: the tags or the field's own entry.

**Tests:** `compliance/connector-mapping-choices.test.ts › refuses a tags field that is not a list of text, that the target type does not declare, or that fields also fills, naming the path`.

### `plugins/mapping-owner-items-default`

While no mapping has been saved for a plugin, the server MUST answer `owner_items` `false` for each kind whose `direction` is `both`.

**Reason:** the owner's items reach a connector only once the owner says so.

**Tests:** `compliance/connector-reach-owner.test.ts › reaches none of the owner's items until the owner turns the choice on`, `› refuses the choice on a one-way kind and on a kind's own type, and answers it only for a two-way kind`.

### `plugins/mapping-owner-items-absent`

The server MUST NOT answer `owner_items` for a kind whose `direction` is not `both`, whatever a stored mapping holds.

**Reason:** a newer version of a plugin may make a kind one-way, and a stored choice then gives no reach.

**Tests:** `compliance/connector-reach-owner.test.ts › refuses the choice on a one-way kind and on a kind's own type, and answers it only for a two-way kind`.

### `plugins/mapping-owner-items-one-way`

If `PUT /plugins/{name}/connector/mapping` gives `owner_items` to a kind whose `direction` is not `both`, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/owner_items`.

**Reason:** a one-way kind never carries the owner's items to its service and back, so the choice would hand over write for nothing.

**Tests:** `compliance/connector-reach-owner.test.ts › refuses the choice on a one-way kind and on a kind's own type, and answers it only for a two-way kind`.

### `plugins/mapping-owner-items-own-type`

If `PUT /plugins/{name}/connector/mapping` gives an enabled kind `owner_items` `true` with a `target_type` that is one of its connector's kinds' own types, then the server MUST answer `400 validation_error` with `details.errors` naming `/kinds/<kind>/owner_items`.

**Reason:** the key's type map alone decides the connector's own types (`plugins/reach-own-types`), so the choice could neither open nor close them.

**Tests:** `compliance/connector-reach-owner.test.ts › refuses the choice on a one-way kind and on a kind's own type, and answers it only for a two-way kind`.

### `plugins/mapping-judged-committed`

When the server judges `PUT /plugins/{name}/connector/mapping`, the server MUST judge it against the types and the caller's grants as they stand in the write that stores it.

**Reason:** a type changed between the read and the save is judged as it now is.

**Tests:** `compliance/connector-mapping.test.ts › judges a save against a type changed after the mapping was read`.

### `plugins/mapping-keeps-items`

When the server stores a mapping, the server MUST change no stored item.

**Reason:** a changed mapping applies to what the connector writes next; existing items change only when the owner asks for a rewrite (`plugins/rewrite-request`).

**Tests:** `compliance/connector-mapping.test.ts › counts exactly the items under the connector's source that a rewrite would move onto a kind's target type, from its own type and from a type it was mapped onto before, and changes no item on a save or a rewrite`.

### `plugins/mapping-former-target`

When the server stores a mapping that moves a kind's `target_type` off a type that is none of its connector's kinds' own types, the server MUST keep that type as one the kind was mapped onto before, until a later save makes it the kind's `target_type` again.

**Reason:** the connector's items of the kind stay on that type until a rewrite moves them (`plugins/mapping-keeps-items`), and a rewrite finds them there (`plugins/reach-former-read`). A kind's own types are decided by the key's type map alone (`plugins/reach-own-types`), so they are not kept.

**Tests:** `compliance/connector-reach.test.ts › lists, reads and moves its own items back from the former target type while a rewrite is open, never the owner's or another source's, and reaches none once the request is cleared`, `› moves its own items from the former target type onto the kind's new target type and no other`.

### `plugins/mapping-audit`

When the server stores a mapping, the server MUST write one audit entry with the action `connector.mapping_change`, the resource the plugin's name and details holding only the mapping's `version`.

**Tests:** `compliance/connector-mapping.test.ts › saves a mapping that fills a required field with a fixed value, and fills a kind it leaves out with its default`.

### `plugins/mapping-removed`

When `DELETE /plugins/{name}` removes a plugin, the server MUST remove its saved mapping and any rewrite it asked for, so that installing it again answers the default mapping at `version` `0` with no `rewrites`.

**Tests:** `compliance/connector-mapping.test.ts › removes the mapping with the plugin, and answers the default once it is installed again`.

## What a connector's key may write

### `plugins/reach-target-own-source`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` is none of its connector's kinds' own types and its type map does not grant write on, when the key creates an item of that type under its own source, or writes an item of that type whose `source` is its own source through any door that writes an item, the server MUST take the write as it would were that type granted write in its type map.

**Reason:** a connector mapped onto a type the owner chose writes there what it brought, and the owner's items only where the owner chose that too (`plugins/reach-owner-write`). The reach is read from the mapping each time, never copied into the key's type map, so the two cannot disagree.

**Tests:** `compliance/connector-reach.test.ts › creates, updates, tags, links, fills the table of, trashes, restores and purges its own items on its mapped target type`, `› leaves the owner's child, comment and attachment on its item where they are through its trash, restore and purge, and carries its own`, `› retypes its own item into the mapped target type and back, refusing a move that falls short of the type it enters`.

### `plugins/reach-own-types`

When a plugin's connector key reads or writes an item of one of its connector's kinds' own types, the server MUST decide it by the key's type map alone, whatever the mapping holds.

**Reason:** every kind lands on its own type until the owner maps it elsewhere, so a mapping that granted its own types would hand a key the plugin's whole namespace whatever its type map says.

**Tests:** `compliance/connector-reach.test.ts › writes a kind's own type only as its type map allows, whatever the mapping`.

### `plugins/reach-cascade`

When a plugin's connector key moves an item to the bin, restores it from the bin or purges it, the server MUST carry with it no item the key could not itself write through that door, and no item the cascade reaches only through one, leaving each where it is.

**Reason:** a cascade follows edges the owner made too, such as their child of the connector's item or their comment on it. An item the connector could not move itself does not go with the connector's, whichever door it uses and whatever type it is, so the owner's items go only where the owner opened them (`plugins/reach-owner-write`). The server decides it on the items as they stand in the write that moves them.

**Tests:** `compliance/connector-reach.test.ts › leaves the owner's child, comment and attachment on its item where they are through its trash, restore and purge, and carries its own`.

### `plugins/reach-fail-closed`

If the stored `connector` object of the plugin whose connector holds a plugin's connector key's source, or that plugin's stored mapping, does not read, then the server MUST answer the key as a plugin's connector key whose mapping holds no enabled kind.

**Reason:** the mapping only widens what a connector's key writes, and the cascade rule (`plugins/reach-cascade`) only narrows it. A stored value that does not read widens nothing and lifts no protection, so the key writes no more than its type map allows, and its trash, restore and purge still leave the owner's items where they are.

**Tests:** `compliance/connector-reach.test.ts › keeps the key a plugin connector key when its stored connector does not read: its trash leaves the owner's child, and it writes no target type`, `› keeps the key a plugin connector key when its stored mapping does not read: its trash leaves the owner's child, and it writes no target type`, `› lists, streams and settles nothing of the mapped type when its stored mapping does not read`, `› lists, streams and settles nothing of the mapped type when its stored connector does not read`.

### `plugins/reach-target-other-source`

While a plugin's connector key holds no write on a type in its type map, when the key reads or writes an item of that type whose `source` is not its own, other than an owner's item that `plugins/reach-owner-write` or `plugins/reach-owner-read` opens to it, through any door, the server MUST answer as it answers a key whose type map does not reach that type.

**Reason:** a mapping onto a type that also holds the owner's items opens none of them to the connector unless the owner chose it. Each door answers as it does for a type the key cannot reach, so the connector learns nothing of the owner's items, except that one holds a link it tries to write (`items/link-taken`).

**Tests:** `compliance/connector-reach.test.ts › answers an owner's item of the target type as one the key cannot reach on every door, where the same call on its own item succeeds`, `› refuses it a link an item it cannot read holds, on every door that writes one, without naming that item`, `› mints a connector key holding write on the edge types its connector names, own and shipped, which writes both from its own item and no other`, `› refuses to move the owner's item of its own type into the target type, an item into a type outside its reach, and its own item once the kind is off`, `› writes, reads, lists and clears the agreements of its own items of the mapped type, and skips the owner's`, `› lists, reads and moves its own items back from the former target type while a rewrite is open, never the owner's or another source's, and reaches none once the request is cleared`, `› sets, looks up, lists and clears the agreement of its own item on the former target type while a rewrite is open, keeps it through its move, skips it once the request is cleared, and answers it again once the kind is mapped back`.

### `plugins/reach-create-own-source`

If a plugin's connector key creates an item of an enabled kind's `target_type` that its type map does not grant write on, naming as `source` one it claims or an import source rather than its own, then the server MUST answer `403 type_not_permitted`.

**Reason:** a claimed source and an import source hold other writers' items; the mapping lets the connector create only its own, whatever the owner opened to it (`plugins/reach-owner-write`).

**Tests:** `compliance/connector-reach.test.ts › answers an owner's item of the target type as one the key cannot reach on every door, where the same call on its own item succeeds`, `compliance/connector-reach-owner.test.ts › creates no item under a source that is not its own, and moves an owner's item only where the choice opens it`.

### `plugins/reach-read-own`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key sends `GET /items/{id}`, `GET /items/{id}/edges`, `GET /items/{id}/backrefs`, `GET /items/{id}/versions`, `GET /items/{id}/extensions`, `GET /items/{id}/extensions/{namespace}`, `GET /items/{id}/tables`, `GET /items/{id}/tables/{table}/rows`, `GET /items/{id}/tables/{table}/rows/{row}`, `GET /items/{id}/tables/{table}/totals`, `GET /items/{id}/tables/{table}/batches`, `POST /items/lookup` or `POST /items/bulk-get` for an item of that type whose `source` is its own, the server MUST find the item as it would were that type granted read in its type map.

**Reason:** a connector reads its own items back to update them, with the edges it reads from them (`plugins/reach-edges-own`), and their versions, extensions and table rows, which it writes as it writes the item. It also lists and counts them (`plugins/reach-list-own`), exports them (`transfers/export-own-source`), finds them by title and by bytes (`items/titles-scope`, `items/blobs-scope`), follows their events (`plugins/reach-events-own`), keeps their agreements (`plugins/reach-agreements-own`), and looks up and settles their tombstones (`plugins/reach-tombstones-lookup`, `plugins/reach-tombstones-own`). Every other door, among them search, the summaries, `GET /export`, a folder, the MCP tools that only read (`plugins/reach-mcp-reads`) and the copy stream a working copy follows, answers the type as the key's type map reaches it.

**Tests:** `compliance/connector-reach.test.ts › creates, updates, tags, links, fills the table of, trashes, restores and purges its own items on its mapped target type`, `› reads an edge from its own item of the mapped type on every edge door, and never one from the owner's item into its own`, `› reads the versions, extensions and table rows of its own item of the mapped type, and answers the owner's item of that type as one it cannot read`, `compliance/transfers-export-mapped.test.ts › exports only its own items of the mapped type, by type and by view, never the owner's it lists, where the owner's key exports both`.

### `plugins/reach-list-own`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key sends `GET /items`, `GET /items/stats`, `GET /views/{id}/items` or `GET /views/{id}/groups`, the server MUST answer it as it would were that type granted read in its type map, whatever items that type holds, with no item of that type whose `source` is not its own in any page or count, other than an owner's item `plugins/reach-owner-read` opens to it.

**Reason:** a connector finds its rows by listing them, with any filter a listing takes, among them a relation to another item. The owner's items of the type stay out of every page and every cursor unless the owner chose otherwise, as `plugins/reach-target-other-source` keeps them out of every other door. A listing of the type or of a type above it answers an empty page while the type holds none of the key's items, so it says nothing of the owner's. A count and a view answer the items the listing holds, so what a connector counts or sees in a view matches what it lists (`views/groups-items`). A view that also lists a type the key cannot read still answers, with none of that type's items. The MCP tool `marfa_find` lists as the key's type map reaches (`plugins/reach-mcp-reads`).

**Tests:** `compliance/connector-reach.test.ts › lists its own items of the mapped type page by page and none of the owner's, which the owner lists beside them, and lists, streams and settles none once the kind is off`, `› lists the mapped type and its parent as an empty page while it holds no items, and while it holds only the owner's`, `compliance/transfers-export-mapped.test.ts › exports only its own items of the mapped type, by type and by view, never the owner's it lists, where the owner's key exports both`.

### `plugins/reach-mcp-reads`

When a plugin's connector key calls an MCP tool whose `readOnlyHint` annotation is `true`, the server MUST decide every item the tool reads by the key's type map alone, whatever the key's mapping holds.

**Reason:** a tool that only reads is a door for a person or an agent to look through, not the connector's own sync, so it answers as every door does that `plugins/reach-read-own` and `plugins/reach-list-own` do not name. A tool that writes keeps the mapping, as `plugins/reach-target-own-source` says of every door that writes an item.

**Tests:** `compliance/connector-reach.test.ts › finds none of its own items of the mapped type through marfa_find, which GET /items lists`, `› reads no field of its own item of the mapped type through marfa_get, which answers it as an item it cannot read`.

### `plugins/reach-edges-own`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key reads an edge whose from item is of that type and has the key's own `source`, and whose edge type its edge map grants read on, the server MUST answer the edge as it would were that type granted read in its type map, on `GET /edges`, `GET /edges/{id}`, `GET /items/{id}/edges` and `GET /items/{id}/backrefs`, and in the `edges` and `backrefs` blocks that an item read, an item listing, `POST /items/lookup` and the answer to a write carry.

**Reason:** a connector finds the links it wrote from its own items to settle them, as the event stream already carries them (`plugins/reach-events-own`). An edge is a statement its from item makes (`edges/to-named`), so the from item alone opens it.

**Tests:** `compliance/connector-reach.test.ts › reads an edge from its own item of the mapped type on every edge door, and never one from the owner's item into its own`, `› fills each page of the edge listing and of an item's edges with the edges from its own items, between many from the owner's, and pages to the end`, `› reads no edge from its own item of an edge type its edge map does not read`.

### `plugins/reach-edges-inline`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key lists in the `edges` of `POST /items`, `PATCH /items/{id}` or a `POST /items/bulk` entry a to item of that type whose `source` is its own, the server MUST find the to item as it would were that type granted read in its type map, whether or not the edge stands.

**Reason:** a connector that links two of its own items sends the same list again when it updates the first (`items/update-inline-edges-keep`).

**Tests:** `compliance/connector-reach.test.ts › adds an edge to its own item of the mapped type in an item write and keeps it when a later write lists it, and finds the owner's item only where its own item already links to it`.

### `plugins/reach-edges-other-source`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, the server MUST NOT answer the key an edge whose from item is of that type and has a `source` other than its own, other than an owner's item `plugins/reach-owner-read` opens to it, whatever its to item, on any door that `plugins/reach-edges-own` names.

**Reason:** an owner's link into the connector's item is the owner's statement, and the key reads none of the owner's items of the type the owner did not open.

**Tests:** `compliance/connector-reach.test.ts › reads an edge from its own item of the mapped type on every edge door, and never one from the owner's item into its own`, `› fills each page of the edge listing and of an item's edges with the edges from its own items, between many from the owner's, and pages to the end`.

### `plugins/reach-events-own`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key holds open `GET /events` without `copy=true`, the server MUST send it each event of an item of that type whose `source` is its own, and of an edge from such an item, as it would were that type granted read in its type map, and no event of another item of that type other than of an owner's item `plugins/reach-owner-read` opens to it.

**Reason:** a connector carries a change the owner made to its own items back to its service.

**Tests:** `compliance/connector-reach.test.ts › streams the events of its own items of the mapped type and never the owner's, settled by a later event`, `› lists its own items of the mapped type page by page and none of the owner's, which the owner lists beside them, and lists, streams and settles none once the kind is off`.

### `plugins/reach-tombstones-own`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant write on, when the key sends `POST /items/tombstones` naming that type and its own source as `source`, the server MUST answer it as it would were that type granted write in its type map.

**Reason:** a tombstone of a natural key names the source it was written under, so the key settles only its own. A link's tombstone names no source, so the key settles none by `links` on that type (`items/tombstone-settle-grant`).

**Tests:** `compliance/connector-reach.test.ts › settles the tombstones of its own purged items of the mapped type by source and natural key, and none by link or under another source`, `› lists its own items of the mapped type page by page and none of the owner's, which the owner lists beside them, and lists, streams and settles none once the kind is off`.

### `plugins/reach-tombstones-lookup`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key sends `POST /items/lookup` naming that type and its own source as `source`, the server MUST answer `tombstones` as it would were that type granted read in its type map.

**Reason:** the connector tells an item the owner purged from one Marfa never had in the request that finds its items. Left out without a word, a tombstone reads as an item to make again.

**Tests:** `compliance/connector-reach.test.ts › looks up the tombstones of its own purged items of the mapped type by source and natural key, and none by link or under another source`.

### `plugins/reach-tombstones-lookup-other`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key sends `POST /items/lookup` naming that type and a `source` other than its own, the server MUST answer `tombstones` as an empty list.

**Reason:** the tombstones under another source tell what someone else purged. `owner_items` opens the owner's items to the key (`plugins/reach-owner-read`), and never what they left.

**Tests:** `compliance/connector-reach.test.ts › looks up the tombstones of its own purged items of the mapped type by source and natural key, and none by link or under another source`, `compliance/connector-reach-owner.test.ts › looks up none of the tombstones the owner's items leave with the choice on, where the lookup found the items`.

### `plugins/reach-tombstones-lookup-links`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key sends `POST /items/lookup` naming that type and `links`, the server MUST answer `tombstones` as an empty list.

**Reason:** a link's tombstone names no source, so the server cannot tell the key's own from the owner's.

**Tests:** `compliance/connector-reach.test.ts › looks up the tombstones of its own purged items of the mapped type by source and natural key, and none by link or under another source`.

### `plugins/reach-agreements-own`

While a plugin's connector key's mapping holds an enabled kind whose `target_type` its type map does not grant read on, when the key sends `POST /connectors/{id}/agreements`, `POST /connectors/{id}/agreements/lookup` or `GET /connectors/{id}/agreements` and an id it names or an agreement it reads is for an item of that type whose `source` is its own, the server MUST answer that item as it would were that type granted read in its type map.

**Reason:** a connector keeps an agreement for every item it syncs, its rows on a mapped type among them. Another source's items, and the owner's unless the owner opened them (`plugins/reach-owner-read`), stay skipped and left out, as `plugins/reach-target-other-source` keeps them out of every door. The mapping is read in the write that commits the agreements (`plugins/reach-committed`).

**Tests:** `compliance/connector-reach.test.ts › writes, reads, lists and clears the agreements of its own items of the mapped type, and skips the owner's`, `› skips its own items of the mapped type once the kind is off, keeps their agreements, and answers them again once it is back`, `› decides an agreement held on the writer by the mapping saved while it waited`.

### `plugins/reach-disabled`

When a saved mapping turns a kind off or moves it to another `target_type`, the server MUST answer every later write of the plugin's connector key to the former target type, other than a move `plugins/reach-former-move` takes, as `plugins/reach-target-own-source` does not hold for it.

**Tests:** `compliance/connector-reach.test.ts › refuses the target type once the kind is off or moved, and takes it again once it is back`, `› refuses to move the owner's item of its own type into the target type, an item into a type outside its reach, and its own item once the kind is off`.

### `plugins/reach-committed`

When a plugin's connector key writes an item, or writes or clears an agreement through `POST /connectors/{id}/agreements`, the server MUST decide the key's reach on the mapping and its rewrite requests as they stand in the write that commits it.

**Reason:** a mapping saved, or a rewrite request cleared, while a write waits on the writer decides that write.

**Tests:** `compliance/connector-reach.test.ts › decides a write held on the writer by the mapping saved while it waited`, `› decides an agreement held on the writer by the mapping saved while it waited`, `› decides an agreement on the former target type held on the writer by the rewrite request cleared while it waited`.

### `plugins/reach-not-in-map`

When the server answers a plugin's connector key, the server MUST answer its `type_permissions` as stored, with no entry for a mapping's target type.

**Tests:** `compliance/connector-reach.test.ts › creates, updates, tags, links, fills the table of, trashes, restores and purges its own items on its mapped target type`.

### `plugins/reach-former-read`

While a rewrite request the connector has not cleared names an enabled kind, when the plugin's connector key reads an item of a type that kind was mapped onto before (`plugins/mapping-former-target`) whose `source` is its own, on a door that `plugins/reach-read-own` or `plugins/reach-list-own` names, the server MUST answer it as `plugins/reach-read-own` and `plugins/reach-list-own` answer an item of a mapped target type.

**Reason:** the connector finds its items where the kind was mapped before so that it can move them onto the kind's target. The owner's items of the type, and another source's, stay out of reach (`plugins/reach-target-other-source`).

**Tests:** `compliance/connector-reach.test.ts › lists, reads and moves its own items back from the former target type while a rewrite is open, never the owner's or another source's, and reaches none once the request is cleared`.

### `plugins/reach-former-tombstones`

While a rewrite request the connector has not cleared names an enabled kind, when the plugin's connector key sends `POST /items/lookup` naming a type that kind was mapped onto before (`plugins/mapping-former-target`), the server MUST answer `tombstones` as `plugins/reach-tombstones-lookup`, `plugins/reach-tombstones-lookup-other` and `plugins/reach-tombstones-lookup-links` answer them on a mapped target type.

**Reason:** the owner can purge an item that waits to be moved, and the connector must not make it again on the kind's new target. It makes nothing on the type it leaves, so it settles no tombstone there (`items/tombstone-settle-grant`).

**Tests:** `compliance/connector-reach.test.ts › looks up the tombstones of its own purged items of the former target type while a rewrite is open, never another source's, and settles none`.

### `plugins/reach-former-events`

While a rewrite request the connector has not cleared names an enabled kind, when the plugin's connector key holds open `GET /events` without `copy=true`, the server MUST send it the events of a type that kind was mapped onto before as `plugins/reach-events-own` sends those of a mapped target type.

**Reason:** the owner can change, trash or purge an item that waits to be moved, and the connector carries that to its service.

**Tests:** `compliance/connector-reach.test.ts › streams the events of its own items of the former target type while a rewrite is open and never the owner's or another source's, settled by a later event`.

### `plugins/reach-former-agreements`

While a rewrite request the connector has not cleared names an enabled kind, when the plugin's connector key sends `POST /connectors/{id}/agreements`, `POST /connectors/{id}/agreements/lookup` or `GET /connectors/{id}/agreements` and an id it names or an agreement it reads is for an item of a type that kind was mapped onto before whose `source` is its own, the server MUST answer that item as `plugins/reach-agreements-own` answers an item of a mapped target type.

**Reason:** an agreement is the connector's own record, and it tells the connector how an item stands with its service, so that an item both sides agree on moves with the rest. The connector also sets and clears one there, because the owner can trash or restore an item that waits, and the connector carries that to its service. The items themselves stay as `plugins/reach-former-other-write` leaves them.

**Tests:** `compliance/connector-reach.test.ts › sets, looks up, lists and clears the agreement of its own item on the former target type while a rewrite is open, keeps it through its move, skips it once the request is cleared, and answers it again once the kind is mapped back`, `› decides an agreement on the former target type held on the writer by the rewrite request cleared while it waited`, `compliance/connector-reach-owner.test.ts › opens none of the owner's items on a former target type to an open rewrite, their agreements included, though the choice was on there and is on for another kind`.

### `plugins/reach-former-move`

While a rewrite request the connector has not cleared names an enabled kind, when the plugin's connector key sends `PATCH /items/{id}` or `POST /items/bulk` with `retype` `true`, moving an item of a type that kind was mapped onto before whose `source` is its own onto the kind's `target_type`, whatever kind wrote the item, the server MUST take the move as it would were the type the item leaves granted write in its type map.

**Reason:** a rewrite moves the connector's items of the kind onto its target, and the server never moves one itself (`plugins/rewrite-request`). The reach is per type: the server does not know which kind wrote an item, so on a type two kinds were mapped onto before, the key may move its own items onto either kind's target, and the connector, which knows each item's kind, moves each onto its own kind's target.

**Tests:** `compliance/connector-reach.test.ts › lists, reads and moves its own items back from the former target type while a rewrite is open, never the owner's or another source's, and reaches none once the request is cleared`, `› moves its own items from the former target type onto the kind's new target type and no other`, `› counts and opens under each kind the connector's own items of both kinds on a type both were mapped onto before, and moves each onto its own kind's target`.

### `plugins/reach-former-other-write`

While a plugin's connector key's type map does not grant write on a type an enabled kind was mapped onto before and no enabled kind's `target_type` is that type, the server MUST answer every write of the key to that type, other than a move `plugins/reach-former-move` takes, as `plugins/reach-target-own-source` does not hold for it.

**Reason:** the reach a rewrite opens is for moving the connector's items onto the kind's target, so the connector creates and edits nothing on the type it leaves, and moves nothing onto another type.

**Tests:** `compliance/connector-reach.test.ts › lists, reads and moves its own items back from the former target type while a rewrite is open, never the owner's or another source's, and reaches none once the request is cleared`, `› moves its own items from the former target type onto the kind's new target type and no other`.

### `plugins/reach-former-ends`

When the connector clears the last rewrite request naming a kind (`plugins/rewrite-done`), the server MUST answer every later read and write of the plugin's connector key to a type that kind was mapped onto before, and that no enabled kind's `target_type` is, as it answers a type its type map does not reach.

**Reason:** a cleared request says the move is done, so the reach it opened ends with it.

**Tests:** `compliance/connector-reach.test.ts › lists, reads and moves its own items back from the former target type while a rewrite is open, never the owner's or another source's, and reaches none once the request is cleared`, `› sets, looks up, lists and clears the agreement of its own item on the former target type while a rewrite is open, keeps it through its move, skips it once the request is cleared, and answers it again once the kind is mapped back`, `› looks up the tombstones of its own purged items of the former target type while a rewrite is open, never another source's, and settles none`.

### `plugins/reach-owner-source`

The server MUST treat an item as one of the owner's items only while no connector holds its `source`: it is not an installed plugin's connector's source, not a source a plugin's connector key claims, not the source or a claimed source of a connector registration's key, and not a source that keeps a connector's state document, an agreement, a purged link or an inbound endpoint.

**Reason:** an item written by a key, an app or an import, or under no named source, is the owner's, and an item a connector brought stays that connector's, after its plugin is removed too, until the owner clears what its source keeps (`connectors/kept-clear`).

**Tests:** `compliance/connector-reach-owner.test.ts › reads, lists, streams, writes and purges the owner's items once the choice is on, whatever key, app or import wrote them`, `› never counts as the owner's an item another connector holds, by its source, a claim or what it keeps`, `› counts as the owner's the items of a removed plugin once what its source keeps is cleared`.

### `plugins/reach-owner-write`

While a plugin's connector key's mapping holds an enabled kind with `owner_items` `true` whose `target_type` is none of its connector's kinds' own types and its type map does not grant write on, when the key writes one of the owner's items of that type (`plugins/reach-owner-source`) through any door that writes an item, the server MUST take the write as it would were that type granted write in its type map.

**Reason:** edits and deletions made at the service reach the owner's items, existing ones included, which is what the owner chose.

**Tests:** `compliance/connector-reach-owner.test.ts › reads, lists, streams, writes and purges the owner's items once the choice is on, whatever key, app or import wrote them`, `› ends the reach at once when the choice is turned off, and when the owner moves the item to another type`, `› keeps the choice through an export and a restore, refusing a line the save would refuse and leaving it out of a kind no longer two-way`.

### `plugins/reach-owner-read`

While a plugin's connector key's mapping holds an enabled kind with `owner_items` `true` whose `target_type` is none of its connector's kinds' own types and its type map does not grant read on, on every door that `plugins/reach-read-own`, `plugins/reach-list-own`, `plugins/reach-edges-own`, `plugins/reach-edges-inline`, `plugins/reach-events-own` and `plugins/reach-agreements-own` name, the server MUST answer each of the owner's items of that type (`plugins/reach-owner-source`) as it answers the key's own item of that type there.

**Reason:** a connector syncs the owner's items as it syncs its own, and every other door answers the type as its type map reaches it.

**Tests:** `compliance/connector-reach-owner.test.ts › reads, lists, streams, writes and purges the owner's items once the choice is on, whatever key, app or import wrote them`, `› reaches none of the owner's items until the owner turns the choice on`.

### `plugins/reach-owner-off`

When a saved mapping turns `owner_items` off, or turns off or moves the kind that held it, the server MUST answer every later read and write of the plugin's connector key to one of the owner's items of that type as it does where `owner_items` was never turned on, unless another enabled kind of that mapping holds it on that type.

**Tests:** `compliance/connector-reach-owner.test.ts › ends the reach at once when the choice is turned off, and when the owner moves the item to another type`, `› opens none of the owner's items on a former target type to an open rewrite, their agreements included, though the choice was on there and is on for another kind`.

### `plugins/reach-owner-per-plugin`

The server MUST decide whether a plugin's connector key reaches the owner's items of a type by that plugin's own mapping alone.

**Reason:** with two connectors mapped onto one type, each has the owner's items only where the owner turned the choice on for it.

**Tests:** `compliance/connector-reach-owner.test.ts › gives each of two connectors mapped onto one type the owner's items only by its own mapping`.

### `plugins/reach-owner-committed`

When a plugin's connector key writes one of the owner's items, the server MUST decide `owner_items` and whether a connector holds the item's source on the state the write commits.

**Tests:** `compliance/connector-reach-owner.test.ts › decides a write held on the writer by the choice saved while it waited`, `› never counts as the owner's an item another connector holds, by its source, a claim or what it keeps`.

### `plugins/reach-owner-move`

If a plugin's connector key moves one of the owner's items it writes only through `plugins/reach-owner-write` to a type that statement does not open to it, then the server MUST answer `403 type_not_permitted`.

**Reason:** an item moved onto a type the key's type map writes would stay in reach after the owner turned the choice off.

**Tests:** `compliance/connector-reach-owner.test.ts › creates no item under a source that is not its own, and moves an owner's item only where the choice opens it`.

### `plugins/reach-cells`

While a plugin's connector key's mapping opens an item to it (`plugins/reach-read-own`, `plugins/reach-owner-read`), the server MUST treat that item as one the key may read where a column of type `item` names it, in a row write, in the row reads `plugins/reach-read-own` names and in the `rows.changed` events `plugins/reach-events-own` sends.

**Reason:** a cell naming an item the key reads would otherwise be withheld from it, and refused when it writes it back (`tables/rows-item-withheld`, `tables/rows-item-missing`).

**Tests:** `compliance/connector-reach-owner.test.ts › judges a cell naming a mapped item as the key reads that item, on the write, the read and the event`, `› judges a cell naming an owner's item by the choice, on the write, the read and the event`.

## What a connector's key may remove

A connector removes what its vendor no longer holds, such as the text of a note its owner locked. An item in the bin keeps that text in its versions until a purge.

### `plugins/trash-own-source`

When a plugin's connector key that holds no permission sends `DELETE /items/{id}`, `POST /items/trash` or `POST /items/trash-named` for an item whose `source` is its own and whose type it may write, the server MUST move the item to the bin.

**Reason:** moving an item to the bin asks only write on its type, so a connector's key needs no grant to take its own item out of the person's view.

**Tests:** `compliance/connector-purge.test.ts › holds no permission, trashes its own items through every trash door, and purges them from the bin`.

### `plugins/purge-own-source`

When a plugin's connector key without `items.purge` sends `POST /items/{id}/purge` for an item in the bin that it may read and that its connector alone wrote (its `source` is the key's own, it is no conflicted copy, and the server or a key holding that source wrote its every version and every change to its tags, extension data and table rows, and made its every move between `active`, `archived` and `trashed`), whose type it may write, the server MUST purge the item.

**Reason:** the rule belongs to the key, not to a permission the owner grants: only the key a connector's host mints holds a plugin's source (`keys-and-oauth/plugin-source-held`), and an item's source never moves (`items/source-fixed`). The key purges only what its connector alone wrote, so a key minted before for the same source counts, and the server's own writes, such as enrichment, take nothing from it. A version another writer wrote is a person's work, as is a tag, extension data or a table row another writer added to the item or changed, and a conflicted copy, which always takes the original's source (`versions/copy-source`), holds the value a person's write lost; each stays in the bin until the owner purges or restores it, so a locked note the person edited in Marfa keeps its old text in the bin until then. A person who moved the item to the bin, restored it, archived it or unarchived it chose where it stays, so the key cannot undo a restore by trashing the item again and purging it. An item restored from an archive counts as written by another, because the archive does not show which writer held the source. The item must be in the bin first (`items/purge-live`), and the key's type map still decides the type (`items/purge-type-write`), so the owner narrows what it may purge as they narrow what it may write.

**Tests:** `compliance/connector-purge.test.ts › holds no permission, trashes its own items through every trash door, and purges them from the bin`, `› removes the text its earlier versions held when it purges the item`, `› refuses a purge of a conflicted copy under its source 403 forbidden naming items.purge, whoever wrote the copy, where the owner purges it`, `› refuses a purge of its own item another writer wrote a version of 403 forbidden naming items.purge, after its own writes too, where the owner purges it`, `› refuses a purge of its own item a person tagged 403 forbidden naming items.purge, where its own tag leaves it purgeable and the owner purges it`, `› refuses a purge of its own item another app wrote extension data on 403 forbidden naming items.purge, where its own extension data leaves it purgeable and the owner purges it`, `› refuses a purge of its own item a person wrote a table row on 403 forbidden naming items.purge, where its own rows leave it purgeable and the owner purges it`, `› refuses a purge of its own item a person restored from the bin 403 forbidden naming items.purge, through the restore door and a bulk action, where its own restore leaves it purgeable and the owner purges it`, `› refuses a purge of its own item a person archived and unarchived 403 forbidden naming items.purge, where its own archive and unarchive leave it purgeable and the owner purges it`, `› refuses a purge of its own item a person moved to the bin 403 forbidden naming items.purge, where its own move to the bin leaves it purgeable and the owner purges it`, `› purges an item only keys holding its source wrote, the key its host minted before included`, `› answers its purge sent again under one Idempotency-Key from the record`, `› answers its purge sent again under one Idempotency-Key from the record, on a type it reaches only through its mapping`.

### `plugins/purge-own-parts`

When the server purges an item through `plugins/purge-own-source`, the server MUST carry with it only the parts that `plugins/purge-own-source` would let the key purge on their own, leaving each other part in the bin.

**Reason:** the key purges only what its connector alone wrote. The owner's comment on the connector's item, and the connector's own part that a person edited, stay in the bin, where the owner restores or purges them.

**Tests:** `compliance/connector-purge.test.ts › leaves the owner's part of its item in the bin when it purges the item, where it takes the part while it holds items.purge`, `› leaves its own part another writer wrote a version of in the bin when it purges the item, and takes the part only it wrote`.

### `plugins/purge-own-audited`

When the server purges an item through `plugins/purge-own-source`, the server MUST record an `item.purge` audit entry against the item's id under the key that purged it.

**Reason:** the owner sees in the audit log which connector removed an item, as they see any other purge.

**Tests:** `compliance/connector-purge.test.ts › records its purge as an item.purge audit entry naming its key`.

## Rewriting existing items

### `plugins/rewrite-count`

When a caller holding `connectors.manage` sends `POST /plugins/{name}/connector/mapping/rewrite` with `dry_run` `true`, the server MUST answer `200` with `dry_run` `true`, the mapping's `version` and `kinds` holding, for each kind the request names or, with none named, each enabled kind, its `target_type` and the `count` of items outside the bin whose `source` is the connector's source on the kind's own type and on each type it was mapped onto before (`plugins/mapping-former-target`), other than its `target_type`, counted by type whatever kind wrote them, or 0 for a kind that is off, and store nothing.

**Reason:** the owner sees how many items a rewrite would move before asking for it. Items already on the target type stay where they are. The server does not know which kind wrote an item, so a type two kinds were mapped onto before counts the connector's items of both under each kind. A kind that is off writes nothing, so a rewrite moves none of its items.

**Tests:** `compliance/connector-mapping.test.ts › counts exactly the items under the connector's source that a rewrite would move onto a kind's target type, from its own type and from a type it was mapped onto before, and changes no item on a save or a rewrite`, `compliance/connector-reach.test.ts › counts and opens under each kind the connector's own items of both kinds on a type both were mapped onto before, and moves each onto its own kind's target`, `› counts nothing and moves from no type for a kind turned off`.

### `plugins/rewrite-default-off`

While no mapping has been saved and a kind's `default_mapping` gives `enabled` `false`, the server MUST treat that kind in `POST /plugins/{name}/connector/mapping/rewrite` and in `rewrites` as it treats a kind a saved mapping turns off: left out when no kind is named, with `count` 0 and no type to move from.

**Reason:** a kind that is off writes nothing, however it came to be off, so a rewrite moves none of its items.

**Tests:** `compliance/connector-mapping-choices.test.ts › counts a kind its plugin turns off as it counts one the owner saved off: left out with no kind named, and nothing to move`.

### `plugins/rewrite-request`

When a caller holding `connectors.manage` sends `POST /plugins/{name}/connector/mapping/rewrite` without `dry_run` `true`, the server MUST store a new rewrite request under a `number` higher than any it gave a rewrite request before, holding the mapping's `version`, the kinds counted as `plugins/rewrite-count` counts them and the time it was asked, and answer `200` with the counts, `dry_run` `false` and the `number`.

**Reason:** the connector rewrites its items; the server never transforms one. A number is never given again, so a connector that finishes an older request never clears a newer one.

**Tests:** `compliance/connector-mapping.test.ts › stores each rewrite request under its own number, which the connector clears one at a time, and refuses another key clearing one`.

### `plugins/rewrite-pending`

While the connector has not cleared a rewrite request, the server MUST answer it in `rewrites` in `GET /plugins/{name}/connector/mapping`, with its `number`, `version`, `kinds`, `from` holding for each of its kinds the types a rewrite moves that kind's items from (`plugins/rewrite-count`), none for a kind that is off, and `requested_at`, ordered by `number`.

**Reason:** the owner may ask again before the connector runs; each request stands until the connector carries it out. `from` tells the connector where to find the items it moves.

**Tests:** `compliance/connector-reach.test.ts › lists, reads and moves its own items back from the former target type while a rewrite is open, never the owner's or another source's, and reaches none once the request is cleared`, `compliance/connector-mapping.test.ts › stores each rewrite request under its own number, which the connector clears one at a time, and refuses another key clearing one`, `compliance/connector-reach.test.ts › counts nothing and moves from no type for a kind turned off`.

### `plugins/rewrite-unknown-kind`

If `POST /plugins/{name}/connector/mapping/rewrite` names in `kinds` a kind the plugin's `connector` does not name, or sends `dry_run` that is not a boolean or `kinds` that is not a list of text, then the server MUST answer `400 validation_error` with `details.errors` naming each `path`.

**Tests:** `compliance/connector-mapping.test.ts › stores each rewrite request under its own number, which the connector clears one at a time, and refuses another key clearing one`.

### `plugins/rewrite-permission`

If a caller without `connectors.manage` sends `POST /plugins/{name}/connector/mapping/rewrite`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`.

**Tests:** `compliance/connector-mapping.test.ts › stores each rewrite request under its own number, which the connector clears one at a time, and refuses another key clearing one`.

### `plugins/rewrite-done`

When the plugin's connector key, or local authority, sends `POST /plugins/{name}/connector/mapping/rewrite/done` with the `number` of a rewrite request the mapping holds, the server MUST clear that request alone and answer `200` with `rewrites` holding the requests still waiting; with a `number` no request holds, the same answer.

**Tests:** `compliance/connector-mapping.test.ts › stores each rewrite request under its own number, which the connector clears one at a time, and refuses another key clearing one`.

### `plugins/rewrite-done-shape`

If `POST /plugins/{name}/connector/mapping/rewrite/done` sends a body that does not hold `number` as a whole number from 1, or holds another member, then the server MUST answer `400 validation_error` with `details.errors` naming each `path`, and clear nothing.

**Tests:** `compliance/connector-mapping.test.ts › stores each rewrite request under its own number, which the connector clears one at a time, and refuses another key clearing one`.

### `plugins/rewrite-done-key`

If a caller other than the plugin's connector key or local authority sends `POST /plugins/{name}/connector/mapping/rewrite/done`, then the server MUST answer `403 forbidden` and keep the request.

**Tests:** `compliance/connector-mapping.test.ts › stores each rewrite request under its own number, which the connector clears one at a time, and refuses another key clearing one`, `› answers 404 plugin_not_found for a plugin not installed and 404 plugin_connector_not_found for one with no connector`.

### `plugins/rewrite-done-not-found`

If local authority sends `POST /plugins/{name}/connector/mapping/rewrite/done` for a name no installed plugin has, then the server MUST answer `404 plugin_not_found`, and for an installed plugin with no `connector` as `plugins/mapping-not-found` reads it, `404 plugin_connector_not_found`.

**Reason:** a plugin with no connector has no connector key, so every key is refused first (`plugins/rewrite-done-key`), and only local authority reaches the plugin.

**Tests:** `compliance/connector-mapping.test.ts › answers 404 plugin_not_found for a plugin not installed and 404 plugin_connector_not_found for one with no connector`.

## Pausing and running a connector

The owner pauses a plugin's connector, resumes it, asks it to run now, or sets how often it runs. The server stores each choice on the plugin's connector, and the connector reads it and follows it: the server never starts or stops a connector itself.

### `plugins/control-read`

When a caller holding `connectors.manage`, or the plugin's connector key, sends `GET /plugins/{name}/connector` for an installed plugin with a `connector`, the server MUST answer `200` with `plugin`, `source`, `host`, `registration` naming the registration the connector's current key holds or `null`, `paused`, `run_requested_at`, `mapping_version` as `GET /plugins/{name}/connector/mapping` gives `version`, `rewrites` holding the number of rewrite requests waiting, and `previews` holding the number of mapping previews pending, `host_sandbox` as `plugins/host-sandbox-current` gives it, `run_every_minutes` holding the interval in force, `run_every_minutes_default` holding the plugin's declared interval or 15, `run_every_minutes_set` holding the owner's choice or `null`, and `held_sources` holding every source a connector holds (`plugins/reach-owner-source`), sorted in ascending code-point order.

**Reason:** a connector checks one door each run, and an app draws the connector's page from the same answer.

**Tests:** `compliance/connector-control.test.ts › stores a pause, a resume and a run request, answering each on the connector's door and to its host`, `› answers the interval in force, the plugin's default and the owner's choice, and gives the host the interval in force`, `› lists every source a connector holds in code-point order: another connector's, a claimed one, and one a state document, an agreement, a purged link or an inbound endpoint keeps`.

### `plugins/control-read-permission`

If a caller that neither holds `connectors.manage` nor is the plugin's connector key sends `GET /plugins/{name}/connector`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`.

**Tests:** `compliance/connector-control.test.ts › answers the connector's door to its own key and not to another plugin's key or a key without connectors.manage`.

### `plugins/control-not-found`

If a caller holding `connectors.manage` sends `GET /plugins/{name}/connector` for a name no installed plugin has, then the server MUST answer `404 plugin_not_found`, and for an installed plugin with no `connector` as `plugins/mapping-not-found` reads it, `404 plugin_connector_not_found`.

**Tests:** `compliance/connector-control.test.ts › answers 404 for the door of a plugin not installed and of one with no connector`.

### `plugins/control-act-not-found`

If a caller holding `connectors.manage` sends `POST` to `/plugins/{name}/connector/pause`, `/resume`, `/run` or `/previews`, or `GET` to `/plugins/{name}/connector/previews` or `/plugins/{name}/connector/previews/{id}`, for a name no installed plugin has, then the server MUST answer `404 plugin_not_found`, and for an installed plugin with no `connector` as `plugins/mapping-not-found` reads it, `404 plugin_connector_not_found`.

**Tests:** `compliance/connector-control.test.ts › answers 404 for the door of a plugin not installed and of one with no connector`.

### `plugins/pause`

When a caller holding `connectors.manage` sends `POST /plugins/{name}/connector/pause`, the server MUST store the connector as paused and answer `200` as `plugins/control-read` gives it.

**Tests:** `compliance/connector-control.test.ts › stores a pause, a resume and a run request, answering each on the connector's door and to its host`.

### `plugins/pause-clears-run`

When the server pauses a connector, the server MUST set its `run_requested_at` to `null` in the same write.

**Reason:** a paused connector does not run, and resuming it does not start a run the owner asked for before pausing it.

**Tests:** `compliance/connector-control.test.ts › stores a pause, a resume and a run request, answering each on the connector's door and to its host`.

### `plugins/resume`

When a caller holding `connectors.manage` sends `POST /plugins/{name}/connector/resume`, the server MUST store the connector as not paused and answer `200` as `plugins/control-read` gives it.

**Tests:** `compliance/connector-control.test.ts › stores a pause, a resume and a run request, answering each on the connector's door and to its host`.

### `plugins/run-request`

When a caller holding `connectors.manage` sends `POST /plugins/{name}/connector/run` for a connector that is not paused, the server MUST store the time of the request as `run_requested_at`, replacing any earlier one, and answer `200` as `plugins/control-read` gives it.

**Reason:** the connector runs once for the request it reads, however many times the owner asked before it read it, and names that request when it reports the run (`plugins/run-cleared`).

**Tests:** `compliance/connector-control.test.ts › stores a pause, a resume and a run request, answering each on the connector's door and to its host`.

### `plugins/run-paused`

If a caller sends `POST /plugins/{name}/connector/run` for a paused connector, then the server MUST answer `409 connector_paused` and store nothing.

**Reason:** a paused connector would not follow the request, so the owner resumes it first.

**Tests:** `compliance/connector-control.test.ts › stores a pause, a resume and a run request, answering each on the connector's door and to its host`.

### `plugins/control-permission`

If a caller without `connectors.manage` sends `POST /plugins/{name}/connector/pause`, `/resume` or `/run`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`, and store nothing.

**Reason:** the connector follows the owner's choice and never sets it.

**Tests:** `compliance/connector-control.test.ts › answers the connector's door to its own key and not to another plugin's key or a key without connectors.manage`.

### `plugins/interval-set`

When a caller holding `connectors.manage` sends `PUT /plugins/{name}/connector/interval` with `every_minutes` a whole number from 5 to 1440, the server MUST store it as the owner's choice and answer `200` as `plugins/control-read` gives it.

**Reason:** a plugin declares how often its connector runs (`plugins/connector-interval`), and the owner may want it more or less often than the plugin chose.

**Tests:** `compliance/connector-control.test.ts › answers the interval in force, the plugin's default and the owner's choice, and gives the host the interval in force`.

### `plugins/interval-same`

When a caller holding `connectors.manage` sends `PUT /plugins/{name}/connector/interval` with the value already stored as the owner's choice, the server MUST answer `200` as `plugins/control-read` gives it, and record no audit entry.

**Reason:** setting what is already set changes nothing, so it is not an error.

**Tests:** `compliance/connector-control.test.ts › answers the same value set again as it stood, and records nothing for it`.

### `plugins/interval-clear`

When a caller holding `connectors.manage` sends `DELETE /plugins/{name}/connector/interval`, the server MUST remove the owner's choice and answer `200` as `plugins/control-read` gives it.

**Reason:** the interval in force is then the plugin's declared one, which follows the plugin's updates.

**Tests:** `compliance/connector-control.test.ts › answers the interval in force, the plugin's default and the owner's choice, and gives the host the interval in force`.

### `plugins/interval-invalid`

If a caller sends `PUT /plugins/{name}/connector/interval` with an `every_minutes` that is not a whole number from 5 to 1440, a `null`, a member other than `every_minutes`, or no body, then the server MUST answer `400 validation_error`, with `details.errors` naming each path when it reads a body, and store nothing.

**Reason:** clearing the choice is `DELETE`, so a `null` is refused.

**Tests:** `compliance/connector-control.test.ts › refuses 400 validation_error an interval that is not a whole number from 5 to 1440, a null, another member or no body, naming each path and storing nothing`.

### `plugins/interval-permission`

If a caller without `connectors.manage` sends `PUT` or `DELETE` to `/plugins/{name}/connector/interval`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`, and store nothing.

**Reason:** the connector follows the owner's choice and never sets it.

**Tests:** `compliance/connector-control.test.ts › answers the interval doors 403 to a key without connectors.manage and to the connector's own key, and 404 for a plugin not installed or with no connector`.

### `plugins/interval-not-found`

If a caller holding `connectors.manage` sends `PUT` or `DELETE` to `/plugins/{name}/connector/interval` for a name no installed plugin has, then the server MUST answer `404 plugin_not_found`, and for an installed plugin with no `connector` as `plugins/mapping-not-found` reads it, `404 plugin_connector_not_found`.

**Tests:** `compliance/connector-control.test.ts › answers the interval doors 403 to a key without connectors.manage and to the connector's own key, and 404 for a plugin not installed or with no connector`.

### `plugins/interval-audited`

When the server stores or clears a connector's interval, the server MUST record an audit entry with `action` `connector.interval` or `connector.interval_clear`, `resource_type` `plugin` and `resource_id` the plugin's name.

**Tests:** `compliance/connector-control.test.ts › audits setting and clearing an interval`.

### `plugins/interval-survives-update`

When `POST /plugins` takes a later version of an installed plugin, the server MUST keep the interval the owner chose for its connector.

**Tests:** `compliance/connector-control.test.ts › keeps the owner's interval through a newer version, follows a newer default where none is chosen, and drops the choice with the plugin`.

### `plugins/interval-follows-default`

While the owner has chosen no interval for a plugin's connector, the server MUST give as `run_every_minutes` the interval the installed version of the plugin declares, or 15 where it declares none.

**Reason:** a plugin that changes its declared interval in a newer version changes how often it runs for every owner who left it as it came.

**Tests:** `compliance/connector-control.test.ts › keeps the owner's interval through a newer version, follows a newer default where none is chosen, and drops the choice with the plugin`.

### `plugins/run-cleared`

When the plugin's connector key reports a run with `POST /connectors/{id}/runs` whose `run_requested_at` names the same instant as the connector's stored `run_requested_at`, the server MUST set `run_requested_at` to `null` in the same write.

**Reason:** the connector names the request it acted on, as `GET /plugins/{name}/connector` or `GET /connector-hosts/self` gave it, so only the server's own clock decides which request a run answers.

**Tests:** `compliance/connector-control.test.ts › clears a run request only when the connector's run report names it`.

### `plugins/run-kept`

If the plugin's connector key reports a run with `POST /connectors/{id}/runs` that names no `run_requested_at`, names `null`, or names an instant other than the connector's stored `run_requested_at`, then the server MUST keep the stored `run_requested_at`.

**Reason:** a run that names no request, or an earlier one, did not act on the request the owner made last, such as one made after the run started.

**Tests:** `compliance/connector-control.test.ts › clears a run request only when the connector's run report names it`, `› keeps a run request made after the connector started the run it reports`.

### `plugins/pause-writes-land`

While a plugin's connector is paused, the server MUST take the writes of its connector key as it takes them while the connector is not paused.

**Reason:** pausing is the owner's word to the connector, which stops itself, and a run under way when the owner paused finishes cleanly. `paused` holds back nothing on the server.

**Tests:** `compliance/connector-control.test.ts › takes the connector key's writes while the connector is paused`.

### `plugins/control-audited`

When the server pauses a connector, resumes it or stores a run request for it, the server MUST record an audit entry with `action` `connector.pause`, `connector.resume` or `connector.run_request`, `resource_type` `plugin` and `resource_id` the plugin's name.

**Tests:** `compliance/connector-control.test.ts › audits a pause, a resume and a run request`.

### `plugins/control-removed`

When the server removes a plugin, the server MUST remove its connector's pause, run request, interval choice and mapping previews in the same write.

**Reason:** they are the connector's working state, so installing the plugin again starts it afresh.

**Tests:** `compliance/connector-control.test.ts › removes the pause, the run request and the previews with the plugin`, `› keeps the owner's interval through a newer version, follows a newer default where none is chosen, and drops the choice with the plugin`.

## Mapping previews

An app asks how one kind would land, under the mapping in force or under a draft of the kind's entry, and the plugin's connector renders it on one of its items and answers. The server keeps the request and the connector's answer for 10 minutes and never renders a field itself.

### `plugins/preview-create`

When a caller holding `connectors.manage` sends `POST /plugins/{name}/connector/previews` with `kind` naming a kind of the plugin's `connector`, and optionally `item_id` and `mapping`, the server MUST store a pending preview and answer `201` with its `id`, `kind`, `item_id`, `mapping`, `status` `pending`, `result` `null`, `error` `null`, `created_at`, `expires_at` and `answered_at` `null`.

**Tests:** `compliance/connector-control.test.ts › stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given`.

### `plugins/preview-life`

The server MUST set a preview's `expires_at` to 10 minutes after its `created_at`.

**Reason:** a preview is for an app that waits on it; an answer nobody reads in that time is not kept.

**Tests:** `compliance/connector-control.test.ts › answers 404 connector_preview_not_found for a preview once 10 minutes have passed, and lists it no longer`.

### `plugins/preview-gone`

Where the installed plugin has a `connector` as `plugins/mapping-not-found` reads it, if a `GET`, or from the plugin's connector key or local authority a `POST`, to `/plugins/{name}/connector/previews/{id}` names a preview the plugin does not hold, or one whose `expires_at` has passed, then the server MUST answer `404 connector_preview_not_found`.

**Tests:** `compliance/connector-control.test.ts › answers 404 connector_preview_not_found for a preview once 10 minutes have passed, and lists it no longer`.

### `plugins/preview-shape`

Where the installed plugin has a `connector` as `plugins/mapping-not-found` reads it, if `POST /plugins/{name}/connector/previews` sends a body with no `kind`, a `kind` the plugin's `connector` does not name, an `item_id` that is not text, a `mapping` that is not an object, or another member, then the server MUST answer `400 validation_error` with `details.errors` naming each `path`, and store nothing.

**Tests:** `compliance/connector-control.test.ts › refuses a preview of an unknown kind, of an item outside the connector's source, and of a draft a save would refuse, naming each path`.

### `plugins/preview-item`

Where the installed plugin has a `connector` as `plugins/mapping-not-found` reads it, if `POST /plugins/{name}/connector/previews` names an `item_id` that no item whose `source` is the connector's source holds, then the server MUST answer `400 validation_error` with `details.errors` naming the path `/item_id`, and store nothing.

**Reason:** the connector renders a preview from one of its own items. The answer is the same for an item that does not exist and for one under another source, so it reveals neither.

**Tests:** `compliance/connector-control.test.ts › refuses a preview of an unknown kind, of an item outside the connector's source, and of a draft a save would refuse, naming each path`.

### `plugins/preview-draft`

Where the installed plugin has a `connector` as `plugins/mapping-not-found` reads it, if `POST /plugins/{name}/connector/previews` holds a `mapping` that `PUT /plugins/{name}/connector/mapping` would refuse as the entry of `kind`, then the server MUST answer `400 validation_error` with `details.errors` naming each fault as a save names it, its `path` under `/mapping` in place of `/kinds/<kind>`, and store nothing.

**Tests:** `compliance/connector-control.test.ts › refuses a preview of an unknown kind, of an item outside the connector's source, and of a draft a save would refuse, naming each path`, `compliance/connector-mapping.test.ts › takes a save and a preview that repeat a from the stored mapping holds, whose words the target field refuses, and refuses it once the kind is off, moved or filled from it anew`.

### `plugins/preview-draft-kept`

When `POST /plugins/{name}/connector/previews` holds a `mapping` the server takes, the server MUST store and answer it as the entry of `kind` that a save would store (`plugins/mapping-save-defaults`, `plugins/mapping-save-tags-default`, `plugins/mapping-save-fields-fill`, `plugins/mapping-save-overrides-fill` and `plugins/mapping-save-tags-fields`).

**Tests:** `compliance/connector-control.test.ts › stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given`, `› stores a draft naming another target type without fields or status overrides as a save would store it`.

### `plugins/preview-cap`

If `POST /plugins/{name}/connector/previews` finds 20 previews of the plugin whose `expires_at` has not passed, all of them `pending`, then the server MUST answer `409 connector_previews_full` with `details.limit` `20`, and store nothing.

**Reason:** every preview whose `expires_at` has not passed counts, whatever its `status`, so a plugin holds at most 20. A preview waits on the connector, which may be stopped, so the queue of a stopped connector stays small.

**Tests:** `compliance/connector-control.test.ts › refuses a new preview 409 connector_previews_full while twenty pending previews are live, and stores nothing`, `› removes the oldest answered preview to make a new one once twenty are live, and lists no more than twenty`.

### `plugins/preview-make-room`

When `POST /plugins/{name}/connector/previews` finds 20 previews of the plugin whose `expires_at` has not passed, one or more of them `ready` or `failed`, the server MUST remove the oldest of those `ready` or `failed` previews in the write that stores the new one.

**Reason:** an answer the app has already had the chance to read gives way to a new request, and a request the connector has not answered does not.

**Tests:** `compliance/connector-control.test.ts › removes the oldest answered preview to make a new one once twenty are live, and lists no more than twenty`.

### `plugins/preview-permission`

If a caller without `connectors.manage` sends `POST /plugins/{name}/connector/previews`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`, and store nothing.

**Reason:** the owner asks for a preview; the connector only answers one.

**Tests:** `compliance/connector-control.test.ts › stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given`.

### `plugins/preview-list`

When a caller holding `connectors.manage`, or the plugin's connector key, sends `GET /plugins/{name}/connector/previews`, the server MUST answer `200` with `data` listing, oldest first, each preview of the plugin whose `expires_at` has not passed and, where the query names a `status`, whose `status` it names, and `next_cursor` `null`.

**Reason:** the connector lists the pending previews each time it looks for work. A plugin holds at most 20 previews (`plugins/preview-cap`), each `result` at most 65,536 bytes (`plugins/preview-result-size`), so the listing is never paged.

**Tests:** `compliance/connector-control.test.ts › stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given`, `› removes the oldest answered preview to make a new one once twenty are live, and lists no more than twenty`.

### `plugins/preview-list-status`

If `GET /plugins/{name}/connector/previews` names a `status` other than `pending`, `ready` or `failed`, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/connector-control.test.ts › stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given`.

### `plugins/preview-read`

When a caller holding `connectors.manage`, or the plugin's connector key, sends `GET /plugins/{name}/connector/previews/{id}` naming a preview the plugin holds, the server MUST answer `200` with the preview as `plugins/preview-create` gives it, with its `status`, `result`, `error` and `answered_at` as they stand.

**Tests:** `compliance/connector-control.test.ts › stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given`.

### `plugins/preview-read-permission`

If a caller that neither holds `connectors.manage` nor is the plugin's connector key sends `GET /plugins/{name}/connector/previews` or `GET /plugins/{name}/connector/previews/{id}`, then the server MUST answer `403 forbidden` with `details.required_scope` `connectors.manage`.

**Tests:** `compliance/connector-control.test.ts › stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given`.

### `plugins/preview-answer`

When the plugin's connector key, or local authority, sends `POST /plugins/{name}/connector/previews/{id}` with `result`, of the form `plugins/preview-result-form` gives, or `error`, text of 1 to 500 characters, for a pending preview, the server MUST store it as given, set `status` to `ready` or `failed` and `answered_at` to the time of the answer, and answer `200` with the preview.

**Reason:** the connector renders the preview with the mapping and its own items, and the server keeps its answer as given.

**Tests:** `compliance/connector-control.test.ts › stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given`.

### `plugins/preview-answered`

If `POST /plugins/{name}/connector/previews/{id}` names a preview whose `status` is not `pending`, then the server MUST answer `409 connector_preview_answered` and change nothing.

**Tests:** `compliance/connector-control.test.ts › stores a preview pending, lists it to the connector's key and not to another plugin's key, and keeps the connector's answer as given`.

### `plugins/preview-answer-shape`

If `POST /plugins/{name}/connector/previews/{id}` sends a body holding neither or both of `result` and `error`, a `result` that is not an object, an `error` that is not text of 1 to 500 characters, or another member, then the server MUST answer `400 validation_error` with `details.errors` naming each `path`, and change nothing.

**Tests:** `compliance/connector-control.test.ts › refuses an answer of the wrong shape, an oversized result and an answer from another key, and changes nothing`.

### `plugins/preview-result-form`

If the `result` that `POST /plugins/{name}/connector/previews/{id}` sends holds a member other than `type`, `properties`, `title`, `tags` and `source_item`, gives as `type` other than the `target_type` of the preview's `mapping`, or of its kind in the mapping in force where its `mapping` is `null`, gives as `properties` other than an object, gives a `title` that is not text, gives `tags` that is not a list of text, or gives a `source_item` that is neither text nor `null`, then the server MUST answer `400 validation_error` with `details.errors` naming the path of each, such as `/result/type`, and change nothing.

**Reason:** an app and a connector agree on one form: the item as it would land, its target type and its fields in `properties`, with the title it would show, the tags it would land with and the `id` of the item it was rendered from, or `null` where the connector rendered it from its service. The server checks the form and never renders a field itself.

**Tests:** `compliance/connector-control.test.ts › refuses a result that is not an item of the kind's target type, naming each path, and keeps one that is`.

### `plugins/preview-result-size`

If the `result` that `POST /plugins/{name}/connector/previews/{id}` sends is longer than 65,536 bytes when written as JSON, then the server MUST answer `400 validation_error` with `details.errors` naming the path `/result`, and change nothing.

**Reason:** a preview shows the fields of one item, and the bound keeps a connector's fault from filling the database.

**Tests:** `compliance/connector-control.test.ts › refuses an answer of the wrong shape, an oversized result and an answer from another key, and changes nothing`.

### `plugins/preview-answer-key`

If a caller other than the plugin's connector key or local authority sends `POST /plugins/{name}/connector/previews/{id}`, then the server MUST answer `403 forbidden` and change nothing.

**Tests:** `compliance/connector-control.test.ts › refuses an answer of the wrong shape, an oversized result and an answer from another key, and changes nothing`, `› answers 404 for the door of a plugin not installed and of one with no connector`.

### `plugins/preview-answer-not-found`

If local authority sends `POST /plugins/{name}/connector/previews/{id}` for a name no installed plugin has, then the server MUST answer `404 plugin_not_found`, and for an installed plugin with no `connector` as `plugins/mapping-not-found` reads it, `404 plugin_connector_not_found`.

**Reason:** a plugin with no connector has no connector key, so every key is refused first (`plugins/preview-answer-key`), and only local authority reaches the plugin.

**Tests:** `compliance/connector-control.test.ts › answers 404 for the door of a plugin not installed and of one with no connector`.
