# MCP

The MCP endpoint, `/mcp`, serves Marfa's tools to an agent over Streamable HTTP. A request carries an API key or an app's access token as a Bearer credential, and every tool call is a call to the API with that credential. The tools are `marfa_overview`, `marfa_find`, `marfa_get`, `marfa_read_rows`, `marfa_create`, `marfa_update`, `marfa_write_rows` and `marfa_delete`.

It also serves the tools that shape what the instance holds: `marfa_save_type`, `marfa_save_view`, `marfa_move_items`, `marfa_bulk_save`, `marfa_import`, `marfa_transfer` and `marfa_export`.

A second endpoint, `/mcp/admin`, is for running the instance. It serves the tools of `/mcp`, `marfa_sources` and `marfa_name_source`, and adds `marfa_health`, `marfa_audit`, the key and webhook tools, and the owner's tasks that `mcp/tools-for-admin` names. Unless a statement names an endpoint, it holds at both.

## An item's addresses

### `mcp/item-web-url`

When an MCP tool answers an item or a summary of an item, the server MUST include `web_url` and `app_url` on it.

**Tests:** `compliance/item-links.test.ts › answers web_url and app_url from an MCP tool that returns an item`.

## Who may call it

The challenges an MCP client signs in and steps up from are stated with the server's other resources, in `keys-and-oauth/mcp-challenge-credential` and `keys-and-oauth/mcp-challenge-scope`.

### `mcp/foreign-origin`

If a request to `/mcp` carries an `Origin` header naming neither the instance's own origin nor an origin the owner approved, then the server MUST answer `403 forbidden`.

**Reason:** a page on another site must not drive the tools with a credential it holds, which the MCP transport asks a server to prevent.

**Tests:** `compliance/mcp.test.ts › refuses a request from an origin the owner did not approve with 403, where the server's own origin is served`.

### `mcp/post-only`

If a `GET` or `DELETE` request reaches an MCP endpoint, then the server MUST answer `405` with an `Allow` header of `POST`.

**Reason:** the endpoint keeps no session and no stream, so there is nothing for either method to open or end, and MCP's transport asks a server that serves no stream from `GET` to say so with `405`.

**Tests:** `compliance/mcp.test.ts › answers a GET or DELETE to an MCP endpoint 405 with Allow POST, to a caller with a credential and to one without`.

## Protocol revisions

### `mcp/stateless-revision-no-initialize`

When a client of MCP revision 2026-07-28 calls `/mcp`, the server MUST serve its discovery and its tool calls without an `initialize` handshake.

**Tests:** `compliance/mcp.test.ts › serves a client of revision 2026-07-28 without an initialize handshake`.

### `mcp/initialize-revision-same-tools`

When a client of MCP revision 2025-11-25 opens with `initialize`, the server MUST serve it the tools it serves a client of revision 2026-07-28 with the same credential.

**Reason:** clients move to a new revision at their own pace.

**Tests:** `compliance/mcp.test.ts › serves a client of revision 2025-11-25 that opens with initialize the same tools`.

### `mcp/no-listen`

When a client calls `subscriptions/listen` on `/mcp`, the server MUST answer in a JSON body, not a stream, with the JSON-RPC error `-32601`.

**Reason:** the endpoint keeps no session and no stream between requests, so a listen held open would only hold a connection.

**Tests:** `compliance/mcp.test.ts › answers subscriptions/listen with method not found and opens no stream`.

## The tools a credential is offered

### `mcp/tools-for-writer`

While a credential's type map grants `write` on at least one type, the server MUST list `marfa_overview`, `marfa_find`, `marfa_get`, `marfa_read_rows`, `marfa_export`, `marfa_transfer`, `marfa_create`, `marfa_update`, `marfa_write_rows`, `marfa_delete`, `marfa_bulk_save`, `marfa_move_items` and `marfa_import` to it.

**Tests:** `compliance/mcp.test.ts › lists the tools that read and write items to a credential that writes a type`, `› lists each tool at /mcp to a credential that holds only the one thing it needs`.

### `mcp/tools-for-reader`

While a credential's type map grants `read` on at least one type and `write` on none, the server MUST list, of the tools `mcp/tools-for-writer` names, only `marfa_overview`, `marfa_find`, `marfa_get`, `marfa_read_rows`, `marfa_export` and `marfa_transfer` to it.

**Reason:** a tool the credential can never use costs the agent's context and invites calls that fail.

**Tests:** `compliance/mcp.test.ts › lists only the tools that read items, marfa_export and marfa_transfer to a credential that only reads`, `› lists each tool at /mcp to a credential that holds only the one thing it needs`.

### `mcp/tools-for-type-saver`

The server MUST list `marfa_save_type` to a credential if and only if the credential's metadata map grants `write` on `types` or it holds `schema.write`.

**Reason:** registering a type and adding an optional field to one need only `metadata.types:write` (`types/evolve-free`), so an agent can start keeping something new without the power to remove what exists.

**Tests:** `compliance/mcp.test.ts › lists each tool at /mcp to a credential that holds only the one thing it needs`, `compliance/approval-screens.test.ts › serves an app that names no scope the tools at /mcp that work on its content, and neither marfa_save_type nor marfa_save_view`.

### `mcp/tools-for-view-writer`

The server MUST list `marfa_save_view` to a credential if and only if the credential's type map grants `write` on `system.view`.

**Tests:** `compliance/mcp.test.ts › lists each tool at /mcp to a credential that holds only the one thing it needs`, `compliance/approval-screens.test.ts › serves an app that names no scope the tools at /mcp that work on its content, and neither marfa_save_type nor marfa_save_view`.

### `mcp/tools-for-maintainer`

While a credential holds `instance.maintain`, the server MUST list `marfa_transfer` to it, whatever its type map reaches.

**Reason:** it may list and cancel the transfers of other credentials (`mcp/transfer-maintainer-cancels`).

**Tests:** `compliance/mcp-transfers.test.ts › lets a credential that maintains the instance and reaches no type list and cancel another's transfer, and read or confirm none`.

### `mcp/tools-for-no-type`

While a credential's type map grants no type, its metadata map does not grant `write` on `types`, and it holds neither `schema.write` nor `instance.maintain`, the server MUST NOT declare the `tools` capability to it at `/mcp`.

**Reason:** every tool at `/mcp` needs a type the credential reaches, except `marfa_save_type` (`mcp/tools-for-type-saver`) and `marfa_transfer` (`mcp/tools-for-maintainer`), so this credential can use none of them. `/mcp/admin` offers it what `mcp/tools-for-admin` says.

**Tests:** `compliance/mcp.test.ts › offers no tools at /mcp to a credential that reaches no type and holds no permission a tool there needs`.

### `mcp/tools-for-admin`

When a credential calls `/mcp/admin`, the server MUST list to it the tools `/mcp` lists it, `marfa_sources` and `marfa_name_source`, with `marfa_health` while it holds `instance.read` or `connectors.manage`, `marfa_audit` while it holds `audit.read`, `marfa_keys`, `marfa_manage_key` and `marfa_revoke_key` while it holds `keys.mint` or `keys.manage`, `marfa_webhooks` and `marfa_manage_webhook` while it holds `webhooks.manage`, `marfa_settings` and `marfa_change_settings` while it holds `config.manage`, `marfa_trash` and `marfa_purge` while it holds `items.purge`, `marfa_apps`, `marfa_narrow_app` and `marfa_app_data` while it holds `grants.manage`, `marfa_end_sign_in` while it holds `sign_ins.manage` or `grants.manage`, `marfa_backups`, `marfa_take_backup`, `marfa_adopt_backup_folder` and `marfa_restore_backup` while it holds `backups.manage`, `marfa_maintain` and `marfa_update_server` while it holds `instance.maintain`, `marfa_connectors`, `marfa_make_endpoint`, `marfa_delete_connector` and `marfa_retire_endpoint` while it holds `connectors.manage`, `marfa_files` and `marfa_remove_file_copy` while it holds `blobs.manage`, and `marfa_sign_ins` and `marfa_rename_sign_in` while it holds `sign_ins.manage`.

**Reason:** a credential that holds a permission can do the owner task it opens through the API, so an agent holding it does the same from MCP, except for the tasks `mcp/tools-withheld` names.

**Tests:** `compliance/mcp.test.ts › lists each admin tool at /mcp/admin only to a credential that holds its permission`, `› lists every admin tool at /mcp/admin to a credential that holds every permission and reaches no type`, `› lists each admin tool at /mcp/admin to a credential that holds only one of the permissions that opens it`, `› lists every tool at /mcp to a credential that may use each, and the same tools with the source tools at /mcp/admin`.

### `mcp/health-instance-read`

While a credential holds `instance.read`, the server MUST add to the answer of `marfa_health` what needs the owner's attention, the housekeeping jobs, the metrics, the file storage diagnostics, whether a newer server is available, and the status of the bulk job a `job_id` names.

**Reason:** these are the reads `instance.read` opens at the API, so the tool answers what the credential may read there. The settings and their values are read with `marfa_settings`.

**Tests:** `compliance/owner-tasks.test.ts › adds what instance.read opens to the health tool, and only for a credential that holds it`.

### `mcp/health-parts`

If the server cannot read one part of the answer to `marfa_health`, then the server MUST answer every other part it read and name the part it could not read, with its error code, in `unread`.

**Reason:** a bulk job that does not exist, or one part that fails, says nothing about the rest, and a down instance is when health matters most.

**Tests:** `compliance/owner-tasks.test.ts › answers each part of the health tool on its own, so a bulk job it cannot read leaves the others`, `› adds what instance.read opens to the health tool, and only for a credential that holds it`.

### `mcp/connector-runs`

When `marfa_connectors` is called with an `id`, the server MUST answer the connector's runs as `GET /connectors/{id}/runs` lists them.

**Tests:** `compliance/owner-tasks.test.ts › lists a connector with its runs and makes an endpoint for it, refusing as the API does`, `› pages a connector's runs that do not fit one answer, each page continuing where the last stopped`.

### `mcp/connector-metadata-once`

When `marfa_connectors` is called with an `id` and a `runs_cursor`, the server MUST answer the runs without the connector and its endpoints.

**Reason:** the connector and its endpoints are the same on every page, and repeating them on each page spends the room the runs need.

**Tests:** `compliance/owner-tasks.test.ts › answers a connector's metadata with its first page of runs only, so every page of a connector with many declared types stays within the budget`.

### `mcp/connector-types-fit`

If the types a connector declares do not fit the first answer of `marfa_connectors` for its `id`, then the server MUST answer the declared types that fit, in the order the connector holds them, and the number it left out in `read_only_types_left_out`.

**Reason:** a connector may declare a thousand types, and the answer must stay within what a client hands to the model whole; `GET /connectors/{id}` lists every one.

**Tests:** `compliance/owner-tasks.test.ts › answers a connector's metadata with its first page of runs only, so every page of a connector with many declared types stays within the budget`.

### `mcp/page-continues`

When `marfa_trash` or `marfa_connectors` answers a page of rows, the server MUST answer a cursor that continues right after the last row the answer holds if and only if another row follows that row.

**Reason:** an agent reads a long list a page at a time, and a page cut short without its cursor loses the rest of the list.

**Tests:** `compliance/owner-tasks.test.ts › pages a connector's runs that do not fit one answer, each page continuing where the last stopped`, `› pages the trash that does not fit one answer, each page continuing where the last stopped`.

### `mcp/page-fits`

If the rows of a page that `marfa_trash` or `marfa_connectors` answers do not all fit one answer, then the server MUST answer fewer rows, except that a single row that alone exceeds the room is answered alone.

**Reason:** the answer stays within what a client hands to the model whole, and a page always holds a row, so the cursor advances past a row too long to share a page.

**Tests:** `compliance/owner-tasks.test.ts › pages a connector's runs that do not fit one answer, each page continuing where the last stopped`, `› pages the trash that does not fit one answer, each page continuing where the last stopped`.

### `mcp/tools-withheld`

The server MUST NOT list at any MCP endpoint a tool that claims the instance, recovers a lost password, chooses or changes the owner's password, adds a passkey, exports the instance or restores an archive the caller sends.

**Reason:** `marfa_export` writes items or rows as a file and is not a tool that exports the instance. Claiming happens in the sign-in page an MCP client opens, and recovering a lost password starts where the server runs. A password chosen through a tool would pass through the model, so the owner chooses it on the server's page that `marfa_sign_ins` names, or with `marfa owner password`, which asks for it with no echo. Adding a passkey needs the browser's passkey sheet, on that same page. An archive does not fit in a tool's answer or its arguments: `marfa_take_backup` makes a copy from MCP and `marfa_restore_backup` restores one by name, while `marfa export` and `GET /export` stream an archive out and `POST /restore` takes one in.

**Tests:** `compliance/mcp.test.ts › lists every admin tool at /mcp/admin to a credential that holds every permission and reaches no type`, `› lists every tool at /mcp to a credential that may use each, and the same tools with the source tools at /mcp/admin`.

### `mcp/sign-ins-owner-page`

When `marfa_sign_ins` answers, the server MUST answer as `owner_page` the address, at the sign-in address, of the page where the owner adds a passkey and changes the password.

**Reason:** neither act is a tool (`mcp/tools-withheld`), so the agent gives the person the page instead.

**Tests:** `compliance/mcp.test.ts › names the page where the owner adds a passkey or changes the password in the sign-ins tool, and that page answers`.

### `mcp/settings-revision`

When a `marfa_change_settings` call names `enforcement_revision`, the server MUST hold the change to it as `PATCH /config` holds one (`instance/config-revision-stale`).

**Reason:** an agent composes the three levers from what `marfa_settings` answered earlier, which another write may have changed.

**Tests:** `compliance/enforcement-writes.test.ts › holds the settings tool to the revision it is sent`.

### `mcp/settings-step-up-withheld`

If a `marfa_change_settings` call names `sign_in_address`, then the server MUST answer the call, whatever the credential, with the tool error code `not_offered_over_mcp` and a message that names `marfa config set sign_in_address`.

**Reason:** moving the sign-in address ends every browser sign-in and every app's sign-in, the calling agent's own connection included, and a passkey belongs to the address it was made at. The owner moves it from the command line or from an app, then signs in again at the new address. `not_offered_over_mcp` says that no credential or sign-in makes the call pass, so the agent gives the person the command instead of retrying.

**Tests:** `compliance/mcp-step-up.test.ts › refuses sign_in_address to an app whose owner signed in just now with not_offered_over_mcp and the command that moves it, and changes nothing`, `compliance/owner-tasks.test.ts › refuses a key each setting that needs a recent sign-in in the settings tool with app_sign_in_required, as the API does, and changes nothing, where a setting that is not one changes`.

### `mcp/settings-step-up-unchanged`

If a `marfa_change_settings` call names `sign_in_address`, then the server MUST NOT change any setting.

**Tests:** `compliance/mcp-step-up.test.ts › refuses sign_in_address to an app whose owner signed in just now with not_offered_over_mcp and the command that moves it, and changes nothing`.

### `mcp/settings-step-up-recent`

When an app's access token whose browser session began within the recent sign-in window of `keys-and-oauth/step-up-recent` calls `marfa_change_settings` to change `allow_private_addresses`, `backup_path` or an `object_store_` setting other than `object_store_secret_access_key`, the server MUST make the change as `PATCH /config` makes it.

**Reason:** the tool is another door to `PATCH /config`, so the same credential may do through it what it may do there.

**Tests:** `compliance/mcp-step-up.test.ts › changes allow_private_addresses and backup_path for an app whose owner signed in within the recent sign-in window`.

### `mcp/settings-step-up-refused`

If an app's access token whose browser session began more than 900 seconds before the call calls `marfa_change_settings` to change `allow_private_addresses`, `backup_path` or an `object_store_` setting other than `object_store_secret_access_key`, then the server MUST answer the tool error code `insufficient_user_authentication` with `details.max_age` set to `900`, and write nothing but the app's own consent mark of `mcp/settings-step-up-renewal`.

**Reason:** the tool answers inside a successful MCP response, so the refusal is a tool error rather than the `401` challenge of `keys-and-oauth/step-up-challenge`, and the agent asks the person to sign in to this app's connection again (re-authenticate it, not only reconnect, which reuses the stored sign-in).

**Tests:** `compliance/mcp-step-up.test.ts › refuses an app whose owner signed in longer ago than the recent sign-in window with insufficient_user_authentication and max_age, as the API does, and changes nothing`.

### `mcp/settings-step-up-key`

If an API key calls `marfa_change_settings` to change `allow_private_addresses`, `backup_path` or an `object_store_` setting other than `object_store_secret_access_key`, then the server MUST answer the tool error code `app_sign_in_required` and change no setting.

**Reason:** a key has no sign-in to renew (`keys-and-oauth/step-up-key-refused`).

**Tests:** `compliance/owner-tasks.test.ts › refuses a key each setting that needs a recent sign-in in the settings tool with app_sign_in_required, as the API does, and changes nothing, where a setting that is not one changes`.

### `mcp/settings-step-up-renewal`

When `marfa_change_settings`, `marfa_save_type` or `marfa_restore_backup` refuses with `insufficient_user_authentication` an app's access token whose browser session began at or after the time the app's consent already asks a browser session to begin after, or an app whose consent asks for no such time, the server MUST send to sign in again, before it issues a code or approves a device code for that app while the app's grant has not ended since the refusal, any browser session that began before the refusal.

**Reason:** an MCP client cannot send the person through the authorization endpoint with `max_age`, so the app's own next authorization asks for the new sign-in instead, and the token that follows passes. Only the end of the app's grant clears the mark (`mcp/settings-step-up-renewal-ended`): a browser session begun after the refusal satisfies it at every endpoint. The check is made when the code is issued, so a consent page opened before the refusal also asks.

**Tests:** `compliance/mcp-step-up.test.ts › sends the browser to sign in again when the refused app reconnects, and the token it then gets changes the setting`, `› sends the browser to sign in again before it approves a device code for the refused app, and the token the code then issues changes the setting`, `› sends the browser to sign in again when a consent page opened before the refusal is approved, and issues the code after a new sign-in`, `› sends the browser to sign in again when an app refused guidance reconnects, and the token it then gets saves the guidance`.

### `mcp/settings-step-up-renewal-kept`

If `marfa_change_settings`, `marfa_save_type` or `marfa_restore_backup` refuses with `insufficient_user_authentication` an app's access token whose browser session began before the time the app's consent already asks a browser session to begin after, then the server MUST leave that time as it is.

**Reason:** a retry by a token from before the person signed in again would otherwise move the time past the new sign-in, and the new connection would be sent to sign in again without end.

**Tests:** `compliance/mcp-step-up.test.ts › keeps the renewal where it was when a token from the older sign-in is refused again after the person signed in again`, `› keeps the renewal where it was when marfa_save_type refuses a token from the older sign-in again after the person signed in again`.

### `mcp/settings-step-up-refresh`

While an app's consent asks a browser session to begin after a time (`mcp/settings-step-up-renewal`), if the app presents a refresh token whose browser session began before that time, then the server MUST refuse the refresh with `invalid_grant`.

**Reason:** a client's reconnect refreshes the stored sign-in rather than asking for a new one, so the refusal sends it to a full authorization, which asks the person to sign in. The refusal covers every refresh token of the app, whatever resource it names; one from a sign-in at or after that time refreshes as before.

**Tests:** `compliance/mcp-step-up.test.ts › refuses with invalid_grant a refresh of a sign-in older than the refusal, and refreshes a token from a new sign-in`.

### `mcp/settings-step-up-renewal-ended`

When the person approves again an app whose grant ended after `marfa_change_settings`, `marfa_save_type` or `marfa_restore_backup` refused it with `insufficient_user_authentication`, the server MUST NOT refuse under `mcp/settings-step-up-refresh` the refresh of a token that approval issued, whenever the browser session that approved it began.

**Reason:** ending the grant ends every token chain the refusal's time exists to stop, and a token whose browser session is not recent is still refused the settings and the guidance changes that need one (`mcp/settings-step-up-refused`, `mcp/save-type-guidance-step-up`).

**Tests:** `compliance/mcp-step-up.test.ts › forgets the renewal when the person removes the app, so the app approved again from the older browser refreshes`.

### `mcp/settings-step-up-renewal-own`

When `marfa_change_settings`, `marfa_save_type` or `marfa_restore_backup` refuses an app with `insufficient_user_authentication`, the server MUST answer another app's authorization as it would have before the refusal.

**Reason:** the refusal marks only the calling app's own consent.

**Tests:** `compliance/mcp-step-up.test.ts › sends the browser to sign in again when the refused app reconnects, and the token it then gets changes the setting`, `› marks only the app marfa_save_type refused, so another app's older browser still gets a code`.

### `mcp/open-world-hint`

When the server lists its tools, the server MUST annotate `marfa_create`, `marfa_manage_webhook`, `marfa_take_backup`, `marfa_restore_backup`, `marfa_maintain`, `marfa_change_settings`, `marfa_update_server` and `marfa_remove_file_copy` with `openWorldHint` `true` and every other tool with `openWorldHint` `false`.

**Reason:** `marfa_create` fetches a file from a web address the agent gives it, `marfa_manage_webhook` has the instance send events to one, `marfa_take_backup` can upload a backup to an object store, `marfa_restore_backup` can read one from it, `marfa_remove_file_copy` asks the other stores for their copies and can delete one from an object store, `marfa_maintain` can send the heartbeat, `marfa_change_settings` can set where errors are sent, and `marfa_update_server` downloads a release; a client asks the person differently before a tool that reaches outside the instance.

**Tests:** `compliance/mcp.test.ts › marks marfa_create as reaching outside the instance and no other tool`, `› marks each tool that can send something outside the instance as reaching outside it, and no other tool`.

### `mcp/hints-four`

When the server lists a tool, the server MUST annotate it with `readOnlyHint`, `destructiveHint`, `idempotentHint` and `openWorldHint`, each `true` or `false`.

**Reason:** a client that finds a hint missing assumes the cautious default for it, which for a tool that only reads asks the person before every read.

**Tests:** `compliance/mcp.test.ts › annotates every tool with the four hints its kind of tool gives it`.

### `mcp/hints-read-only`

When the server lists `marfa_overview`, `marfa_find`, `marfa_get`, `marfa_read_rows`, `marfa_sources`, `marfa_health`, `marfa_audit`, `marfa_keys`, `marfa_webhooks`, `marfa_settings`, `marfa_trash`, `marfa_apps`, `marfa_backups`, `marfa_connectors`, `marfa_files` or `marfa_sign_ins`, the server MUST annotate it with `readOnlyHint` `true`, `destructiveHint` `false` and `idempotentHint` `true`.

**Tests:** `compliance/mcp.test.ts › annotates every tool with the four hints its kind of tool gives it`.

### `mcp/hints-destructive`

When the server lists `marfa_delete`, `marfa_update`, `marfa_write_rows`, `marfa_save_type`, `marfa_save_view`, `marfa_bulk_save`, `marfa_move_items`, `marfa_transfer`, `marfa_manage_key`, `marfa_revoke_key`, `marfa_manage_webhook`, `marfa_purge`, `marfa_narrow_app`, `marfa_app_data`, `marfa_end_sign_in`, `marfa_maintain`, `marfa_update_server`, `marfa_delete_connector`, `marfa_retire_endpoint`, `marfa_remove_file_copy`, `marfa_adopt_backup_folder` or `marfa_restore_backup`, the server MUST annotate it with `readOnlyHint` `false`, `destructiveHint` `true` and `idempotentHint` `false`.

**Reason:** each can remove, end, replace or overwrite what exists, so a client asks the person first. `marfa_transfer` confirms an import, which can overwrite the values of items and rows it matches. A restore changes nothing the instance holds, but it adds a whole instance's data that cannot be taken back out as one.

**Tests:** `compliance/mcp.test.ts › annotates every tool with the four hints its kind of tool gives it`.

### `mcp/hints-additive`

When the server lists `marfa_create`, `marfa_import`, `marfa_export`, `marfa_take_backup` or `marfa_make_endpoint`, the server MUST annotate it with `readOnlyHint` `false`, `destructiveHint` `false` and `idempotentHint` `false`.

**Reason:** each adds something and changes nothing that exists, and a second call adds another. `marfa_import` only previews: it saves no item, and the person agrees before `marfa_transfer` writes.

**Tests:** `compliance/mcp.test.ts › annotates every tool with the four hints its kind of tool gives it`.

### `mcp/hints-idempotent`

When the server lists `marfa_name_source` or `marfa_rename_sign_in`, the server MUST annotate it with `readOnlyHint` `false`, `destructiveHint` `false` and `idempotentHint` `true`.

**Reason:** each sets a name, so the same call again changes nothing more.

**Tests:** `compliance/mcp.test.ts › annotates every tool with the four hints its kind of tool gives it`.

### `mcp/hints-settings`

When the server lists `marfa_change_settings`, the server MUST annotate it with `readOnlyHint` `false`, `destructiveHint` `true` and `idempotentHint` `true`.

**Reason:** a setting can make the server remove data or send it elsewhere, such as a shorter `trash_retention_days` that has the next trash job delete items for good, or a new place for backups and files, so a client asks the person first; and the same call again changes nothing more.

**Tests:** `compliance/mcp.test.ts › annotates every tool with the four hints its kind of tool gives it`.

### `mcp/instructions-per-endpoint`

When a client starts a session at `/mcp` or `/mcp/admin`, the server MUST answer `instructions` of at most 512 characters that name only tools that endpoint serves.

**Reason:** a client may cut longer instructions, and a tool named that the endpoint never lists sends the agent to call what does not exist there.

**Tests:** `compliance/mcp.test.ts › gives each endpoint instructions of at most 512 characters that name the docs site and only tools it lists`.

### `mcp/instructions-docs`

When a client starts a session at `/mcp` or `/mcp/admin`, the server MUST answer `instructions` that name `https://docs.marfa.so`.

**Reason:** an agent that needs to know how Marfa works reads it there, since no tool answers from the documentation.

**Tests:** `compliance/mcp.test.ts › gives each endpoint instructions of at most 512 characters that name the docs site and only tools it lists`.

### `mcp/instructions-new-type`

When a client starts a session at `/mcp`, the server MUST answer `instructions` that say to make a type with `marfa_save_type` when no type fits what the person wants to track.

**Tests:** `compliance/mcp.test.ts › gives each endpoint instructions of at most 512 characters that name the docs site and only tools it lists`.

### `mcp/instructions-new-type-unlisted`

When a client starts a session at `/mcp`, the server MUST answer `instructions` that say the person needs to sign in to the connection again when `marfa_save_type` isn't listed.

**Reason:** a connection approved without the access to add a type isn't listed the tool, and a call to it is answered as any unlisted tool (`mcp/unlisted-tool`), so nothing else sends the person to sign in again.

**Tests:** `compliance/mcp.test.ts › gives each endpoint instructions of at most 512 characters that name the docs site and only tools it lists`.

### `mcp/instructions-admin-confirm`

When a client starts a session at `/mcp/admin`, the server MUST answer `instructions` that say the tools that remove, end, replace, restore or restart something preview first and act only once the person agrees.

**Tests:** `compliance/mcp.test.ts › gives each endpoint instructions of at most 512 characters that name the docs site and only tools it lists`.

## Reading a type before saving

### `mcp/overview-one-type`

When `marfa_overview` is called with `type` set to a string, the server MUST answer `type` holding that type.

**Tests:** `compliance/mcp-type-guidance.test.ts › returns one type for a string and the asked types, in order, for an array`.

### `mcp/overview-several-types`

When `marfa_overview` is called with `type` set to an array of 1 to 20 distinct type ids and at least one names a type, the server MUST answer `types` holding those types in the order asked.

**Tests:** `compliance/mcp-type-guidance.test.ts › returns one type for a string and the asked types, in order, for an array`.

### `mcp/overview-types-unknown`

When `marfa_overview` is called with `type` set to an array and at least one id names a type, the server MUST answer `unknown` as the ids that are not types, in the order asked, and omit `unknown` when every id is a type.

**Tests:** `compliance/mcp-type-guidance.test.ts › returns one type for a string and the asked types, in order, for an array`.

### `mcp/overview-types-unreadable`

When `marfa_overview` is called with `type` set to an array, at least one asked type reads and another asked type's stored definition does not read, the server MUST answer the types that read in `types` and the others' ids in `unreadable`.

**Reason:** one damaged type would otherwise hide every other type the agent asked for.

**Tests:** `compliance/mcp-type-guidance.test.ts › answers the types that read and lists a type whose definition does not read as unreadable`.

### `mcp/overview-types-none`

If `marfa_overview` is called with `type` set to an array of type ids of which none is a type, then the server MUST answer `type_not_found`.

**Tests:** `compliance/mcp-type-guidance.test.ts › answers type_not_found when no asked id is a type, matching one id sent as a string`.

### `mcp/overview-types-none-message`

If `marfa_overview` is called with `type` set to an array holding one id that is not a type, then the server MUST answer the message that the same id sent as a string receives.

**Tests:** `compliance/mcp-type-guidance.test.ts › answers type_not_found when no asked id is a type, matching one id sent as a string`.

### `mcp/overview-type-refused`

If `marfa_overview` is called with `type` set to an empty array, an array of more than 20 ids, an array with a repeated id, or an array holding a value that is not a string, then the server MUST answer a tool error carrying `validation_error` whose message names `type`.

**Tests:** `compliance/mcp-type-guidance.test.ts › refuses an empty, over-long, repeated or non-string type array, naming type`.

### `mcp/overview-type-guidance`

When `marfa_overview` answers a type, the server MUST include that type's own `guidance` when it has any and `ancestor_guidance` as `type` and `guidance` pairs, nearest ancestor first, when an ancestor has any, and omit each of those keys when it would be empty.

**Tests:** `compliance/mcp-type-guidance.test.ts › returns shipped guidance, ancestor guidance on a child, and neither key when a type has none`.

### `mcp/overview-type-creatable`

When `marfa_overview` answers a type, the server MUST include `creatable` only when it is `false` (`types/creatable-listed`).

**Reason:** an agent reads a type before saving an item of it, and most types are creatable.

**Tests:** `compliance/type-creatable.test.ts › is named by marfa_overview on a type that is not creatable, and left out otherwise`.

### `mcp/overview-status-words`

When `marfa_overview` answers a type whose status field has a word with a description, the server MUST include that description on the word.

**Tests:** `compliance/mcp-type-guidance.test.ts › keeps a status word's description on the type it returns`.

### `mcp/overview-hidden-type`

When `marfa_overview` is called with `type` naming an existing `app.*` type, the server MUST answer that type as it answers any other existing type id.

**Tests:** `compliance/mcp-type-guidance.test.ts › returns an existing app type and lists a missing id as unknown`.

### `mcp/save-type-guidance`

When `marfa_save_type` is called with `guidance` set to text, on register or on change, the server MUST store that guidance on the type.

**Tests:** `compliance/mcp-type-guidance.test.ts › stores guidance on register and on change, removes it for an empty string, and leaves it when the call omits it`, `compliance/mcp-step-up.test.ts › saves guidance through marfa_save_type for an app whose owner signed in within the recent sign-in window`.

### `mcp/save-type-guidance-unasked`

When the server lists `marfa_save_type`, the server MUST answer a `description` that says to leave `guidance` out unless the person asks for it.

**Reason:** guidance needs `schema.write` and, for an app, a recent sign-in, so an agent that adds it to an ordinary new type is refused.

**Tests:** `compliance/mcp-type-guidance.test.ts › tells an agent to leave guidance out unless the person asks for it`.

### `mcp/save-type-guidance-clear`

When `marfa_save_type` changes a type with `guidance` set to an empty string, the server MUST remove the type's guidance.

**Tests:** `compliance/mcp-type-guidance.test.ts › stores guidance on register and on change, removes it for an empty string, and leaves it when the call omits it`.

### `mcp/save-type-guidance-kept`

When `marfa_save_type` changes a type and the call omits `guidance`, the server MUST keep the type's stored guidance.

**Tests:** `compliance/mcp-type-guidance.test.ts › stores guidance on register and on change, removes it for an empty string, and leaves it when the call omits it`.

### `mcp/save-type-guidance-length`

If `marfa_save_type` is called with `guidance` longer than 1,000 characters, then the server MUST answer a tool error carrying `validation_error` whose message names `guidance`.

**Tests:** `compliance/mcp-type-guidance.test.ts › refuses guidance of 1,001 characters, naming guidance, and stores 1,000`.

### `mcp/save-type-guidance-scope`

If `marfa_save_type` sends `guidance` that adds, changes or removes guidance and the credential lacks `schema.write`, then the server MUST refuse the call as the type door refuses that change.

**Tests:** `compliance/mcp-type-guidance.test.ts › refuses guidance from a key without schema.write, and the same key registers the type without it`.

### `mcp/save-type-guidance-app-made`

If `marfa_save_type` is called by a key that may not write guidance under `types/guidance-app-made` or `types/guidance-unknown-maker`, with `guidance` that would add, change or remove a type's guidance, then the server MUST answer a tool error carrying `forbidden` and keep the type as it was, on register and on change.

**Reason:** a key has no sign-in to renew, so only a key the owner made writes guidance.

**Tests:** `compliance/mcp-type-guidance.test.ts › refuses guidance from a key an app made, on register and on change, and keeps the type`.

### `mcp/save-type-guidance-step-up`

If an app's access token that holds `schema.write` and write on the type and on each non-platform parent the call names, and whose browser session began more than 900 seconds before the call, calls `marfa_save_type` with `guidance` that would add, change or remove a type's guidance, then the server MUST answer the tool error code `insufficient_user_authentication` with `details.max_age` set to `900`, and write nothing but the app's own consent mark of `mcp/settings-step-up-renewal`.

**Reason:** agents read guidance as instructions, so a person decides what it says, and a recent sign-in proves the owner is present at this app now (`types/guidance-app-challenge`). The tool answers inside a successful MCP response, so the refusal is a tool error, as for settings (`mcp/settings-step-up-refused`). A parent the token may not write is refused first (`mcp/save-type-guidance-reach-first`).

**Tests:** `compliance/mcp-step-up.test.ts › refuses guidance through marfa_save_type to an app whose owner signed in longer ago than the recent sign-in window with insufficient_user_authentication and max_age, and keeps the type`.

### `mcp/save-type-guidance-reach-first`

If an app's access token that holds `schema.write` and write on a type, but not write on a non-platform parent, calls `marfa_save_type` to register that type with `guidance` while its browser session began more than 900 seconds before the call, then the server MUST answer a tool error carrying `type_not_permitted` and leave the app's consent renewal as it was.

**Reason:** the refusal is the parent grant (`types/guidance-app-reach-first`), which a new sign-in does not give, so the app is not marked for renewal (`mcp/settings-step-up-renewal`).

**Tests:** `compliance/mcp-step-up.test.ts › refuses marfa_save_type for a parent the app may not write with type_not_permitted and sets no renewal mark`.

## Calling a tool

### `mcp/api-rules`

When a tool call reads or writes, the server MUST apply the permissions, refusals and limits of the API operation that read or write is.

**Reason:** a tool is another door to what the API guards, so a credential the API refuses is refused by the tool with the same `code`, and no tool is a way round a rule the API holds. A tool the server does not list to a credential is not called at all (`mcp/unlisted-tool`).

**Tests:** `compliance/mcp.test.ts › refuses marfa_create for a type the credential only reads, as POST /items does`, `› refuses a change that needs schema.write, as PUT /types/{id} does`, `› refuses marfa_revoke_key for a key beyond its credential's reach, as DELETE /keys/{id} does`, `compliance/owner-tasks.test.ts › refuses a setting that does not exist in the settings tool, as the API does`, `› lists only the bin's items of the types a credential reads in the trash tool, as the API does`, `› refuses a search longer than the API takes in the trash tool, with the API's code`, `› lists the items ids names in the trash tool and refuses a list the API refuses, with the API's code`, `› refuses an app task the API refuses, with the API's code`, `› refuses a sign-in or passkey task the API refuses, with the API's code`, `› lists a connector with its runs and makes an endpoint for it, refusing as the API does`, `› runs housekeeping and cancels a job through the maintenance tool, refusing as the API does`.

### `mcp/unlisted-tool`

If a credential calls a tool that the endpoint does not list to it, then the server MUST answer the JSON-RPC error `-32602` with the message `Unknown tool:` and the tool's name.

**Reason:** a credential learns of a tool only from the list it is given, so a tool outside that list does not exist for it, and the answer says nothing of which permission would open it.

**Tests:** `compliance/mcp.test.ts › answers Unknown tool to a call of an admin tool the credential is not offered, where a credential offered it runs it`.

### `mcp/unknown-argument`

If a tool call names an argument the tool does not take, then the server MUST answer the call with a tool error that names the argument.

**Reason:** a misspelled filter that is dropped answers the whole set.

**Tests:** `compliance/mcp.test.ts › refuses a tool call naming an argument the tool does not take`.

### `mcp/request-past-cap-answered`

If a request to an MCP endpoint carries a body larger than the request cap and names its `id` within the bytes the server reads of it, the first 65536 bytes or the cap if that is smaller, then the server MUST answer `200` with the JSON-RPC error `-32600` for that `id`, whose message names the cap in bytes.

**Reason:** the 2026-07-28 Streamable HTTP client matches a JSON-RPC error on HTTP 200 to the call, and does not match an HTTP 413 body to the call. The request cap is `max_request_bytes`.

**Tests:** `compliance/request-limit.test.ts › answers an MCP request past the cap with a JSON-RPC error for its id naming the cap, and reads a request under the cap`.

### `mcp/request-past-cap-blob`

If a request to an MCP endpoint carries a body larger than the request cap and either calls `marfa_import` or names no tool within the bytes the server reads of it, then the server MUST name `blob` and `POST /blobs` in its JSON-RPC error message.

**Reason:** an import larger than the cap goes in as a blob: the agent uploads the file with `POST /blobs` and sends the hash as `blob` in place of `content`.

**Tests:** `compliance/request-limit.test.ts › answers an MCP request past the cap with a JSON-RPC error for its id naming the cap, and reads a request under the cap`.

### `mcp/request-past-cap-other-tool`

If a request to an MCP endpoint carries a body larger than the request cap and names a tool other than `marfa_import` within the bytes the server reads of it, then the server MUST NOT name `blob` in its JSON-RPC error message.

**Reason:** no other tool takes a blob, so naming one would send the agent to a step that does not help.

**Tests:** `compliance/request-limit.test.ts › answers an MCP request past the cap with a JSON-RPC error for its id naming the cap, and reads a request under the cap`.

### `mcp/request-past-cap-no-id`

If a request to an MCP endpoint carries a body larger than the request cap and has no top-level `id` member within the bytes the server reads of it, then the server MUST answer `413` with a JSON-RPC error body whose `id` is null and whose message names the cap in bytes.

**Reason:** a request with no `id` to answer has nothing a client could match a `200` to, so the status stays `413`.

**Tests:** `compliance/request-limit.test.ts › answers an MCP request past the cap that names no id early with 413 and a JSON-RPC error, as it does a batch`.

### `mcp/write-audited`

When a tool call writes, the server MUST record on the write's audit entry the credential as `key_id`, the address the MCP request came from as `client_ip`, and `via: "mcp"` in `details`.

**Reason:** a tool call reaches the API inside the server, so without this the entry would name the server's own address, or its proxy's, and could not be told from a write the credential made directly.

**Tests:** `compliance/mcp-scripted.test.ts › records a tool call's write with the caller's address and marks it as made through MCP`, `compliance/table-rows-mcp.test.ts › records a rows write made through MCP with the caller's key and address and via mcp`.

### `mcp/find-query-bound`

If a `marfa_find` call names a `query` that `GET /search` refuses for its length or its number of distinct words (`search-and-filters/search-q-length`, `search-and-filters/search-q-words`), then the server MUST answer the call with a tool error carrying `validation_error`.

**Reason:** the bound is held after the text is trimmed and repeated words are dropped, as at `GET /search`, so the tool's input schema carries no length of its own, which would refuse what that door takes.

**Tests:** `compliance/search-bounds.test.ts › refuses a marfa_find query past the bound, and takes one at it`, `› counts what marfa_find is given as the server does, after trimming and dropping repeats`.

### `mcp/find-tags-bound`

If a `marfa_find` call names `tags` that `GET /items` refuses for their number or a tag's length (`search-and-filters/tags-count`, `search-and-filters/tags-length`), then the server MUST answer the call with a tool error carrying `validation_error`.

**Reason:** the bound is held after tags are trimmed and repeats and blank entries are dropped, as at `GET /items`, so the tool's input schema carries no count or length of its own, which would refuse what that door takes.

**Tests:** `compliance/search-bounds.test.ts › refuses marfa_find tags past the bound, and takes them at it`, `› counts what marfa_find is given as the server does, after trimming and dropping repeats`.

### `mcp/find-filter`

When a `marfa_find` call names a `filter`, the server MUST select the items that `GET /items` selects by that `filter`, and, when the call names a `query` too, only those of them that `GET /search` finds.

**Reason:** an agent that has learned the grammar at one door, groups and `in` included, finds by it here.

**Tests:** `compliance/mcp.test.ts › selects the items that GET /items selects by the same filter, with a query or none`.

### `mcp/find-time-zone`

When a `marfa_find` call names a `time_zone`, the server MUST count a relative date in its `filter` from today in that time zone, as `GET /items` and `GET /search` do.

**Tests:** `compliance/filter-relative-dates.test.ts › counts from today in the zone the request names, at every door that reads a filter`.

### `mcp/export-time-zone`

When a `marfa_export` call names a `time_zone`, the server MUST count a relative date in its `filter`, or in the filter of the `view` it names, from today in that time zone, as an export through `POST /transfers` does (`transfers/export-relative-date`).

**Tests:** `compliance/filter-relative-dates.test.ts › counts from today in the zone the request names, at every door that reads a filter`.

### `mcp/find-filter-refused`

If a `marfa_find` call names a `filter` or a `time_zone` that `GET /items` refuses, then the server MUST answer the call with a tool error carrying `validation_error`.

**Tests:** `compliance/mcp.test.ts › refuses a filter that GET /items refuses, with validation_error`, `compliance/filter-relative-dates.test.ts › counts from today in the zone the request names, at every door that reads a filter`.

### `mcp/find-url`

When a `marfa_find` call names `url`, the server MUST answer the items that `POST /items/addresses` answers for that address and the call's `type`, in the call's `state`, every state for `any` and active or archived where it names none, each entry with its `fields`.

**Reason:** an agent asked whether a page is already kept finds it however the page's address was written, and tells a saved page from a mention.

**Tests:** `compliance/mcp.test.ts › finds the items that hold a web page's address however it is written, naming the fields that hold it`.

### `mcp/find-url-alone`

If a `marfa_find` call names `url` with any argument but `state` and `type`, with a `state` other than `active`, `archived`, `trashed` or `any`, or with a `url` that is not an absolute URL, then the server MUST answer the call with a tool error carrying `validation_error`.

**Tests:** `compliance/mcp.test.ts › refuses url with any argument but state and type, a state it does not take, and an address that is not a URL`.

### `mcp/find-url-type`

If a `marfa_find` call names `url` and a `type` that `POST /items/addresses` refuses for the same credential, then the server MUST answer the call with a tool error carrying the code that operation answers.

**Tests:** `compliance/mcp.test.ts › refuses a type with url as POST /items/addresses refuses it`.

### `mcp/find-next-cursor`

If more items match a `marfa_find` call than it returns, then the server MUST answer a `next_cursor` that, sent as `cursor` in the same call, returns the items after those answered.

**Tests:** `compliance/mcp.test.ts › names a next_cursor that reads the rest and a hint, and none of either once nothing is left`.

### `mcp/find-hint`

If more items match a `marfa_find` call than it returns, then the server MUST answer a `hint` that says more items match, how to narrow the call and how to read the next page.

**Reason:** an agent that reads a short answer as the whole answer reports a part as the whole.

**Tests:** `compliance/mcp.test.ts › names a next_cursor that reads the rest and a hint, and none of either once nothing is left`.

## Reading items

`marfa_get` keeps its answer short enough for a client to hand to the model whole, and says where to read what it left out.

### `mcp/get-reading`

When `marfa_get` reads a file item whose `reading` has the `state` `waiting` or `not_read`, the server MUST carry in the item the `reading` that `GET /items/{id}` with `include=reading` answers.

**Reason:** an agent learns that a file's text may not be there without asking for it.

**Tests:** `compliance/enrichment-reading.test.ts › says a file is waiting, then read, and says nothing unless asked`, `› says a file already holding what a reading gives was filled`.

### `mcp/get-reading-read`

If a file item `marfa_get` reads has a `reading` with `state` `read`, then the server MUST NOT carry a `reading` in the item.

**Tests:** `compliance/enrichment-reading.test.ts › says a file is waiting, then read, and says nothing unless asked`.

### `mcp/get-reading-filled`

If a file item `marfa_get` reads has a `reading` with `state` `filled`, then the server MUST NOT carry a `reading` in the item.

**Reason:** the item holds everything a reading gives, so there is nothing for an agent to learn.

**Tests:** `compliance/enrichment-reading.test.ts › says a file already holding what a reading gives was filled`.

### `mcp/get-budget`

When `marfa_get` answers, the server MUST keep the answer's text within 40,000 characters.

**Reason:** a client cuts or drops a tool answer past its own limit, and the agent loses what the answer held.

**Tests:** `compliance/mcp.test.ts › cuts a long text field to fit the answer and reads the rest by offset`, `› leaves out a large list field, names it as cut and reads it back as JSON text`, `› leaves out the items that do not fit and names them`.

### `mcp/get-cut`

If the items `marfa_get` reads do not fit within 40,000 characters, then the server MUST cut the longest fields, and name each cut field in `cut` with the item's `id`, the `field` and the `next_offset` to read from.

**Tests:** `compliance/mcp.test.ts › cuts a long text field to fit the answer and reads the rest by offset`, `› leaves out a large list field, names it as cut and reads it back as JSON text`.

### `mcp/get-field-part`

When `marfa_get` names one ID, a `field` and an `offset`, the server MUST answer the field's text from that offset, or the JSON text of a value that is not text, with the `next_offset` to read from, or `null` when nothing is left.

**Tests:** `compliance/mcp.test.ts › cuts a long text field to fit the answer and reads the rest by offset`, `› leaves out a large list field, names it as cut and reads it back as JSON text`.

### `mcp/get-not-returned`

If the items `marfa_get` reads do not fit within 40,000 characters with every field cut, then the server MUST leave out the last items and name them in `not_returned`.

**Tests:** `compliance/mcp.test.ts › leaves out the items that do not fit and names them`.

### `mcp/get-groups`

When `marfa_get` names one ID with `groups` set to `true`, the server MUST answer `id` and `groups`, holding the groups that `GET /views/{id}/groups` answers for that ID and `time_zone`, in the same order.

**Reason:** an agent can say how many items each of a view's groups holds without reading every item.

**Tests:** `compliance/mcp-view-groups.test.ts › answers a view's groups as the API does, in the time zone asked, for the owner and for a key that reads less`.

### `mcp/get-groups-refused`

If `GET /views/{id}/groups` would refuse a `marfa_get` call with `groups` set to `true`, then the server MUST answer a tool error carrying the same error code.

**Tests:** `compliance/mcp-view-groups.test.ts › answers the error the API answers for an unknown time zone, a malformed ID, an item that is not a view and a view the key cannot read`.

### `mcp/get-groups-left-out`

If an answer of `marfa_get` with `groups` set to `true` that held every group would be longer than 40,000 characters, then the server MUST leave out the last groups and answer how many it left out in `left_out`.

**Reason:** a view's groups can hold up to 1,000 keys of any length (`views/groups-count-bound`), and an agent that reads a part as the whole miscounts.

**Tests:** `compliance/mcp-view-groups.test.ts › leaves out the groups that do not fit and says how many`.

### `mcp/get-groups-alone`

If `marfa_get` is called with `groups` set to `true` and more than one ID, with `edges` or `file_link` set to `true`, or with `field` or `offset` present, then the server MUST answer a tool error carrying `validation_error`.

**Reason:** a view's groups are not part of an item, so an option that reads an item would be ignored.

**Tests:** `compliance/mcp-view-groups.test.ts › refuses groups with more than one ID or with an option that reads items, and a time zone without groups`.

### `mcp/get-time-zone-groups`

If `marfa_get` is called with `time_zone` and without `groups` set to `true`, then the server MUST answer a tool error carrying `validation_error`.

**Tests:** `compliance/mcp-view-groups.test.ts › refuses groups with more than one ID or with an option that reads items, and a time zone without groups`.

## Saving edges with items

`marfa_create` and each `marfa_bulk_save` entry take `edges`, each name with a list of item IDs, and `marfa_update` takes `add_edges` and `remove_edges`. A name is an edge type's ID, for edges that run from the item written, or its reverse name, such as `child-of` for `parent-of`, for edges that run to it.

### `mcp/reverse-name-written`

When a `marfa_create` call or a `marfa_bulk_save` entry names in `edges` the reverse name of an edge type, the server MUST write an edge of that type from each item listed to the item saved.

**Reason:** an agent can give a new item its parent in the call that saves it.

**Tests:** `compliance/mcp-item-edges.test.ts › writes the edge from each item named to the item saved`, `› writes each entry's edges, by edge type and by reverse name`.

### `mcp/reverse-name-rules`

If an MCP item write would add an edge by a reverse name, and `POST /edges` would refuse that edge with the item as the write leaves it, then the server MUST refuse it with the same error code.

**Reason:** a reverse name is another way to name an edge, so what the credential may write, the edge map judged on the edge type's ID, and every rule of the edge type hold as they do for the ID. An edge that already stands is not one that an item's `edges` would add (`mcp/bulk-edges-unchanged`).

**Tests:** `compliance/mcp-item-edges.test.ts › asks of the item named what POST /edges asks of a from item, and saves nothing it refuses`, `› saves nothing when the item named is missing or in the trash`, `› saves nothing for a second parent, a self-edge or a cycle`, `› refuses what the credential may not write on the item named`.

### `mcp/reverse-name-order`

When a `marfa_create` call or a `marfa_bulk_save` entry would add one edge, by a reverse name, names no other edge, and that edge and the item's `version` and `properties` meet more than one refusal, the server MUST give the first in the order of `edges/create-order` for the item as the write leaves it, with the item's `version` and its invalid `properties` refused after the answers on a malformed id, the from item, write on its type, write on the edge type, a self-loop, the edge's `properties`, write on the to item's type and an endpoint type, and before those on a duplicate triple, cardinality and a cycle.

**Reason:** the first group reads only the edge and its two ends, as `edges/inline-order` does for an edge named by its type's ID. The second reads the edges the item holds.

**Tests:** `compliance/mcp-item-edges.test.ts › asks for the item named and write on its type before write on the edge type`, `› answers what reads only the edge and its ends before the item's version and properties, and the rest after`, `› answers a hidden or missing parent and a self-edge before a property strict mode refuses, on a new item and a saved one`.

### `mcp/edges-unknown-type`

If a `marfa_create` call or a `marfa_bulk_save` entry would create an item of a type nothing registered that the credential may write, and its `edges` meet no refusal but an endpoint type, then the server MUST refuse that item's write with code `unknown_type`.

**Reason:** an edge type that takes only some types can't judge a type nothing registered, so the type is what the agent has to fix.

**Tests:** `compliance/mcp-item-edges.test.ts › answers unknown_type before an endpoint type the edge type refuses, and after a hidden or missing parent`.

### `mcp/reverse-name-hidden`

If a `marfa_create` call or a `marfa_bulk_save` entry that would create an item or change a saved one out of the trash names by a reverse name an item the credential may not read, and every id in its `edges` is well formed, then the server MUST refuse that item's write exactly as for an id no item holds, with code `item_not_found` and the message `Edge from item not found: <id>`, whether or not the edge stands and whatever valid `version` value or `properties` object it sends, where `<id>` is the first id a reverse name lists, other than the saved item's own, that no item the credential may read holds, or whose item is in the trash and from which no edge of that type that the credential may read stands.

**Reason:** the answer does not disclose which hidden item an edge to the saved item runs from. An atomic `marfa_bulk_save` call carries that refusal as `mcp/bulk-edge-refused-atomic` says.

**Tests:** `compliance/mcp-item-edges.test.ts › answers a hidden parent, another hidden item and a missing one alike, whatever else the entry breaks`, `› answers a hidden or missing parent and a self-edge before a property strict mode refuses, on a new item and a saved one`, `› answers unknown_type before an endpoint type the edge type refuses, and after a hidden or missing parent`.

### `mcp/reverse-name-edge-hidden`

If a `marfa_bulk_save` entry names the reverse name of an edge type the credential may not read, then the server MUST give the same answer whether or not the edge stands.

**Tests:** `compliance/mcp-item-edges.test.ts › asks for the item named and write on its type before write on the edge type`.

### `mcp/update-reverse-name`

When a `marfa_update` call names a reverse name as the `edge_type` of an `add_edges` or `remove_edges` entry, the server MUST add or remove the edge of that type from the entry's `to_id` to the item.

**Tests:** `compliance/mcp-item-edges.test.ts › adds and removes the edge from the item named, naming the step as the call did`.

### `mcp/update-reverse-order`

While the item a `marfa_update` call changes is out of the trash and at the version the call holds, when an edge the call would add by a reverse name meets more than one of the answers of `edges/create-order`, the server MUST give the first in that order.

**Tests:** `compliance/mcp-item-edges.test.ts › asks for the item named and write on its type before write on the edge type`.

### `mcp/update-edge-step-name`

When a `marfa_update` call names an edge step in `applied` or `failed_step`, the server MUST name it by the `edge_type` the call sent.

**Tests:** `compliance/mcp-item-edges.test.ts › adds and removes the edge from the item named, naming the step as the call did`.

### `mcp/reverse-name-item-operations`

If `POST /items`, `PATCH /items/{id}` or a `POST /items/bulk` entry names in `edges` the reverse name of an edge type, and the key's edge map grants write on that name, then the server MUST refuse it with `edge_type_not_found`.

**Reason:** only the MCP tools read a reverse name; the API's item operations take an edge type's ID.

**Tests:** `compliance/mcp-item-edges.test.ts › is refused by POST /items, POST /items/bulk and PATCH /items/{id}`.

### `mcp/bulk-edges`

When a `marfa_bulk_save` entry names in `edges` an edge type's ID, the server MUST write an edge of that type from the entry's item to each item listed.

**Tests:** `compliance/mcp-item-edges.test.ts › writes each entry's edges, by edge type and by reverse name`.

### `mcp/item-edges-whole`

If an edge that a `marfa_create` call or a `marfa_bulk_save` entry names is refused, then the server MUST NOT store any part of that item's write.

**Tests:** `compliance/mcp-item-edges.test.ts › saves nothing for a second parent, a self-edge or a cycle`, `› reports an entry whose edge is refused and saves the others where atomic is false`.

### `mcp/bulk-edge-refused-entry`

If an edge of a `marfa_bulk_save` entry is refused in a call that names `atomic` `false`, then the server MUST report that entry `errored` with the refusal's code and save the other entries.

**Tests:** `compliance/mcp-item-edges.test.ts › reports an entry whose edge is refused and saves the others where atomic is false`.

### `mcp/bulk-edge-refused-atomic`

If an edge of a `marfa_bulk_save` entry is refused in a call that does not name `atomic` `false`, then the server MUST answer a tool error with code `bulk_atomic_rollback` that names the entry's index in `details.index`, and save no entry.

**Tests:** `compliance/mcp-item-edges.test.ts › saves no entry when an entry's edge is refused and atomic is left out`.

### `mcp/bulk-edges-replace`

When a `marfa_bulk_save` entry in a call whose `mode` is `upsert` lands on a saved item and names an edge type's ID in `edges`, the server MUST replace the item's outbound edges of that type with edges to the items listed.

**Reason:** the list is read as `POST /items/bulk` reads it (`items/update-inline-edges-keep`).

**Tests:** `compliance/mcp-item-edges.test.ts › replaces an item's edges of a type listed and only adds those of a reverse name`.

### `mcp/bulk-reverse-adds`

When a `marfa_bulk_save` entry lands on a saved item and names a reverse name in `edges`, the server MUST NOT remove any edge to the item, including where the list is empty.

**Reason:** an edge to the item belongs to the item it runs from, which the entry does not describe. An addition the edge type's cardinality has no room for is refused (`mcp/reverse-name-rules`).

**Tests:** `compliance/mcp-item-edges.test.ts › replaces an item's edges of a type listed and only adds those of a reverse name`.

### `mcp/bulk-edges-unchanged`

If every edge a `marfa_bulk_save` entry names by a reverse name already stands, from an item the credential may read and of an edge type it may write, and the entry would change nothing else on the saved item it lands on, then the server MUST report it `skipped` with `reason` `unchanged`.

**Reason:** an edge that stands is not written, so it takes no write on its from item's type. One from an item the credential may not read is refused (`mcp/reverse-name-hidden`).

**Tests:** `compliance/mcp-item-edges.test.ts › replaces an item's edges of a type listed and only adds those of a reverse name`, `› skips an entry whose edge stands from an item the credential may only read, and refuses a new one`.

### `mcp/bulk-reverse-quiet`

When a `marfa_bulk_save` entry changes nothing on the saved item it lands on but the edges to it that a reverse name adds, the server MUST NOT announce `item.updated` for it.

**Reason:** each of those edges belongs to the item it runs from and is announced as `edge.created`, as one written by `POST /edges` is.

**Tests:** `compliance/mcp-item-edges.test.ts › announces the edge a reverse name adds and no item.updated for the entry's item`.

### `mcp/bulk-edges-skipped`

When a `marfa_bulk_save` call whose `mode` is `create_only` skips an entry, the server MUST NOT write the entry's edges.

**Tests:** `compliance/mcp-item-edges.test.ts › replaces an item's edges of a type listed and only adds those of a reverse name`.

## Changing an item

`marfa_update` changes an item only from the version the agent read: unlike `PATCH /items/{id}`, it never merges a stale write (`versions.md`).

### `mcp/update-stale-answer`

If a `marfa_update` call names a version other than the item's current version, then the server MUST answer a tool error with code `version_conflict` that carries the item as it is now in `current`.

**Tests:** `compliance/mcp.test.ts › answers a stale version with version_conflict, the item as it is now and the fields changed since`.

### `mcp/update-stale-fields`

If a `marfa_update` call names a version other than the item's current version, and the credential can read the item's snapshot of the version named, then the server MUST answer under `conflicting_fields` each field the call would set or clear that a write since that version also changed or that `versions/left-text-collides` or `versions/left-text-type-gone` counts as a collision, and no other.

**Reason:** the agent decides from these whether its change still applies.

**Tests:** `compliance/mcp.test.ts › answers a stale version with version_conflict, the item as it is now and the fields changed since`, `sync/late-edit-after-type-move.test.ts › names the text among the fields that conflict to a stale marfa_update`.

### `mcp/update-stale-unchanged`

If a `marfa_update` call names a version other than the item's current version, then the server MUST NOT change the item's fields, tags, edges or state, whether or not the fields it would set collide with a change made since.

**Reason:** the agent decided on the item it read, so a change made since may make its own wrong.

**Tests:** `compliance/mcp.test.ts › leaves the item unchanged when called with a stale version`.

### `mcp/update-changed-mid-call`

If the item's version changes after a `marfa_update` call reads it and before one of the call's writes, and `mcp/update-trashed-mid-call` does not apply, then the server MUST refuse that write and every later one, and answer a tool error with code `version_conflict` that names the refused step in `failed_step` and the steps already written in `applied`.

**Reason:** each write names the version the call read or the one its own previous write left, so the agent's change never lands on a change it has not seen. An edge named by a reverse name runs from another item, and is held to the version of the item the call changes.

**Tests:** `compliance/mcp-scripted.test.ts › tags nothing when the item changes between the call's read and its tag write`, `› writes no edge of a reverse name when the item changes between the call's read and its edge write`, `› answers version_conflict when the item changes and the edge goes between the call's read and its removal`.

### `mcp/update-trashed-mid-call`

If the item goes to the trash after a `marfa_update` call reads it, and the next step the call would write is not its state step, then the server MUST refuse that step and every later one, and answer a tool error with code `item_not_found` that names the refused step in `failed_step` and the steps already written in `applied`.

**Reason:** a move to the trash keeps the item's version, so the version cannot stop the step. Adding an edge such as `attached-to` to a host in the trash would put the part in the trash too, and removing one there would leave the part in the trash when the host is restored. `mcp/update-state-moved-mid-call` answers the state step.

**Tests:** `compliance/mcp-scripted.test.ts › adds no edge, by edge type or by reverse name, when the item is trashed between the call's read and its edge write`, `› removes no edge, by edge type or by reverse name, when the item is trashed between the call's read and its removal, and a restore of the host brings the part back`, `› changes no field and no tag when the item is edited and trashed between the call's read and that write`.

### `mcp/update-from-required`

If a `marfa_update` call names a `state` without `from`, or a `from` without `state`, then the server MUST refuse it as a tool error with code `validation_error` and write nothing.

**Reason:** `from` is the state the agent read the item in, and a state change is only safe against it (`mcp/update-from-moved`).

**Tests:** `compliance/mcp.test.ts › refuses a state without from and a from without state, and writes nothing`.

### `mcp/update-from-moved`

If a `marfa_update` call names a `state`, a `from` other than the state the item is in, and the item's current version, and either the item is not in the trash or the call names nothing but `id`, `version`, `state` and `from`, then the server MUST answer a tool error with code `state_conflict` that names `from` in `details.expected` and the state the item is in in `details.actual`.

**Reason:** a move between states keeps the item's version, so the version cannot tell an item the agent read as archived from one trashed since.

**Tests:** `compliance/mcp.test.ts › refuses a from the item is not in before any other step writes`, `› refuses a state change from a state the item has left, and restores only from the trash`.

### `mcp/update-from-unchanged`

If a `marfa_update` call names a `from` other than the state the item is in, and names the item's current version, then the server MUST NOT change the item's fields, tags, edges or state.

**Reason:** the agent decided on the item it read, so no step of the call may land on an item in a state it has not seen.

**Tests:** `compliance/mcp.test.ts › refuses a from the item is not in before any other step writes`, `› refuses a state change from a state the item has left, and restores only from the trash`.

### `mcp/update-state-moved-mid-call`

If the item moves to a state other than the call's `from`, and its version does not change, after a `marfa_update` call reads it and before the call's state step, then the server MUST refuse that step and every later one, and answer a tool error with code `state_conflict` that names `from` in `details.expected`, the state the item is in in `details.actual`, the refused step in `failed_step` and the steps already written in `applied`.

**Reason:** a move between states keeps the item's version, so only `from` tells the agent that the item it read is no longer the one the step would change.

**Tests:** `compliance/mcp-scripted.test.ts › refuses the state step when the item is trashed between the call's read and its state write`.

### `mcp/update-restore-from-trashed`

If a `marfa_update` call names the state `active` for an item in the trash, then the server MUST restore the item only when the call names `from` as `trashed`.

**Reason:** an agent that read the item as archived or active did not read the bin, and must not bring the item out of it.

**Tests:** `compliance/mcp.test.ts › refuses a state change from a state the item has left, and restores only from the trash`.

## Deleting items

`marfa_delete` moves items to the trash in two calls: a preview that names everything the trash would take, with a `confirm` token, and a call with that token.

### `mcp/delete-preview`

When `marfa_delete` is called without `confirm`, the server MUST NOT move any item to the trash.

**Tests:** `compliance/mcp.test.ts › trashes nothing when called without a confirmation`.

### `mcp/delete-confirmed`

When `marfa_delete` is called with the `confirm` token its preview of the same IDs gave, by the same credential, within five minutes, while the items the key can read that it would trash and their versions are unchanged, the server MUST move the named items, and what their trash takes, to the trash.

**Tests:** `compliance/mcp.test.ts › trashes the items with the confirmation the preview gave`.

### `mcp/delete-atomic`

If `marfa_delete`, called with a `confirm` token that holds, fails after it has begun to move items, then the server MUST leave every item the call named, and every item their trash would take, as it was.

**Reason:** `marfa_delete` shares its trash with `POST /items/trash` (`items/trash-several-atomic`), and a person who agreed to a count must not find part of it done.

**Tests:** `compliance/mcp-scripted.test.ts › leaves every item as it was when the confirmed trash fails, and trashes them all without the fault`.

### `mcp/delete-total`

When `marfa_delete` answers, the server MUST answer under `total` how many items the key can read the trash moves, counting once an item that more than one named item would take.

**Reason:** the person agrees to a number, and two named items can share an item beneath them.

**Tests:** `compliance/mcp.test.ts › trashes every named item and an item they share, counting it once`.

### `mcp/delete-plan-changed`

If the items the key can read that a `marfa_delete` call would trash, or their versions, changed since the preview that gave its `confirm` token, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Reason:** the person agreed to what the preview showed, not to what the trash would take now.

**Tests:** `compliance/mcp.test.ts › refuses a confirmation when what would be trashed changed since the preview`, `› refuses a confirmation when an item past the preview's list changed`.

### `mcp/delete-plan-fingerprint`

If an item the key can read that a `marfa_delete` call would trash holds the version the preview that gave its `confirm` token read, with another fingerprint than it held then, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Reason:** a server restored between the preview and the call can hold other content under the version the person saw. The server compares the fingerprints itself, and the agent sends none.

**Tests:** `compliance/fingerprint-confirmations.test.ts › refuses a marfa_delete confirmation once an item it would trash holds other content at the version the preview read`, `compliance/fingerprint-confirmations.test.ts › refuses a marfa_delete confirmation once such an item holds other content at the version the preview read`, `compliance/fingerprint-unfilled.test.ts › judges a write naming a fingerprint for a version not yet filled as one naming another, binds a preview's digest and each confirmation to the fingerprint its content gives, and judges the same write as one naming that version once filled`.

### `mcp/delete-plan-changed-after-check`

If the items the key can read that trashing the named items would take, or their versions, change after a `marfa_delete` call checks its `confirm` token and before the trash commits, then the server MUST move no item to the trash and answer the tool error code `trash_plan_changed`.

**Reason:** the token is checked against a fresh preview, and the trash then names that preview's digest (`items/trash-digest-changed`), so the check and the trash are one step.

**Tests:** `compliance/mcp-scripted.test.ts › trashes none of the items when a child joins one of them between the confirmation's check and the trash`.

### `mcp/delete-other-credential`

If a `marfa_delete` call carries a `confirm` token a preview gave another credential, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp.test.ts › refuses a confirmation another credential got`.

### `mcp/delete-expired`

If a `marfa_delete` call carries a `confirm` token from a preview more than five minutes earlier, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp-scripted.test.ts › refuses a confirmation once five minutes have passed since the preview`.

### `mcp/delete-single-use`

If a `marfa_delete` call carries a `confirm` token that an earlier call already used, then the server MUST NOT move any item to the trash on it.

**Reason:** a person agreed once. The server records a used token until it expires, in the transaction that moved the items, so a retry, a replay or a second client holding the token cannot trash again what was restored in between.

**Tests:** `compliance/mcp-single-use.test.ts › moves nothing to the trash again on a confirmation an earlier call used`.

### `mcp/delete-repeated`

When a `marfa_delete` call carries a `confirm` token that an earlier call used to move the same IDs to the trash, by the same credential, the server MUST answer `already_trashed` as `true` and the `total` that call moved.

**Reason:** a client that did not see the first answer, such as one that timed out, learns that the change landed.

**Tests:** `compliance/mcp-single-use.test.ts › says a repeated confirmation already moved the items to the trash`.

## Purging items

`marfa_purge` purges items from the trash in two calls: a preview, of the IDs it names or of one page of the trash, that answers the IDs to confirm and everything the purge would take, with a `confirm` token, and a call that sends those IDs with that token. The purge takes the walk of `POST /items/{id}/purge` from all the named items at once: each item's edges, and each part that went to the trash with its hosts once the walk takes every one of them.

### `mcp/purge-destructive`

When the server lists `marfa_purge`, the server MUST annotate it with `destructiveHint` `true` and `readOnlyHint` `false`.

**Reason:** a purge cannot be undone, and a client asks the person differently before a tool that destroys data.

**Tests:** `compliance/mcp.test.ts › marks narrowing an app, purging, deleting a connector, retiring an endpoint, ending a sign-in, removing a copy of a file, adopting the backup folder, restoring a backup, the maintenance tool and changing settings as destructive, the other owner-task changes as not, and each listing tool as read-only`.

### `mcp/purge-preview`

When `marfa_purge` is called without `confirm`, the server MUST NOT purge any item.

**Tests:** `compliance/mcp-purge.test.ts › purges nothing when called without a confirmation`.

### `mcp/purge-confirmed`

When `marfa_purge` is called with the `confirm` token its preview of the same IDs gave, by the same credential, within five minutes, while the walk takes the items and edges the preview's walk took, each at the version the preview read and each item holding what the preview read, the server MUST purge those items and edges and no others.

**Tests:** `compliance/mcp-purge.test.ts › purges the named items, everything their walk takes and what they hold with the confirmation the preview gave`, `› purges a part shared by two named hosts with them, where naming one host leaves it`.

### `mcp/purge-walk-once`

When `marfa_purge` names more than one item, the server MUST take each part that went to the trash with its hosts and whose every host is a named item or another item the walk takes.

**Reason:** a part shared by two hosts goes only with its last host, so purging the hosts one by one would leave it behind.

**Tests:** `compliance/mcp-purge.test.ts › purges a part shared by two named hosts with them, where naming one host leaves it`.

### `mcp/purge-preview-shows`

When `marfa_purge` previews, the server MUST answer under `items` each item the purge would take that the key can read, with its `id`, `type`, `title` and `version`, or, where they do not fit one answer, as many as fit and under `left_out` the number it left out, under `edges` the number of edges it would take that the key can read, under `hidden` the number of items and of edges it would take that the key cannot read, and under `total` the number of items it would take.

**Reason:** the person agrees to everything the purge takes, and an item or edge the key cannot read is counted without being named. An agent that reads a short list as the whole purge agrees to less than it confirms.

**Tests:** `compliance/mcp-purge.test.ts › purges the named items, everything their walk takes and what they hold with the confirmation the preview gave`, `› counts an item and an edge the key cannot read as hidden, and refuses the confirmation once the hidden item leaves the trash`, `› names as many items as fit one answer and how many it left out`.

### `mcp/purge-preview-goes-with`

When `marfa_purge` previews, the server MUST answer under `goes_with` how many earlier versions, tags, extensions, table rows and connector agreements the items the key can read hold.

**Reason:** a purge also deletes what an item holds, which no restore brings back.

**Tests:** `compliance/mcp-purge.test.ts › purges the named items, everything their walk takes and what they hold with the confirmation the preview gave`.

### `mcp/purge-changed`

If an item or edge the preview's walk took, or one the walk takes now, is not at the version the preview read, or an item the walk takes does not hold what the preview read, and every item the call names is still in the trash and the walk from them takes at most 1,000 items, then the server MUST refuse the `marfa_purge` call with the tool error code `confirmation_stale` and a new preview of the same IDs with a `confirm` token of its own.

**Reason:** the person agreed to what the preview showed, not to what the purge would take now.

**Tests:** `compliance/mcp-purge.test.ts › refuses a confirmation when a named item changed since the preview, with a new preview`, `› counts an item and an edge the key cannot read as hidden, and refuses the confirmation once the hidden item leaves the trash`, `› refuses a confirmation when a tag, an extension or a table row was added while the item was out of the trash, though its version did not move`, `› refuses a confirmation when a connector wrote an agreement on the item, or changed its link, while it was in the trash`.

### `mcp/purge-changed-fingerprint`

If an item or edge the walk of a `marfa_purge` call takes holds the version the preview that gave its `confirm` token read, with another fingerprint than it held then, then the server MUST refuse the call as `mcp/purge-changed` refuses one whose item or edge is at another version.

**Reason:** a server restored between the preview and the call can hold other content under the version the person saw. The server compares the fingerprints itself and the agent sends none, so an item or edge the key may not read discloses nothing.

**Tests:** `compliance/fingerprint-confirmations.test.ts › refuses a marfa_purge confirmation once an item it would purge holds other content at the version the preview read`, `compliance/fingerprint-unfilled.test.ts › judges a write naming a fingerprint for a version not yet filled as one naming another, binds a preview's digest and each confirmation to the fingerprint its content gives, and judges the same write as one naming that version once filled`.

### `mcp/purge-binds-held`

If the tags or their order, the extensions, the tables or the connector agreements of an item the walk of a `marfa_purge` call takes differ, other than in a time, from what the preview that gave the call's `confirm` token read, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Reason:** a purge deletes what an item holds, and each of these can change without moving the item's version, such as while the item is out of the trash between the calls, or when a connector writes an agreement on an item in the trash. Only content is bound, never a time, so a time a running system rewrites does not make the token stale.

**Tests:** `compliance/mcp-purge.test.ts › refuses a confirmation when a tag, an extension or a table row was added while the item was out of the trash, though its version did not move`, `› refuses a confirmation when a connector wrote an agreement on the item, or changed its link, while it was in the trash`.

### `mcp/purge-changed-hidden`

If an item or edge the key cannot read changed since the preview in a way that changes what the walk takes or the version it stands at, then the server MUST refuse the `marfa_purge` call with the tool error code `confirmation_stale`.

**Reason:** the confirmation covers every item and edge the purge deletes, including those the agent was only told the number of.

**Tests:** `compliance/mcp-purge.test.ts › counts an item and an edge the key cannot read as hidden, and refuses the confirmation once the hidden item leaves the trash`.

### `mcp/purge-gone`

If an item a `marfa_purge` call names with a `confirm` token is no longer in the trash, then the server MUST refuse the call with the tool error code `confirmation_stale` and purge none of the items it names.

**Reason:** the call answers the confirmation it was sent with, so it names no item as missing, and a person who agreed to a set must not find part of it done.

**Tests:** `compliance/mcp-purge.test.ts › refuses a confirmation when a named item is gone, and purges nothing else it names`.

### `mcp/purge-other-credential`

If a `marfa_purge` call carries a `confirm` token a preview gave another credential, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp-purge.test.ts › refuses a confirmation another credential got`.

### `mcp/purge-expired`

If a `marfa_purge` call carries a `confirm` token from a preview more than five minutes earlier, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp-purge.test.ts › refuses a confirmation once five minutes have passed since the preview`.

### `mcp/purge-token-first`

If a `marfa_purge` call carries a `confirm` token that another credential got, that expired, or that a preview of other IDs gave, then the server MUST answer `confirmation_stale` without a new preview, whatever the call's IDs name.

**Reason:** the server judges the token before it reads the IDs, so a token that does not hold tells the caller nothing about them.

**Tests:** `compliance/mcp-purge.test.ts › refuses a confirmation sent with ids its preview did not name before reading them`, `› refuses a confirmation once five minutes have passed since the preview`, `› refuses a confirmation another credential got`.

### `mcp/purge-atomic`

If a `marfa_purge` call, with a `confirm` token that holds, fails after it has begun to purge, then the server MUST leave every item and edge the purge would take as it was.

**Reason:** a person who agreed to a purge must not find part of it done.

**Tests:** `compliance/mcp-purge.test.ts › leaves every item and the confirmation as they were when the confirmed purge fails, and purges them all without the fault`.

### `mcp/purge-spent-on-commit`

If a `marfa_purge` call fails before its purge commits, then the server MUST purge on the same `confirm` token when it is sent again within five minutes.

**Reason:** a token is recorded as used in the transaction of the purge it allowed, so a purge that never happened does not use it up.

**Tests:** `compliance/mcp-purge.test.ts › leaves every item and the confirmation as they were when the confirmed purge fails, and purges them all without the fault`.

### `mcp/purge-single-use`

If a `marfa_purge` call carries a `confirm` token that an earlier call already used, then the server MUST NOT purge any item on it.

**Tests:** `compliance/mcp-purge.test.ts › purges nothing more on a confirmation an earlier call used, and says it already purged the items`.

### `mcp/purge-repeated`

When a `marfa_purge` call carries a `confirm` token that an earlier call by the same credential used to purge the same IDs, within five minutes of the preview, the server MUST answer `already_purged` as `true` and under `purged` the number of items that call purged.

**Reason:** a client that did not see the first answer, such as one that timed out, learns that the purge landed.

**Tests:** `compliance/mcp-purge.test.ts › purges nothing more on a confirmation an earlier call used, and says it already purged the items`.

### `mcp/purge-remaining`

When a `marfa_purge` call purges, or answers `already_purged`, the server MUST answer under `trash_remaining` the number of items in the trash that `marfa_trash` lists to the key.

**Tests:** `compliance/mcp-purge.test.ts › purges the named items, everything their walk takes and what they hold with the confirmation the preview gave`, `› previews a page of the trash from a trash cursor and purges it on the ids the preview returned`, `› purges nothing more on a confirmation an earlier call used, and says it already purged the items`.

### `mcp/purge-page`

When `marfa_purge` is called with `page`, the server MUST answer under `ids` the IDs of at most 200 items, the next that `marfa_trash` lists after the page's `cursor`, or from the first item without one, and under `next_cursor` a cursor that continues after them if and only if another item follows.

**Reason:** an agent empties the trash a page at a time, from where `marfa_trash` or the last preview stopped.

**Tests:** `compliance/mcp-purge.test.ts › previews a page of the trash from a trash cursor and purges it on the ids the preview returned`.

### `mcp/purge-page-confirm`

If a `marfa_purge` call carries `page` and `confirm`, then the server MUST answer the tool error code `validation_error`.

**Reason:** a page's items change as the trash does, so the confirming call names the IDs the preview answered.

**Tests:** `compliance/mcp-purge.test.ts › previews a page of the trash from a trash cursor and purges it on the ids the preview returned`.

### `mcp/purge-page-empty`

When `marfa_purge` previews a page of the trash that holds no item, the server MUST answer an empty `ids` without a `confirm` token.

**Tests:** `compliance/mcp-purge.test.ts › answers an empty page of the trash with no confirmation`.

### `mcp/purge-cap`

The server MUST NOT purge more than 1,000 items in one `marfa_purge` call.

**Reason:** one purge takes its whole walk in one write, which holds other writes until it commits, and no request holds up the others for long.

**Tests:** `compliance/mcp-purge.test.ts › refuses to preview ids whose walk takes more than 1,000 items, and previews a walk of 1,000`, `› refuses a confirmation whose walk grew past 1,000 items since the preview, and purges nothing`.

### `mcp/purge-cap-grew`

If the walk of a `marfa_purge` call with `confirm` takes more than 1,000 items, then the server MUST refuse the call with the tool error code `confirmation_stale` and no `confirm` token.

**Reason:** the walk grew past what one call can take since the preview, so no new preview of the same IDs can be confirmed.

**Tests:** `compliance/mcp-purge.test.ts › refuses a confirmation whose walk grew past 1,000 items since the preview, and purges nothing`.

### `mcp/purge-cap-preview`

If the walk from the IDs a `marfa_purge` call without `confirm` names would take more than 1,000 items, then the server MUST refuse the call with the tool error code `bulk_cap_exceeded`.

**Reason:** a preview gives a token only for a purge one call can take, so the agent names fewer IDs, or some of the parts on their own first.

**Tests:** `compliance/mcp-purge.test.ts › refuses to preview ids whose walk takes more than 1,000 items, and previews a walk of 1,000`.

### `mcp/purge-page-fits`

If the walk from a `marfa_purge` page would take more than 1,000 items, then the server MUST answer under `ids` the longest run of the page's first items whose walk takes at most 1,000 items, and under `next_cursor` a cursor that continues after them.

**Reason:** an agent that empties the trash a page at a time keeps going with a smaller page, rather than stopping at a page it cannot purge.

**Tests:** `compliance/mcp-purge.test.ts › previews a smaller page when a page's walk takes more than 1,000 items, and refuses a page whose first item alone does`.

### `mcp/purge-page-first-over`

If the walk from the first item of a `marfa_purge` page alone would take more than 1,000 items, then the server MUST refuse the call with the tool error code `bulk_cap_exceeded`.

**Tests:** `compliance/mcp-purge.test.ts › previews a smaller page when a page's walk takes more than 1,000 items, and refuses a page whose first item alone does`.

## Deleting a connector and clearing its state

`marfa_delete_connector` deletes a connector's registration, as `DELETE /connectors/{id}` does, or with `part` `state` clears its source's state, problems, agreements and purged links, as `DELETE /connectors/{id}/state` does, in two calls: a preview with a `confirm` token, and a call that sends the same `id` and `part` with that token. The statements under "A confirmation of a connector's change" hold for it too.

### `mcp/connector-delete-preview`

When `marfa_delete_connector` is called without `confirm`, the server MUST NOT change the registration, its runs, its source's endpoints and deliveries, or its source's state, problems, agreements and purged links.

**Tests:** `compliance/mcp-connector-acts.test.ts › deletes nothing when called without a confirmation, and previews what goes and what stays`, `› clears nothing without a confirmation, and clears the state, problems and agreements with the one the preview gave`.

### `mcp/connector-delete-preview-shows`

When `marfa_delete_connector` previews deleting a registration, the server MUST answer under `connector` its `id`, `name`, `description`, `source`, `key_id` and the leading `read_only_types` that fit the answer, with `read_only_types_left_out` counting the rest when any are left out, under `goes_with` the number of its runs, its endpoints and the number of its unhandled and of its handled deliveries, and under `stays` whether the source has state and the numbers of its agreements and of its purged links.

**Reason:** the person agrees to everything the delete removes, and is told what outlives it. Deleting the registration ends the read-only hold it puts on items of its declared types (`items/read-only-true`).

**Tests:** `compliance/mcp-connector-acts.test.ts › counts purged links in both previews, gives a confirmation for a source that keeps nothing else, refuses it once a purged link was cleared, and clears the rest`, `compliance/mcp-connector-acts.test.ts › deletes nothing when called without a confirmation, and previews what goes and what stays`, `› previews the registration's description and declared read-only types, counting those the answer leaves out`.

### `mcp/connector-delete-confirmed`

When `marfa_delete_connector` is called without `part` and with the `confirm` token its preview gave, by the same credential, within five minutes, while the registration, its key, its endpoints and the set of its unhandled deliveries stand as the preview read them, the server MUST delete the registration as `DELETE /connectors/{id}` does and answer `deleted` as `true`.

**Tests:** `compliance/mcp-connector-acts.test.ts › deletes the registration, its runs, endpoints and deliveries with the confirmation the preview gave, and keeps the source's state and agreements`.

### `mcp/connector-delete-runs`

When `marfa_delete_connector` deletes a registration, the server MUST answer under `runs` the number of runs that went with it.

**Tests:** `compliance/mcp-connector-acts.test.ts › deletes the registration, its runs, endpoints and deliveries with the confirmation the preview gave, and keeps the source's state and agreements`, `› deletes on a confirmation after the connector sent heartbeats, reported runs and registered again unchanged`.

### `mcp/connector-delete-keeps-state`

When `marfa_delete_connector` deletes a registration, the server MUST keep its source's state, problems, agreements and purged links.

**Reason:** they belong to the source, so a connector that registers again for it carries on where it stopped; `part` `state` clears them.

**Tests:** `compliance/mcp-connector-acts.test.ts › deletes the registration, its runs, endpoints and deliveries with the confirmation the preview gave, and keeps the source's state and agreements`.

### `mcp/connector-delete-activity-unbound`

When the connector only sent heartbeats, took its hold, reported runs, received deliveries and marked them handled, or registered again with the same key, name, description and declared types between a preview of deleting its registration and the confirmation, the server MUST delete the registration on the confirmation.

**Reason:** a running connector does all of these every few minutes, so a confirmation bound to them would rarely hold. The preview's numbers of runs and of handled deliveries are counted when it is read, and the delete removes all there are when it happens.

**Tests:** `compliance/mcp-connector-acts.test.ts › deletes on a confirmation after the connector sent heartbeats, reported runs and registered again unchanged`, `› deletes on a confirmation after a delivery arrived and was marked handled since the preview, removing the handled delivery the preview did not count`.

### `mcp/connector-delete-changed-registration`

If the registration's name, description, declared types or key changed since a `marfa_delete_connector` preview, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale` and a new preview with a `confirm` token of its own.

**Reason:** the person agreed to delete what the preview showed. A registration another key took over is one a connector runs under again.

**Tests:** `compliance/mcp-connector-acts.test.ts › refuses a confirmation once the registration changed since the preview`, `› refuses a confirmation once another key took the registration over since the preview`.

### `mcp/connector-delete-changed-inbound`

If an endpoint was made or retired, or the set of the source's deliveries that are not handled changed (a delivery arrived and is not handled, or one the preview counted as not handled was marked handled or removed), under a registration since a `marfa_delete_connector` preview of deleting it, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale` and a new preview with a `confirm` token of its own.

**Reason:** deleting the registration removes its endpoints and every delivery a connector has not handled yet, so the confirmation covers each of them.

**Tests:** `compliance/mcp-connector-acts.test.ts › refuses a confirmation once a delivery arrived or was marked handled since the preview, with a new preview`, `› refuses a confirmation once an endpoint was made or retired since the preview`.

### `mcp/connector-state-preview-shows`

When `marfa_delete_connector` previews clearing a state, the server MUST answer under `connector` the registration's `id`, `name`, `source` and `key_id`, under `state` whether the source has state, under `problems` the number of its problems, under `agreements` the number of its agreements, under `waiting` the number of those waiting on a change and under `purged_links` the number of its purged links.

**Tests:** `compliance/mcp-connector-acts.test.ts › counts purged links in both previews, gives a confirmation for a source that keeps nothing else, refuses it once a purged link was cleared, and clears the rest`, `compliance/mcp-connector-acts.test.ts › clears nothing without a confirmation, and clears the state, problems and agreements with the one the preview gave`.

### `mcp/connector-state-confirmed`

When `marfa_delete_connector` is called with `part` `state` and the `confirm` token its preview gave, by the same credential, within five minutes, while the source's state, problems, agreements and purged links stand as the preview read them, the server MUST clear them as `DELETE /connectors/{id}/state` does, answer `cleared` as `true` and answer under `agreements` the number of agreements it cleared.

**Tests:** `compliance/mcp-connector-acts.test.ts › counts purged links in both previews, gives a confirmation for a source that keeps nothing else, refuses it once a purged link was cleared, and clears the rest`, `compliance/mcp-connector-acts.test.ts › clears nothing without a confirmation, and clears the state, problems and agreements with the one the preview gave`.

### `mcp/connector-state-changed`

If the source's state or problems, or any of its agreements or purged links, changed since a `marfa_delete_connector` preview of clearing its state, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale` and a new preview.

**Reason:** the agreements are what clearing destroys, and a connector that loses them treats every item as new, so the confirmation covers each one.

**Tests:** `compliance/mcp-connector-acts.test.ts › counts purged links in both previews, gives a confirmation for a source that keeps nothing else, refuses it once a purged link was cleared, and clears the rest`, `compliance/mcp-connector-acts.test.ts › refuses a confirmation once the state or an agreement changed since the preview`.

### `mcp/connector-state-empty`

When `marfa_delete_connector` previews clearing the state of a source that has no state, no agreements and no purged links, the server MUST answer without a `confirm` token.

**Tests:** `compliance/mcp-connector-acts.test.ts › counts purged links in both previews, gives a confirmation for a source that keeps nothing else, refuses it once a purged link was cleared, and clears the rest`, `compliance/mcp-connector-acts.test.ts › answers a source with no state and no agreements with no confirmation`.

## Retiring an endpoint

`marfa_retire_endpoint` retires a connector's inbound endpoint, as `DELETE /connectors/{id}/endpoints/{endpoint_id}` does, in two calls: a preview with a `confirm` token, and a call that sends the same `id` and `endpoint_id` with that token. The statements under "A confirmation of a connector's change" hold for it too.

### `mcp/endpoint-retire-preview`

When `marfa_retire_endpoint` is called without `confirm`, the server MUST NOT retire the endpoint.

**Tests:** `compliance/mcp-connector-acts.test.ts › retires nothing without a confirmation, and retires the endpoint with the one the preview gave, keeping its deliveries`.

### `mcp/endpoint-retire-preview-shows`

When `marfa_retire_endpoint` previews, the server MUST answer under `endpoint` the endpoint as `GET /connectors/{id}/endpoints` lists it and under `unhandled_deliveries` the number of its deliveries that are not handled.

**Tests:** `compliance/mcp-connector-acts.test.ts › retires nothing without a confirmation, and retires the endpoint with the one the preview gave, keeping its deliveries`.

### `mcp/endpoint-retire-confirmed`

When `marfa_retire_endpoint` is called with the `confirm` token its preview gave, by the same credential, within five minutes, while the endpoint is live and belongs to the registration, the server MUST retire it as `DELETE /connectors/{id}/endpoints/{endpoint_id}` does and answer `retired` as `true`.

**Tests:** `compliance/mcp-connector-acts.test.ts › retires nothing without a confirmation, and retires the endpoint with the one the preview gave, keeping its deliveries`, `› retires the endpoint on a confirmation from before another key took its registration over`.

### `mcp/endpoint-retire-already`

When `marfa_retire_endpoint` previews an endpoint that is retired already, the server MUST answer `already_retired` as `true` without a `confirm` token.

**Tests:** `compliance/mcp-connector-acts.test.ts › answers an endpoint already retired with no confirmation`.

### `mcp/endpoint-retire-changed`

If the endpoint was retired, or went with its registration, since a `marfa_retire_endpoint` preview, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp-connector-acts.test.ts › refuses a confirmation once the endpoint was retired since the preview`, `› refuses a confirmation once the endpoint went with its deleted registration`.

## A confirmation of a connector's change

These statements hold for `marfa_delete_connector` and `marfa_retire_endpoint`.

### `mcp/connector-acts-destructive`

When the server lists `marfa_delete_connector` or `marfa_retire_endpoint`, the server MUST annotate it with `destructiveHint` `true` and `readOnlyHint` `false`.

**Reason:** neither change can be undone, and a client asks the person differently before a tool that destroys data.

**Tests:** `compliance/mcp.test.ts › marks narrowing an app, purging, deleting a connector, retiring an endpoint, ending a sign-in, removing a copy of a file, adopting the backup folder, restoring a backup, the maintenance tool and changing settings as destructive, the other owner-task changes as not, and each listing tool as read-only`.

### `mcp/connector-acts-gone`

If the connector or the endpoint a call with a `confirm` token names no longer exists, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Reason:** the call answers the confirmation it was sent with, so it names nothing as missing.

**Tests:** `compliance/mcp-connector-acts.test.ts › refuses a confirmation when the connector is gone, without saying it was not found`.

### `mcp/connector-acts-other-credential`

If a call carries a `confirm` token a preview gave another credential, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp-connector-acts.test.ts › refuses a confirmation another credential got`.

### `mcp/connector-acts-expired`

If a call carries a `confirm` token from a preview more than five minutes earlier, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp-connector-acts.test.ts › refuses a confirmation once five minutes have passed since the preview`.

### `mcp/connector-acts-token-first`

If a call carries a `confirm` token that another credential got, that expired, or that a preview of another connector, `part` or endpoint gave, then the server MUST answer `confirmation_stale` without a new preview.

**Reason:** the server judges the token before it reads what the call names, so a token that does not hold tells the caller nothing about it.

**Tests:** `compliance/mcp-connector-acts.test.ts › refuses a confirmation sent for another connector, part or endpoint before reading it`, `› refuses a confirmation once five minutes have passed since the preview`, `› refuses a confirmation another credential got`.

### `mcp/connector-acts-atomic`

If a call with a `confirm` token that holds fails after it has begun its change, then the server MUST leave the registration, its runs, the source's endpoints, deliveries, state, problems, agreements and purged links as they were.

**Reason:** a person who agreed to a change must not find part of it done.

**Tests:** `compliance/mcp-connector-acts.test.ts › leaves the connector and the confirmation as they were when the confirmed change fails, and changes it without the fault`.

### `mcp/connector-acts-spent-on-commit`

If a call fails before its change commits, then the server MUST make the change on the same `confirm` token when it is sent again within five minutes.

**Reason:** a token is recorded as used in the transaction of the change it allowed, so a change that never happened does not use it up.

**Tests:** `compliance/mcp-connector-acts.test.ts › leaves the connector and the confirmation as they were when the confirmed change fails, and changes it without the fault`.

### `mcp/connector-acts-single-use`

If a call carries a `confirm` token that an earlier call already used, then the server MUST NOT change anything on it.

**Tests:** `compliance/mcp-connector-acts.test.ts › changes nothing more on a confirmation an earlier call used, and says it already did`.

### `mcp/connector-acts-repeated`

When a call carries a `confirm` token that an earlier call by the same credential used for the same change, within five minutes of the preview, the server MUST answer `already_done` as `true`, with the `runs` or `agreements` that earlier call answered.

**Reason:** a client that did not see the first answer, such as one that timed out, learns that the change landed.

**Tests:** `compliance/mcp-connector-acts.test.ts › changes nothing more on a confirmation an earlier call used, and says it already did`.

## Updating the server

`marfa_update_server` updates the server in two calls: a preview that names the release and gives a `confirm` token, and a call with that token, which starts the update `POST /update` starts. A token is refused, as `marfa_delete_connector`'s is, when another credential sends it or five minutes have passed.

### `mcp/update-preview`

When a credential holding `instance.maintain` calls `marfa_update_server` without a `confirm` token, and `POST /update` would start an update, the server MUST answer the release it runs, the release the update would move to and a `confirm` token, and start nothing.

**Reason:** the update restarts the server and drops every connection, so the person agrees to it first.

**Tests:** `compliance/updates-swap.test.ts › previews the release an update would move to with a confirmation, starts nothing, and starts the update on the confirmation`.

### `mcp/update-refused`

If `POST /update` would refuse an update, then the server MUST answer `marfa_update_server` with the tool error code that operation would answer, with the same `details.step`.

**Tests:** `compliance/mcp-instance.test.ts › refuses an update with no newer release found, and one on a server that cannot update itself with the step to take on its host, as POST /update does`.

### `mcp/update-release-bound`

If a `marfa_update_server` call carries a `confirm` token whose preview named a release other than the newest release found when the server decides whether the update starts, then the server MUST answer the tool error code `confirmation_stale` with a new preview, and start nothing.

**Reason:** the person agreed to the release the preview named, not to a newer one found since.

**Tests:** `compliance/updates-swap.test.ts › refuses a confirmation whose preview named a release that a newer one has since replaced, answers a new preview, and starts nothing`.

### `mcp/update-token-unread`

If a `marfa_update_server` call carries a `confirm` token that is not one a preview gave, then the server MUST answer the tool error code `confirmation_stale` and start nothing.

**Tests:** `compliance/mcp-instance.test.ts › refuses a confirmation that is not one, and starts nothing`.

## Confirming the clock

`marfa_maintain` with `action` `confirm_clock` confirms the server's clock (`housekeeping/clock-confirm`) in two calls: a preview of the hold on clean-up with a `confirm` token, and a call with that token. A token is refused, as `marfa_delete_connector`'s is, when another credential sends it or five minutes have passed.

### `mcp/clock-preview`

While the server's clock is more than 7 days later than the trusted time, when `marfa_maintain` is called with `action` `confirm_clock` and no `confirm` token, the server MUST answer the server's time as `server_time`, the trusted time as `trusted_time`, the seconds between them as `gap_seconds`, the jobs that run once the clock is confirmed as `held_jobs`, the time the hold ends by itself as `hold_ends_at` and a `confirm` token, and confirm nothing.

**Reason:** confirming lets the held jobs remove what is old by the server's time, which cannot be undone, so the agent checks the time with the person first.

**Tests:** `compliance/mcp-instance.test.ts › previews the server time, the trusted time, the gap, the jobs that would run and when the hold ends, and confirms the clock on the confirmation`.

### `mcp/clock-preview-not-held`

While the server's clock is not more than 7 days later than the trusted time, when `marfa_maintain` is called with `action` `confirm_clock` and no `confirm` token, the server MUST answer `held` as `false` with no `confirm` token.

**Tests:** `compliance/mcp-instance.test.ts › previews the server time, the trusted time, the gap, the jobs that would run and when the hold ends, and confirms the clock on the confirmation`.

### `mcp/clock-confirmed`

When a `marfa_maintain` call with `action` `confirm_clock` carries a `confirm` token whose preview showed the hold that stands, the server MUST take the clock's time as the trusted time and answer it as `confirmed_at`.

**Tests:** `compliance/mcp-instance.test.ts › previews the server time, the trusted time, the gap, the jobs that would run and when the hold ends, and confirms the clock on the confirmation`.

### `mcp/clock-jumped`

If the server's clock has jumped since the preview that gave a `confirm_clock` call's unexpired `confirm` token, then the server MUST answer the tool error code `confirmation_stale` with a new preview, and confirm nothing.

**Reason:** the person agreed to the time the preview showed, not to the time the clock reads after a jump.

**Tests:** `compliance/mcp-instance.test.ts › refuses a confirmation once the clock jumped since the preview, answering a new preview and confirming nothing`.

### `mcp/clock-nothing-held`

If nothing is held when a `confirm_clock` call carries a `confirm` token, then the server MUST answer the tool error code `confirmation_stale` and confirm nothing.

**Tests:** `compliance/mcp-instance.test.ts › refuses a confirmation once nothing is held, and confirms nothing`.

### `mcp/clock-repeated`

When a `confirm_clock` call carries a `confirm` token that an earlier call by the same credential used, within five minutes of the preview, the server MUST answer `already_done` as `true` and confirm nothing more.

**Tests:** `compliance/mcp-instance.test.ts › previews the server time, the trusted time, the gap, the jobs that would run and when the hold ends, and confirms the clock on the confirmation`.

## Removing a copy of a file

`marfa_remove_file_copy` removes one store's copy of a file, as `DELETE /blobs/{hash}/copies/{store}` does, in two calls: a preview with a `confirm` token, and a call that sends the same `hash` and `store_id` with that token. The statements under "A confirmation of a removal or an adopt" hold for it too.

### `mcp/copy-remove-preview`

When `marfa_remove_file_copy` is called without `confirm`, the server MUST NOT remove the copy or delete its bytes.

**Tests:** `compliance/mcp-file-acts.test.ts › removes nothing without a confirmation, and previews the copy, the copies that stay and what becomes of its bytes`.

### `mcp/copy-remove-preview-shows`

When `marfa_remove_file_copy` previews, the server MUST answer under `file` the file's `hash` and `size_bytes`, under `copy` the store's copy with its `store_id`, `kind`, `written`, `recorded_at` and `verified_at`, under `other_copies` each other copy the same way, under `min_copies` the number of copies the instance keeps, and under `bytes` `deleted` where the server wrote the copy's bytes or `kept` where it did not.

**Reason:** the person agrees to what the removal does to the store, and a copy the server did not write keeps its bytes (`stores/delete-only-written`).

**Tests:** `compliance/mcp-file-acts.test.ts › removes nothing without a confirmation, and previews the copy, the copies that stay and what becomes of its bytes`, `› removes a copy the server did not write and keeps its bytes in the store`.

### `mcp/copy-remove-preview-refused`

If removing the copy would leave fewer copies than the instance keeps, then the server MUST refuse the `marfa_remove_file_copy` preview with the tool error code `copies_below_minimum`.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a preview that would leave fewer copies than the instance keeps`.

### `mcp/copy-remove-confirmed`

When `marfa_remove_file_copy` is called with the `confirm` token its preview gave, by the same credential, within five minutes, while the store records the copy the preview read, the server MUST remove the copy as `DELETE /blobs/{hash}/copies/{store}` does and answer `removed` as `true`.

**Tests:** `compliance/mcp-file-acts.test.ts › removes the copy and deletes its bytes with the confirmation the preview gave`.

### `mcp/copy-remove-bytes`

When `marfa_remove_file_copy` removes a copy, the server MUST answer under `bytes` `deleted` where it wrote the copy's bytes and has deleted them, `queued` where it wrote them and their deletion waits for a later run, or `kept` where it did not write them.

**Tests:** `compliance/mcp-file-acts.test.ts › removes the copy and deletes its bytes with the confirmation the preview gave`, `› says the bytes are queued when the store cannot delete them yet, and deleted once a later run has`, `› removes a copy the server did not write and keeps its bytes in the store`.

### `mcp/copy-remove-changed`

If the store no longer records the copy the `marfa_remove_file_copy` preview read, records it with another answer for whether the server wrote it, or is an object store that records it in another object, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale`, and with a new preview where the store records a copy of the file that the instance could remove.

**Reason:** whether the server wrote the copy decides whether its bytes are deleted, and an object store keeps each copy the server writes in an object of its own, so the confirmation covers the copy the preview showed and no other.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a confirmation once the copy was removed since the preview, without a new preview`, `› refuses a confirmation once the object store holds the copy in another object since the preview, with a new preview`, `› refuses a confirmation once the server wrote the copy it did not write at the preview, with a new preview`, `› refuses a confirmation once the copy changed and removing it would leave fewer copies than the instance keeps, without a new preview`.

### `mcp/copy-remove-recorded-again`

When a disk or folder store's copy was removed and then recorded again with the same answer for whether the server wrote it since a `marfa_remove_file_copy` preview, the server MUST remove it on the confirmation.

**Reason:** a disk or folder store keeps a file's copy under the file's hash, so the copy placed again is the one the preview showed.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a confirmation once the copy was removed since the preview, without a new preview`.

### `mcp/copy-remove-repeated`

When a call to `marfa_remove_file_copy` carries a `confirm` token that an earlier call by the same credential used to remove the copy, within five minutes of the preview, the server MUST answer `removed` and `already_done` as `true`, `recorded` as whether the store records a copy of the file now, and `bytes` as the removed copy's bytes stand now: `kept` where the server did not write them, `queued` while their deletion waits, `deleted` where the store is attached and records no copy of the file and no deletion waits, and no `bytes` otherwise.

**Reason:** a client that did not see the first answer learns what the removal left, read when it asks rather than when the removal ran.

**Tests:** `compliance/mcp-file-acts.test.ts › changes nothing more on a confirmation an earlier call used, and says what the copy is now`, `› says the bytes are queued when the store cannot delete them yet, and deleted once a later run has`, `› removes a copy the server did not write and keeps its bytes in the store`.

### `mcp/copy-remove-stores-unasked`

If a call to `marfa_remove_file_copy` carries a `confirm` token that another credential got, that expired, or that a preview of another file or store gave, then the server MUST answer it without waiting for any store to answer.

**Reason:** the server judges the token before it asks the stores whether they hold the file, so a token that does not hold keeps no store busy.

**Tests:** `compliance/mcp-file-acts.test.ts › answers a confirmation that does not hold while the stores do not answer, and waits on them for one that holds`.

## Adopting the backup folder

`marfa_adopt_backup_folder` adopts the backup folder as a new store, as `POST /backups/folder/adopt` does, in two calls: a preview with a `confirm` token, and a call that sends that token. The statements under "A confirmation of a removal or an adopt" hold for it too.

### `mcp/adopt-preview`

When `marfa_adopt_backup_folder` is called without `confirm`, the server MUST NOT adopt the folder or write a store's marker in it.

**Tests:** `compliance/mcp-file-acts.test.ts › adopts nothing without a confirmation, and previews what adopting forgets and clears`.

### `mcp/adopt-preview-shows`

When `marfa_adopt_backup_folder` previews, the server MUST answer under `folder` the backup folder, under `files_folder` this instance's files folder in it, under `replaces_store_id` the store it recorded there, under `forgets` the names of that store's backups in `backups` and of the backups it found there in `found_backups`, as many of each as fit, with `backups_left_out` and `found_backups_left_out` counting the rest when any are left out, and the number of that store's file copies in `file_copies`, and under `last_backup` the `name` and `at` of the last backup the instance records, or `null` where it records none.

**Reason:** the person agrees to everything the adopt forgets, and the adopt clears the record of the last backup, so the instance shows no backup until the next one.

**Tests:** `compliance/mcp-file-acts.test.ts › adopts nothing without a confirmation, and previews what adopting forgets and clears`.

### `mcp/adopt-preview-refused`

If the backup folder's files folder holds the marker of the store the server recorded there, then the server MUST refuse the `marfa_adopt_backup_folder` preview with the tool error code `conflict`.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a preview while the folder holds the store recorded there`.

### `mcp/adopt-preview-claimed`

Where the file system that holds the backup folder's files folder takes no file locks, if that files folder holds the claim of an adopt, then the server MUST refuse the `marfa_adopt_backup_folder` preview with the tool error code `conflict` and a message that names the claim's file.

**Reason:** an adopt does not write its claim over another there (`instance/backup-folder-unlocked-claim-kept`), so a confirmation could never be used. The person stops any other server that uses the folder, then removes the file.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a preview of a files folder that takes no locks and holds an adopt's claim, naming the claim's file, where a folder that takes locks is previewed`.

### `mcp/adopt-preview-deletions`

When `marfa_adopt_backup_folder` previews, the server MUST answer under `forgets` in `pending_deletions` the number of deletions of file bytes it has queued in the store it recorded at the backup folder.

**Reason:** the adopt forgets those deletions, so the bytes they would delete stay on the old disk.

**Tests:** `compliance/mcp-file-acts.test.ts › adopts nothing without a confirmation, and previews what adopting forgets and clears`, `› counts the deletions queued in the replaced store and the files that failed to copy to it, and refuses a confirmation once a deletion ran since the preview`.

### `mcp/adopt-preview-copy-failures`

When `marfa_adopt_backup_folder` previews, the server MUST answer under `forgets` in `copy_failures` the number of files whose copy to the store it recorded at the backup folder failed.

**Tests:** `compliance/mcp-file-acts.test.ts › adopts nothing without a confirmation, and previews what adopting forgets and clears`, `› counts the deletions queued in the replaced store and the files that failed to copy to it, and refuses a confirmation once a deletion ran since the preview`.

### `mcp/adopt-preview-purges`

When `marfa_adopt_backup_folder` previews, the server MUST answer in `files_to_purge` the number of files that a backup it recorded or found in the store at the backup folder names and that nothing else keeps.

**Reason:** the adopt forgets those backups, so the server stops holding the files they name (`instance/backup-folder-adopt-backups`) and purges these as it purges any file nothing names, from every store.

**Tests:** `compliance/mcp-file-acts.test.ts › adopts nothing without a confirmation, and previews what adopting forgets and clears`, `› counts the files only the forgotten backups keep, and refuses a confirmation once another one is left to them since the preview`.

### `mcp/adopt-confirmed`

When `marfa_adopt_backup_folder` is called with the `confirm` token its preview gave, by the same credential, within five minutes, while the folder and what adopting forgets stand as the preview read them, the server MUST adopt the folder as `POST /backups/folder/adopt` does and answer `adopted` as `true`, the new store in `store_id`, the store it replaced in `replaced_store_id`, the numbers of backups and file copies it forgot in `backups_forgotten` and `copies_forgotten`, and `folder` and `files_folder`.

**Tests:** `compliance/mcp-file-acts.test.ts › adopts the folder with the confirmation the preview gave, writes its marker and clears the last backup`.

### `mcp/adopt-marked`

When `marfa_adopt_backup_folder` adopts the folder, the server MUST answer `marked` as `true` where the files folder took the new store's marker, `false` with the error in `marker_error` where writing the marker failed, or `null` where the folder did not answer in time.

**Reason:** the record of the new store commits before the marker is written, so the adopt stands either way, and backups go to the folder only once it holds the marker.

**Tests:** `compliance/mcp-file-acts.test.ts › adopts the folder with the confirmation the preview gave, writes its marker and clears the last backup`, `› says the marker was not written when the files folder refuses it, with the error, and marked once it is writable`, `› says the marker is unknown when the folder does not answer in time, and marked once it has`.

### `mcp/adopt-folder-changed`

When `marfa_adopt_backup_folder` adopts the folder and the folder answered, the server MUST answer `folder_changed` as `true` where the folder read otherwise once the marker was written than when the adopt took it, or could not be read again, and `false` otherwise.

**Reason:** the person learns that the folder that took the marker may not be the one they agreed to adopt.

**Tests:** `compliance/mcp-file-acts.test.ts › adopts the folder with the confirmation the preview gave, writes its marker and clears the last backup`, `› says the folder changed when an entry appeared in it while the marker was written`.

### `mcp/adopt-changed-folder`

If the backup folder was replaced at its path, or an entry was added, removed or replaced in it, in its `files` folder or in this instance's files folder, other than an entry the operating system or the server makes, since a `marfa_adopt_backup_folder` preview, then the server MUST refuse the call that confirms it, making nothing in the folder, with the tool error code `confirmation_stale` and a new preview with a `confirm` token of its own.

**Reason:** the person agreed to adopt the folder the preview read, and a disk mounted or swapped in its place since is another folder, which a refused call leaves as it found it.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a confirmation once another folder took the backup folder's path since the preview, with a new preview`, `› refuses a confirmation once an entry was added to the folder since the preview`.

### `mcp/adopt-system-entries`

When the only entries added to or removed from the backup folder since a `marfa_adopt_backup_folder` preview are ones the operating system makes, such as `.DS_Store`, `._` files and `.Spotlight-V100`, the server MUST adopt the folder on the confirmation.

**Reason:** a desktop that only opened the folder adds these, and the folder is the same one.

**Tests:** `compliance/mcp-file-acts.test.ts › adopts on a confirmation after the operating system added its own entries to the folder`.

### `mcp/adopt-empty-folders`

When the `files` folder or this instance's files folder was missing at a `marfa_adopt_backup_folder` preview and is an empty folder on the backup folder's own device at the call that confirms it, the server MUST adopt the folder on the confirmation.

**Reason:** the adopt makes these folders empty where they are missing, so an empty one made in between changes nothing the person agreed to, while a link or another volume in its place does.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a confirmation once another store's marker appeared in the files folder since the preview, without a new preview`.

### `mcp/adopt-changed-copies`

If the number of file copies, of queued deletions or of failed copies the replaced store records, or the number of files to purge, changed since a `marfa_adopt_backup_folder` preview, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale` and a new preview.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a confirmation once a copy the replaced store records was removed since the preview`, `› counts the deletions queued in the replaced store and the files that failed to copy to it, and refuses a confirmation once a deletion ran since the preview`, `› counts the files only the forgotten backups keep, and refuses a confirmation once another one is left to them since the preview`.

### `mcp/adopt-refused-stale`

If a call to `marfa_adopt_backup_folder` carries a `confirm` token that holds and the server refuses the adopt for what the folder or the record holds now, with an outcome it knows and with no claim of the call left in the folder, then the server MUST answer the tool error code `confirmation_stale`, with a new preview where the folder can be previewed.

**Reason:** the stale answer tells the client that this call adopted nothing and that it needs the person to agree to what a new preview shows.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a confirmation once another store's marker appeared in the files folder since the preview, without a new preview`.

### `mcp/adopt-claim-kept`

If a call to `marfa_adopt_backup_folder` that carries a `confirm` token adopts nothing and leaves the claim it made in the backup folder, or the folder did not answer in time once the claim was made, then the server MUST answer a tool error code other than `confirmation_stale`, with a message that says the folder keeps or may keep the claim.

**Reason:** `confirmation_stale` tells the client that the call changed nothing, and a claim left in the folder is a change the person may need to clear. A claim the folder has not answered goes on after the server stops waiting.

**Tests:** `compliance/mcp-file-acts.test.ts › answers the refusal, not a stale confirmation, when a confirmation that no longer holds leaves its claim in the folder`, `› answers that the folder may keep the claim, not a stale confirmation, when the claim does not answer in time, and so does the adopt door`.

### `mcp/adopt-repeated`

When a call to `marfa_adopt_backup_folder` carries a `confirm` token that an earlier call by the same credential used, within five minutes of the preview, the server MUST answer `adopted` and `already_done` as `true`, the store the server records at the backup folder now in `store_id`, and in `marked` whether the files folder holds that store's marker now, or `null` where the folder does not answer in time or cannot be read.

**Tests:** `compliance/mcp-file-acts.test.ts › changes nothing more on an adopt's confirmation an earlier call used, and reads the folder now`, `› says the marker is unknown when the folder does not answer in time, and marked once it has`, `› answers already done to a call with a confirmation that another call spent while it waited`.

## Restoring a backup

`marfa_restore_backup` restores one backup by its `instance_id` and `name`, as `POST /backups/{instance_id}/{name}/restore` does, in two calls: a preview with a `confirm` token, and a call that sends that token with the same arguments.

The server holds in memory the outcome of each restore the tool started that restored, from the restore's end until five minutes after it or until its token expires, whichever is later. This section calls that time the restore's outcome window. A restart of the server ends every outcome window.

### `mcp/restore-preview`

When `marfa_restore_backup` is called without `confirm`, the server MUST NOT restore anything.

**Tests:** `compliance/mcp-restore.test.ts › restores nothing without a confirmation, and previews what the backup holds and that a restore only adds`.

### `mcp/restore-preview-shows`

When `marfa_restore_backup` previews, the server MUST answer the backup's `instance_id` and `name`, the `created_at` and `written_by` its archive manifest records, its size in `size_bytes`, under `holds` each count its archive manifest records, in `from_this_instance` whether this instance took it, in `adds` that a restore adds what the instance lacks and changes nothing it holds, and in `not_restored` what no restore carries.

**Reason:** the person agrees to a restore knowing what it would add and what they must set again after it.

**Tests:** `compliance/mcp-restore.test.ts › restores nothing without a confirmation, and previews what the backup holds and that a restore only adds`.

### `mcp/restore-preview-missing-files`

While the instance's backups go to a backup folder, when `marfa_restore_backup` previews, the server MUST answer in `missing_files` each file the backup needs that the instance does not hold whole and the folder holds no copy of at the size the backup recorded, as many as fit, with `missing_files_left_out` counting the rest when any are left out.

**Reason:** a restore of such a backup is refused with `backup_files_missing` unless `allow_missing_files` is `true` (`instance/backup-folder-restore-lacking`), so the person decides before the confirmation whether to put the files back or restore without them. The preview reads no file whole, so it judges the folder's copies by presence and size. With `allow_missing_files` `true`, the confirmation binds the files the preview found the folder lacking (`mcp/restore-missing-changed`), and a copy found damaged on reading, or a file lost while the restore runs, is also left out and named in `blobs_missing` (`instance/backup-restore-allow-missing`): the flag consents to restoring without files the folder cannot supply, and `blobs_missing` reports every one.

**Tests:** `compliance/mcp-restore.test.ts › lists in the preview the files the backup folder lacks, refuses the confirmation without allow_missing_files and restores with it`, `› answers a stale confirmation with a new preview when the files the backup folder lacks differ from the preview's, with allow_missing_files`, `› restores without a file whose copy in the backup folder is damaged at the right size, and names it in blobs_missing, with allow_missing_files`.

### `mcp/restore-preview-kept`

When `marfa_restore_backup` previews, the server MUST answer in `types_kept` and `edge_types_kept` the types and edge types that a restore of the backup would name there (`archive/restore-definition-kept`, `archive/restore-edge-type-name-held`), as many as fit, with `types_kept_left_out` and `edge_types_kept_left_out` counting the rest when any are left out.

**Reason:** the person learns before the restore that the instance's own definitions stay, and which differ from the backup's.

**Tests:** `compliance/mcp-restore.test.ts › names in the preview each type the instance defines differently from the backup, as the restore then does`.

### `mcp/restore-preview-previous`

When `marfa_restore_backup` previews a backup another instance took, the server MUST answer `previous_instance` as the restore door answers it.

**Reason:** the person learns before the restore that the backups and file copies of that instance stay where it keeps them.

**Tests:** `compliance/mcp-restore.test.ts › previews a backup another instance took with where that instance keeps its backups, and restores it`.

### `mcp/restore-not-found`

If `marfa_restore_backup` names a backup the restore door would answer `404 backup_not_found` for, then the server MUST answer the tool error code `backup_not_found`.

**Tests:** `compliance/mcp-restore.test.ts › restores nothing without a confirmation, and previews what the backup holds and that a restore only adds`.

### `mcp/restore-refused-as-door`

If the restore door would refuse a restore of the backup `marfa_restore_backup` names, with the arguments the call sends, for what the backup or the instance holds, then the server MUST answer, to a preview or to a call with a `confirm` token that holds, the tool error code the door answers.

**Reason:** the tool is another door to the same restore, so a backup with a part missing, or with files the folder lacks, is refused the same way.

**Tests:** `compliance/mcp-restore.test.ts › keeps the confirmation unspent when the restore is refused for a missing part, and restores on it once the part is back`, `› lists in the preview the files the backup folder lacks, refuses the confirmation without allow_missing_files and restores with it`.

### `mcp/restore-step-up-recent`

When an app's access token whose browser session began within the recent sign-in window of `keys-and-oauth/step-up-recent` calls `marfa_restore_backup`, the server MUST preview or restore as the call asks.

**Reason:** the restore door admits such a token, so the same credential may restore through the tool.

**Tests:** `compliance/mcp-restore.test.ts › restores the backup with the confirmation the preview gave and answers the counts the restore door answers`.

### `mcp/restore-step-up-refused`

If an app's access token whose browser session began more than 900 seconds before the call calls `marfa_restore_backup`, then the server MUST answer the tool error code `insufficient_user_authentication` with `details.max_age` set to `900`, and write nothing but the app's own consent mark of `mcp/settings-step-up-renewal`.

**Reason:** a restore needs a recent sign-in at its door (`keys-and-oauth/step-up-challenge`). The check is made on the preview too, so the person signs in again before agreeing, and again on the confirmation, since the sign-in may lapse between the two.

**Tests:** `compliance/mcp-restore.test.ts › refuses an app whose sign-in is no longer recent, on the preview and on the confirmation, and restores nothing`.

### `mcp/restore-step-up-key`

If an API key calls `marfa_restore_backup`, then the server MUST answer the tool error code `app_sign_in_required` and restore nothing.

**Reason:** a key has no sign-in to renew (`keys-and-oauth/step-up-key-refused`).

**Tests:** `compliance/mcp-restore.test.ts › refuses a key with app_sign_in_required, on the preview and on the confirmation, and restores nothing`.

### `mcp/restore-confirmed`

When `marfa_restore_backup` is called with the `confirm` token its preview gave, by the same credential, within five minutes of the preview, with the same `allow_missing_files`, while the backup's manifest stands as the preview read it and, where `allow_missing_files` is `true` and backups go to a backup folder, while the files the preview found the folder lacking, judged by presence and size as `mcp/restore-preview-missing-files` judges them, are still those it listed in `missing_files`, the server MUST restore the backup as the restore door does and answer `status` `restored`, `restored` `true` and the counts the door answers.

**Reason:** the confirmation binds the files the preview found the folder lacking, by presence and size. With `allow_missing_files` `true`, a copy found damaged on reading, or a file lost while the restore runs, is also left out and named in `blobs_missing`, as the door does (`instance/backup-restore-allow-missing`): the flag consents to restoring without files the folder cannot supply, and `blobs_missing` reports every one.

**Tests:** `compliance/mcp-restore.test.ts › restores the backup with the confirmation the preview gave and answers the counts the restore door answers`, `› previews a backup another instance took with where that instance keeps its backups, and restores it`, `› answers a stale confirmation with a new preview when the files the backup folder lacks differ from the preview's, with allow_missing_files`, `› restores without a file whose copy in the backup folder is damaged at the right size, and names it in blobs_missing, with allow_missing_files`.

### `mcp/restore-outlasts-token`

When a restore that `marfa_restore_backup` started on a `confirm` token sent within five minutes of its preview still runs when those five minutes end, the server MUST commit it as `mcp/restore-confirmed` says.

**Reason:** the five minutes are judged when the call is made, since reading a large backup and placing its files can take longer than that.

**Tests:** `compliance/mcp-restore.test.ts › restores on a confirmation whose five minutes end while the restore runs, keeps its outcome five minutes after it ends, and then answers stale`.

### `mcp/restore-repeated`

When a call to `marfa_restore_backup` carries a `confirm` token that an earlier restore by the same credential spent, within five minutes of the preview or within that restore's outcome window, the server MUST answer `restored` and `already_done` as `true` and restore nothing more.

**Reason:** the server records a spent token in its database until the token expires, and holds the outcome window only in memory, so after a restart a call within five minutes of the preview answers `already_done` without the counts.

**Tests:** `compliance/mcp-restore.test.ts › restores the backup with the confirmation the preview gave and answers the counts the restore door answers`, `› answers already done to a spent confirmation after the server restarts`, `› restores on a confirmation whose five minutes end while the restore runs, keeps its outcome five minutes after it ends, and then answers stale`.

### `mcp/restore-changed`

If a call to `marfa_restore_backup` carries a `confirm` token that holds, and the backup's manifest no longer reads as the preview read it, then the server MUST answer the tool error code `confirmation_stale` with a new preview and restore nothing.

**Reason:** a backup can be replaced under the same name, as when a folder is copied back from elsewhere, and the person agreed to the one the preview showed.

**Tests:** `compliance/mcp-restore.test.ts › answers a stale confirmation with a new preview when the backup was replaced under the same name`.

### `mcp/restore-missing-changed`

If a call to `marfa_restore_backup` carries a `confirm` token whose preview was asked with `allow_missing_files` `true` while backups go to a backup folder, and the files the folder lacks, judged by presence and size as `mcp/restore-preview-missing-files` judges them before any file is read, are not those the preview listed in `missing_files`, then the server MUST answer the tool error code `confirmation_stale` with a new preview and restore nothing.

**Reason:** the confirmation binds the files the preview found the folder lacking, by presence and size. A copy found damaged on reading, or a file lost while the restore runs, does not make the confirmation stale: it is also left out and named in `blobs_missing` (`mcp/restore-confirmed`), since the flag consents to restoring without files the folder cannot supply, and `blobs_missing` reports every one.

**Tests:** `compliance/mcp-restore.test.ts › answers a stale confirmation with a new preview when the files the backup folder lacks differ from the preview's, with allow_missing_files`, `› restores without a file whose copy in the backup folder is damaged at the right size, and names it in blobs_missing, with allow_missing_files`.

### `mcp/restore-flag-changed`

If a call to `marfa_restore_backup` carries a `confirm` token whose preview was asked with another `allow_missing_files`, then the server MUST answer the tool error code `confirmation_stale` with a new preview and restore nothing.

**Reason:** leaving files out is part of what the person agreed to.

**Tests:** `compliance/mcp-restore.test.ts › answers a stale confirmation with a new preview when allow_missing_files differs from the preview's`.

### `mcp/restore-other-target`

If a call to `marfa_restore_backup` carries a `confirm` token that a preview of another backup gave, or that a preview gave another credential, then the server MUST answer the tool error code `confirmation_stale` without a new preview and restore nothing.

**Tests:** `compliance/mcp-restore.test.ts › refuses as stale, without a preview, a confirmation of another backup, another credential or one past five minutes`.

### `mcp/restore-expired`

If a call to `marfa_restore_backup` carries a `confirm` token from a preview more than five minutes earlier, and no restore this server started on it is running or within its outcome window, then the server MUST answer the tool error code `confirmation_stale` without a new preview and restore nothing.

**Tests:** `compliance/mcp-restore.test.ts › refuses as stale, without a preview, a confirmation of another backup, another credential or one past five minutes`, `› restores on a confirmation whose five minutes end while the restore runs, keeps its outcome five minutes after it ends, and then answers stale`.

### `mcp/restore-spent-on-commit`

If a restore that `marfa_restore_backup` started on a `confirm` token fails before it commits, then the server MUST restore on the same token when a call sends it again within five minutes of the preview.

**Reason:** the token is recorded as used in the transaction of the restore it allowed, so a restore that never happened does not use it up. The call that sends it again is held to the recent sign-in again.

**Tests:** `compliance/mcp-restore.test.ts › keeps the confirmation unspent when the restore is refused for a missing part, and restores on it once the part is back`.

### `mcp/restore-running`

If the restore that a call to `marfa_restore_backup` started has not ended 25 seconds after the call, then the server MUST answer `status` `running` and a `next` that says to call again with the same token for the outcome.

**Reason:** a client may end a tool call that takes longer than a minute or so, and a restore of a large instance takes longer than that.

**Tests:** `compliance/mcp-restore.test.ts › answers running while the restore outlasts the wait, again while it runs, and its outcome once it ends`.

### `mcp/restore-runs-on`

When a call to `marfa_restore_backup` that started a restore answers `running`, or its client ends the call, the server MUST go on with the restore.

**Reason:** a restore stopped part way would leave its work to be done again on a token the person already agreed to.

**Tests:** `compliance/mcp-restore.test.ts › answers running while the restore outlasts the wait, again while it runs, and its outcome once it ends`.

### `mcp/restore-outcome-repeat`

When a call to `marfa_restore_backup` carries the `confirm` token of a restore this server started and has not restarted since, the server MUST answer `status` `running` while that restore runs, its counts as `mcp/restore-confirmed` answers them with `already_done` `true` within the outcome window of a restore that restored, and its refusal to a call made while a restore that was refused ran.

**Reason:** the call that started the restore may have answered `running`, so a later call with the same token is how the agent learns the outcome. A refused restore spent nothing and keeps no outcome, so a call after its refusal is answered may start it again (`mcp/restore-spent-on-commit`).

**Tests:** `compliance/mcp-restore.test.ts › answers running while the restore outlasts the wait, again while it runs, and its outcome once it ends`, `› restores on a confirmation whose five minutes end while the restore runs, keeps its outcome five minutes after it ends, and then answers stale`.

### `mcp/restore-once`

When calls to `marfa_restore_backup` by the same credential send the same `confirm` token while a restore started on it runs, the server MUST NOT start another restore on it.

**Reason:** two agents, or one that retries, may confirm the same token at once, and the person agreed to one restore.

**Tests:** `compliance/mcp-restore.test.ts › starts one restore for calls that send the same confirmation at once`.

## A confirmation of a removal or an adopt

These statements hold for `marfa_remove_file_copy` and `marfa_adopt_backup_folder`.

### `mcp/file-acts-destructive`

When the server lists `marfa_remove_file_copy` or `marfa_adopt_backup_folder`, the server MUST annotate it with `destructiveHint` `true` and `readOnlyHint` `false`.

**Reason:** neither change can be undone.

**Tests:** `compliance/mcp.test.ts › marks narrowing an app, purging, deleting a connector, retiring an endpoint, ending a sign-in, removing a copy of a file, adopting the backup folder, restoring a backup, the maintenance tool and changing settings as destructive, the other owner-task changes as not, and each listing tool as read-only`.

### `mcp/file-acts-other-credential`

If a call carries a `confirm` token a preview gave another credential, then the server MUST refuse the call with the tool error code `confirmation_stale` and without a new preview.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a confirmation another credential got`.

### `mcp/file-acts-expired`

If a call carries a `confirm` token from a preview more than five minutes earlier, then the server MUST refuse the call with the tool error code `confirmation_stale` and without a new preview.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a confirmation once five minutes have passed since the preview`.

### `mcp/file-acts-other-target`

If a call to `marfa_remove_file_copy` carries a `confirm` token that a preview of another file or another store gave, or a call carries a token that a preview of the other tool gave, then the server MUST refuse the call with the tool error code `confirmation_stale` and without a new preview.

**Tests:** `compliance/mcp-file-acts.test.ts › refuses a confirmation sent for another file, store or tool`.

### `mcp/file-acts-atomic`

If a call with a `confirm` token that holds fails after it has begun its change, then the server MUST leave the copy record, the stores, the backups it records and the folder's marker as they were.

**Reason:** a person who agreed to a change must not find part of it done.

**Tests:** `compliance/mcp-file-acts.test.ts › leaves the copy, the folder and the confirmation as they were when the confirmed change fails, and changes them without the fault`.

### `mcp/file-acts-spent-on-commit`

If a call fails before its change commits, then the server MUST make the change on the same `confirm` token when it is sent again within five minutes.

**Reason:** a token is recorded as used in the transaction of the change it allowed, so a change that never happened does not use it up.

**Tests:** `compliance/mcp-file-acts.test.ts › leaves the copy, the folder and the confirmation as they were when the confirmed change fails, and changes them without the fault`.

### `mcp/file-acts-single-use`

If a call carries a `confirm` token that an earlier call already used, then the server MUST NOT change anything on it.

**Tests:** `compliance/mcp-file-acts.test.ts › changes nothing more on a confirmation an earlier call used, and says what the copy is now`, `› changes nothing more on an adopt's confirmation an earlier call used, and reads the folder now`.

## Moving items to another type

`marfa_move_items` moves every item of one type to another in two calls, as `marfa_delete` trashes: a preview that names the items the move would take, with a `confirm` token, and a call with that token, which starts the move as a job. A token is refused, as `marfa_delete`'s is, when another credential sends it or five minutes have passed.

### `mcp/move-preview`

When `marfa_move_items` is called without `confirm`, the server MUST NOT move any item.

**Tests:** `compliance/mcp.test.ts › moves nothing when called without a confirmation, and refuses a confirmation when what would move changed`.

### `mcp/move-plan-changed`

If the items a `marfa_move_items` call would move, or the settings that name the type it moves them from, changed since the preview that gave its `confirm` token, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Reason:** the person agreed to what the preview showed, not to what the move would take now.

**Tests:** `compliance/mcp.test.ts › moves nothing when called without a confirmation, and refuses a confirmation when what would move changed`, `› refuses a move confirmation once a setting names the type after the preview`.

### `mcp/move-confirm-listed`

When a `marfa_move_items` call with a valid `confirm` token starts a move whose job rewrites settings, the server MUST rewrite, of what `types/move-settings` names, only the settings the preview that gave the token listed, each named by its kind, ID and field.

**Reason:** the job finishes after the person agreed to the move, and a setting made while it ran is one the preview never showed them (`types/move-confirm-listed`).

**Tests:** `compliance/bulk-job-meanwhile.test.ts › rewrites only the settings a marfa_move_items preview listed, and answers each one made while it ran`.

### `mcp/move-confirm-left`

When the job a confirmed `marfa_move_items` call started finishes, the server MUST answer in `job.result.settings_left` each setting that names the type then and that the preview did not list.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › rewrites only the settings a marfa_move_items preview listed, and answers each one made while it ran`.

### `mcp/move-confirm-left-blocks-none`

When a `marfa_move_items` call with a valid `confirm` token starts a move, the server MUST NOT hold back the rewrite of a listed setting because of a setting the preview did not list, unless the folder or view that holds both is refused as `mcp/move-confirm-refused` says.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › rewrites only the settings a marfa_move_items preview listed, and answers each one made while it ran`, `› leaves a listed folder a marfa_move_items move can't rewrite, says why, and rewrites the other listed settings`.

### `mcp/move-confirm-refused`

If the rewrite of a folder, view or webhook that the preview of a confirmed `marfa_move_items` call listed is refused once its job has run, by its own operation or as `types/move-blocked` says, then the server MUST NOT change that folder, view or webhook.

**Reason:** a folder or view can change while the job runs so that rewriting only what the preview showed would break its own checks (`types/move-confirm-refused`).

**Tests:** `compliance/bulk-job-meanwhile.test.ts › leaves a listed folder a marfa_move_items move can't rewrite, says why, and rewrites the other listed settings`, `› leaves a listed view a marfa_move_items move can no longer rewrite, and rewrites the other listed settings`.

### `mcp/move-confirm-refused-left`

If the rewrite of a folder, view or webhook that the preview of a confirmed `marfa_move_items` call listed is refused once its job has run, as `mcp/move-confirm-refused` says, then the server MUST answer each of its listed settings in `job.result.settings_left`, with the refusal's `code`, `message` and `details` in that entry's `error`.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › leaves a listed folder a marfa_move_items move can't rewrite, says why, and rewrites the other listed settings`, `› leaves a listed view a marfa_move_items move can no longer rewrite, and rewrites the other listed settings`.

### `mcp/move-confirm-refused-others`

If the rewrite of a folder, view or webhook that the preview of a confirmed `marfa_move_items` call listed is refused once its job has run, as `mcp/move-confirm-refused` says, then the server MUST rewrite the other listed settings and set `job.result.settings_rewritten` to `true`.

**Reason:** the person agreed to each setting listed, and one that can't be rewritten says nothing against the rest.

**Tests:** `compliance/bulk-job-meanwhile.test.ts › leaves a listed folder a marfa_move_items move can't rewrite, says why, and rewrites the other listed settings`, `› leaves a listed view a marfa_move_items move can no longer rewrite, and rewrites the other listed settings`.

## Importing and exporting spreadsheets

`marfa_import`, `marfa_transfer` and `marfa_export` start, read, confirm and cancel the transfers `transfers.md` states.

### `mcp/import-previews`

When `marfa_import` is called, the server MUST answer the transfer with its `id` and its preview once it is `previewed`.

**Reason:** the person sees what an import would do before an agent writes many records at once.

**Tests:** `compliance/mcp-transfers.test.ts › reads inline content, saves no item, and answers the transfer's ID with its preview`.

### `mcp/import-saves-nothing`

When `marfa_import` is called, the server MUST save no item and no row.

**Reason:** an import writes only after `marfa_transfer` confirms it.

**Tests:** `compliance/mcp-transfers.test.ts › reads inline content, saves no item, and answers the transfer's ID with its preview`.

### `mcp/import-no-confirm`

If a `marfa_import` call names `confirm`, then the server MUST refuse it with the tool error code `validation_error`.

**Reason:** an agent confirms by a second call, `marfa_transfer` with `action` `confirm`, after the person has agreed.

**Tests:** `compliance/mcp-transfers.test.ts › refuses a call that names confirm`.

### `mcp/import-content-encoding`

If a `marfa_import` call names both `content` and `encoding`, then the server MUST refuse it with the tool error code `validation_error` naming both fields and start no transfer.

**Reason:** this is the refusal of `transfers/start-content-encoding`, which an agent that has only MCP meets here.

**Tests:** `compliance/mcp-transfers.test.ts › refuses a call that sends content with an encoding, and starts no transfer`.

### `mcp/transfer-confirm`

When `marfa_transfer` is called with `action` `confirm` for a previewed import, the server MUST write what the preview showed.

**Tests:** `compliance/mcp-transfers.test.ts › writes what a previewed import showed when called with confirm, and reads the same report by ID`.

### `mcp/transfer-confirm-report`

When `marfa_transfer` is called with `action` `confirm` for a previewed import, the server MUST answer the transfer with its report once the transfer has ended.

**Tests:** `compliance/mcp-transfers.test.ts › writes what a previewed import showed when called with confirm, and reads the same report by ID`.

### `mcp/transfer-undo-capped`

If the `undo` lists of a report that `marfa_transfer` answers are longer than fit in an answer, then the server MUST cut each list short and answer the count it left out as `<list>_left_out`, where `<list>` is the list's name.

**Reason:** an import of a thousand items lists every ID that undoes it, and the answer stays within what a client hands to the model whole (`mcp/page-fits`). The whole of the report is read with `GET /transfers/{id}`.

**Tests:** `compliance/mcp-transfers.test.ts › cuts a report's undo lists to fit the answer and counts what it left out, while the API holds them all`.

### `mcp/transfer-cancel`

When `marfa_transfer` is called with `action` `cancel` for a previewed import, the server MUST end the transfer as `canceled` and save no item.

**Tests:** `compliance/mcp-transfers.test.ts › stops a previewed import when called with cancel`.

### `mcp/transfer-cancel-says`

When `marfa_transfer` is called with `action` `cancel`, the server MUST say in `next` what the transfer saved, from the phase the cancel finds: that it is canceled and saved nothing or kept what it had saved, or, where the credential did not start it, that it is canceled and that this credential cannot see what the transfer saved, that it had already ended as `completed`, `failed` or `expired`, or that it is still stopping.

**Reason:** an agent tells the person what is in their data, and a transfer that was writing keeps what it saved, whereas a preview saved nothing.

**Tests:** `compliance/mcp-transfers.test.ts › says what a canceled transfer saved, and that a transfer that had ended was not stopped`, `› lets a credential that maintains the instance and reaches no type list and cancel another's transfer, and read or confirm none`.

### `mcp/transfer-maintainer-cancels`

When a credential that holds `instance.maintain` calls `marfa_transfer` with `action` `cancel` for a transfer another credential started, the server MUST answer, as `transfer`, only its `id`, `kind`, `phase`, `holder`, `yours`, `created_at`, `updated_at` and `progress`, and the `code` of its `error` when it failed, as the phase it finds, after asking a `reading` or `writing` transfer to stop and waiting up to 15 seconds.

**Reason:** the tool reaches what the API does (`transfers/maintainer-cancels`, `transfers/maintainer-cancel-status`), and a maintainer who reaches no type is offered the tool for it (`mcp/tools-for-maintainer`).

**Tests:** `compliance/mcp-transfers.test.ts › lets a credential that maintains the instance and reaches no type list and cancel another's transfer, and read or confirm none`.

### `mcp/transfer-list`

When `marfa_transfer` is called with `action` `list`, the server MUST answer, as `data`, the open transfers the credential may use, as `GET /transfers` answers them.

**Reason:** an agent that lost the ID of a transfer it started finds it again here before it starts another, because an instance holds only a few open transfers.

**Tests:** `compliance/mcp-transfers.test.ts › lists the transfers still open, and no longer a canceled one`.

### `mcp/transfer-failed-error`

When a transfer that `marfa_import`, `marfa_export` or `marfa_transfer` with `action` `read` or `confirm` answers is `failed` or `expired`, the server MUST answer a tool error with the code `transfer_failed` or `transfer_expired` that carries the transfer and its ID.

**Reason:** a tool that answers success for a transfer that ended in failure leaves an agent to read the phase to learn it. The ID in the error lets it read the report of what was saved.

**Tests:** `compliance/mcp-transfers.test.ts › answers a tool error that carries the transfer for an import that fails`.

### `mcp/transfer-file-refused`

If a `marfa_export` call or a `marfa_transfer` read of a completed export is refused the export's file, then the server MUST answer a tool error with the refusal's own code and message, the `transfer_id`, and the transfer as `GET /transfers/{id}` answers it to that credential, with its preview and report withheld where the API withholds them.

**Reason:** a credential that lost read on the exported type after the export completed is refused the file, and the transfer is not running: an agent told the transfer may still be open waits for nothing.

**Tests:** `compliance/mcp-transfers.test.ts › answers the refusal of the file and the transfer withheld to a credential that lost read on the type after the export completed`.

### `mcp/transfer-counts-kept`

When the server cuts the lists of a transfer's preview or report to fit an answer, the server MUST keep each value of the preview or report that is not a list, such as the `records` an export wrote.

**Tests:** `compliance/mcp-transfers.test.ts › answers the number of records an export wrote`.

### `mcp/transfer-other-credential`

If a credential that neither started a transfer nor holds an access token of the refresh chain that did calls `marfa_transfer` to read or confirm it, or to cancel it while holding no `instance.maintain`, then the server MUST refuse the call with the tool error code `transfer_not_found`.

**Reason:** a tool reaches no transfer the API would not (`transfers/starter-only`). A credential that holds `instance.maintain` may cancel a transfer another started (`transfers/maintainer-cancels`) and no more.

**Tests:** `compliance/mcp-transfers.test.ts › answers transfer_not_found to a credential that did not start the transfer`, `› lets a credential that maintains the instance and reaches no type list and cancel another's transfer, and read or confirm none`.

### `mcp/export-inline`

When a `marfa_export` call's file is UTF-8 text of at most 20,000 bytes that fits the answer once escaped for JSON, the server MUST answer the file's text in `file.content`.

**Tests:** `compliance/mcp-transfers.test.ts › answers a file that fits in the answer inline`, `› answers a file just under 20,000 bytes inline`.

### `mcp/export-large`

If a `marfa_export` call's file is larger than 20,000 bytes, then the server MUST answer the file's `size_bytes` and no `file.content`.

**Reason:** the answer stays within what a client hands to the model whole (`mcp/page-fits`), and the file stays with the transfer.

**Tests:** `compliance/mcp-transfers.test.ts › leaves a file over 20,000 bytes with its transfer, and says how to read it`.

### `mcp/export-large-where`

If a `marfa_export` call's file is larger than 20,000 bytes, then the server MUST name `GET /transfers/{id}/file` in the answer as where to read it.

**Tests:** `compliance/mcp-transfers.test.ts › leaves a file over 20,000 bytes with its transfer, and says how to read it`.

### `mcp/transfer-export-file`

When `marfa_transfer` reads a completed export whose file is UTF-8 text of at most 20,000 bytes that fits the answer once escaped for JSON, the server MUST answer the file's text in `file.content`.

**Reason:** an agent that has only MCP gets a file that finished after the wait of `marfa_export` ended.

**Tests:** `compliance/mcp-transfers.test.ts › answers the file of a completed export inline when it fits`.

## Health and sources

### `mcp/health-error-withheld`

When a credential without `instance.read` calls `marfa_health`, the server MUST answer the components without an `error`.

**Reason:** the text is the database's or the operating system's own and carries paths and driver detail (`instance/health-error-others`). A credential with `connectors.manage` is offered the tool for its connectors, and no more of the instance's health is told it.

**Tests:** `compliance/mcp-shortened.test.ts › gives a credential without instance.read no error on a component and no housekeeping object, and gives both to one with it`.

### `mcp/health-housekeeping-withheld`

When a credential without `instance.read` calls `marfa_health`, the server MUST answer without a `housekeeping` object.

**Tests:** `compliance/mcp-shortened.test.ts › gives a credential without instance.read no error on a component and no housekeeping object, and gives both to one with it`.

### `mcp/sources-left-out`

If the sources a credential sees do not fit one `marfa_sources` answer, then the server MUST answer a `left_out` with the number of sources it left out.

**Reason:** an agent that reads a short list as the whole list names the wrong sources. A source left out is read by naming it as `source`.

**Tests:** `compliance/mcp-shortened.test.ts › names how many sources it left out when the list outgrows one answer, and none when it does not`.

## An app's own data

`marfa_app_data` lists what an app keeps under one of its `app.<vendor>` namespaces, as `GET /app-vendors/{vendor}/data` does, and deletes it, as `DELETE /app-vendors/{vendor}/data` does, in two calls: a preview with a `confirm` token, and a call that sends the same `vendor` with that token.

### `mcp/app-data-preview`

When `marfa_app_data` is called without `confirm`, the server MUST answer the `vendor`, the `client_id` of the app that holds it or `null`, its `types` with their items counted by state and the number of its `items`, and delete nothing.

**Tests:** `compliance/app-data.test.ts › previews a vendor's data with marfa_app_data, deletes nothing on a stale confirmation, and deletes it on a fresh one`.

### `mcp/app-data-confirm-needs-purge`

When a credential without `items.purge`, without write on every type under the vendor, or without `schema.write` while a type is registered under it calls `marfa_app_data` without `confirm`, the server MUST answer the preview without a `confirm` token.

**Tests:** `compliance/app-data.test.ts › gives no confirmation in a marfa_app_data preview to a credential without items.purge`, `› gives no confirmation in a marfa_app_data preview to a key that reads but cannot write the vendor's types, or lacks schema.write, and refuses the first remove_data in marfa_end_sign_in`.

### `mcp/app-data-confirmed`

When `marfa_app_data` is called with the `confirm` token its preview gave, by the same credential, within five minutes, while the vendor's types and items stand as the preview read them, the server MUST delete them as `DELETE /app-vendors/{vendor}/data` does and answer `removed_items` and `remaining_items`.

**Tests:** `compliance/app-data.test.ts › previews a vendor's data with marfa_app_data, deletes nothing on a stale confirmation, and deletes it on a fresh one`.

### `mcp/app-data-repeated`

When a `marfa_app_data` call carries a `confirm` token that an earlier call by the same credential used for the same vendor, within five minutes of the preview, the server MUST answer `already_done` as `true`, the `removed_items` that earlier call answered, and `remaining_items` as the vendor's items stand now where the credential's type map gives read on every type under the vendor, and no `remaining_items` otherwise.

**Reason:** the earlier call's removal committed, so a repeat reports it and never a refusal; a count of what is left is shown only to a credential that may list it.

**Tests:** `compliance/app-data.test.ts › answers a repeated confirmation with what it removed, and no remaining_items once a type the key cannot read is registered under the vendor`.

### `mcp/app-data-changed`

If an item the confirming call would delete changed, a type was registered or deleted under the vendor, the number of the vendor's items of any type in any state changed, a webhook under `webhooks_dropped` was made, changed or deleted, or a link counted under `links` was made, changed or removed, since a `marfa_app_data` preview, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale` and delete nothing.

**Reason:** a confirmation shown for a few items must not delete more written in between.

**Tests:** `compliance/app-data.test.ts › previews a vendor's data with marfa_app_data, deletes nothing on a stale confirmation, and deletes it on a fresh one`, `› refuses a marfa_app_data confirmation once an item was added under a vendor holding more than 1,000 items`, `compliance/app-data.test.ts › previews the webhooks and links a marfa_app_data removal deletes, and refuses a confirmation given before either was made`.

### `mcp/app-data-preview-deletes`

When `marfa_app_data` is called without `confirm` and answers a `confirm` token, the server MUST answer under `links` the number of links between the vendor's items and other items that the deletion deletes (`keys-and-oauth/app-data-keeps-linked`), and under `webhooks_dropped` each webhook it deletes (`keys-and-oauth/app-data-drops-app-webhooks`), whichever key or app made it, with its `id`, `url`, `events`, `type_filter` and `active`.

**Reason:** the person agrees to everything the deletion takes, including the webhooks and links that the vendor's types and items do not list.

**Tests:** `compliance/app-data.test.ts › previews the webhooks and links a marfa_app_data removal deletes, and refuses a confirmation given before either was made`.

### `mcp/app-data-preview-fits`

If the webhooks under `webhooks_dropped` do not all fit the answer of a `marfa_app_data` preview, then the server MUST answer the leading ones that fit and the number it left out in `webhooks_dropped_left_out`.

**Reason:** the answer stays within what a client hands to the model whole.

**Tests:** `compliance/app-data.test.ts › fits the webhooks a marfa_app_data removal drops to the answer, counting those that do not fit`.

### `mcp/app-data-type-map`

If a key whose type map does not give read on every type under a vendor calls `marfa_app_data` for it, or one whose type map does not give write on every type under the vendors an app holds calls `marfa_end_sign_in` with `remove_data` set to `true` for that app, then the server MUST answer the tool error code `type_not_permitted` and delete and end nothing.

**Reason:** an app's sign-in is asked for the scope instead (`keys-and-oauth/mcp-challenge-scope`).

**Tests:** `compliance/app-data.test.ts › refuses marfa_app_data and remove_data in marfa_end_sign_in to a key whose map does not reach the vendor's types`, `› gives no confirmation in a marfa_app_data preview to a key that reads but cannot write the vendor's types, or lacks schema.write, and refuses the first remove_data in marfa_end_sign_in`.

## Ending a sign-in, an app or a passkey

`marfa_end_sign_in` ends a browser sign-in or an app, as `DELETE /owner/sign-ins/{id}` does, or removes a passkey, as `DELETE /owner/passkeys/{id}` does, in two calls: a preview with a `confirm` token, and a call that sends the same `kind`, `id`, `revoke_keys` and `remove_data` with that token.

### `mcp/end-sign-in-destructive`

When the server lists `marfa_end_sign_in`, the server MUST annotate it with `destructiveHint` `true` and `readOnlyHint` `false`.

**Reason:** none of the three can be undone: a browser and an app must sign in again, and a passkey must be added again from a browser.

**Tests:** `compliance/mcp.test.ts › marks narrowing an app, purging, deleting a connector, retiring an endpoint, ending a sign-in, removing a copy of a file, adopting the backup folder, restoring a backup, the maintenance tool and changing settings as destructive, the other owner-task changes as not, and each listing tool as read-only`.

### `mcp/end-sign-in-preview`

When `marfa_end_sign_in` is called without `confirm`, the server MUST NOT end the browser sign-in or the app, revoke a key, delete a webhook or remove the passkey.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends nothing when called without a confirmation, and previews the browser`, `› ends nothing when called without a confirmation, and previews the app with its webhooks, keys and token chains`, `› removes nothing when called without a confirmation, and removes the passkey with the one the preview gave`.

### `mcp/end-sign-in-preview-browser`

When `marfa_end_sign_in` previews ending a browser sign-in, the server MUST answer `kind` as `browser` and under `sign_in` the sign-in as `marfa_sign_ins` lists it.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends nothing when called without a confirmation, and previews the browser`.

### `mcp/end-sign-in-preview-app`

When `marfa_end_sign_in` previews ending an app, the server MUST answer `kind` as `app`, under `sign_in` the app as `marfa_sign_ins` lists it, under `scopes` the scopes it was approved for, under `webhooks` each of its webhooks with its `id`, `url`, `events`, `type_filter` and `active`, under `token_chains` the number of its token chains, under `ends_this_connection` whether the act ends the credential that makes the call, and, where `revoke_keys` is `true`, under `keys` each live key the app made with its `id`, `label` and `source`, or, where it is not, under `keys_kept` the number of those keys.

**Reason:** the person agrees to everything ending the app removes, and is told which of its keys outlive it.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends nothing when called without a confirmation, and previews the app with its webhooks, keys and token chains`, `› says when ending the app ends the connection making the call, which then stops working`, `› says when revoking the app's keys ends the key making the call`.

### `mcp/end-sign-in-preview-fits`

If an app's webhooks, keys or `webhooks_dropped` do not all fit the answer of a `marfa_end_sign_in` preview, then the server MUST answer the leading ones that fit and the number it left out in `webhooks_left_out`, `keys_left_out` or `webhooks_dropped_left_out`, each list within a share of the room of its own.

**Reason:** the answer stays within what a client hands to the model whole, and one list never leaves another with no room.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › previews the app's webhooks and keys that fit the answer, counting those it leaves out`, `compliance/app-data.test.ts › gives the webhooks a marfa_end_sign_in removal drops a share of the answer of their own, counting those that do not fit`.

### `mcp/end-sign-in-own-connection`

When `marfa_end_sign_in` previews ending the app whose access token makes the call, or with `revoke_keys` the app whose key makes the call, the server MUST answer `ends_this_connection` as `true`.

**Reason:** one grant serves `/mcp` and `/mcp/admin`, so ending the app ends the agent's own connection at both, and the person agrees to that knowing it.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › says when ending the app ends the connection making the call, which then stops working`, `› says when revoking the app's keys ends the key making the call`.

### `mcp/end-sign-in-preview-passkey`

When `marfa_end_sign_in` previews removing a passkey, the server MUST answer `kind` as `passkey` and under `passkey` the passkey as `marfa_sign_ins` lists it.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › removes nothing when called without a confirmation, and removes the passkey with the one the preview gave`.

### `mcp/end-sign-in-confirmed`

When `marfa_end_sign_in` is called with the `confirm` token its preview gave, by the same credential, within five minutes, while what the preview showed stands, the server MUST end the browser sign-in or the app as `DELETE /owner/sign-ins/{id}` does, or remove the passkey as `DELETE /owner/passkeys/{id}` does, and answer `ended` as `true` with the `kind` it ended.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends the browser sign-in with the confirmation the preview gave`, `› ends the app, its token chains and webhooks with the confirmation the preview gave, and keeps its keys`, `› revokes the app's keys with it when the preview asked for revoke_keys, and says how many`, `› removes nothing when called without a confirmation, and removes the passkey with the one the preview gave`.

### `mcp/end-sign-in-grants-manage`

While a credential holds `grants.manage` and not `sign_ins.manage`, the server MUST end an app on a confirmed `marfa_end_sign_in` call as `DELETE /grants/{id}` does.

**Reason:** `DELETE /grants/{id}` and `DELETE /owner/sign-ins/{id}` each end an app, so either permission ends one from MCP too.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends an app for a credential that holds grants.manage alone, and ends no browser sign-in or passkey for it`.

### `mcp/end-sign-in-needs-sign-ins`

If a credential that does not hold `sign_ins.manage` names a browser sign-in or a passkey in a `marfa_end_sign_in` call, then the server MUST answer a tool error.

**Reason:** only `sign_ins.manage` opens `DELETE /owner/sign-ins/{id}` and `DELETE /owner/passkeys/{id}`.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends an app for a credential that holds grants.manage alone, and ends no browser sign-in or passkey for it`.

### `mcp/end-sign-in-keeps-keys`

When `marfa_end_sign_in` ends an app without `revoke_keys`, the server MUST keep the keys the app made.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends the app, its token chains and webhooks with the confirmation the preview gave, and keeps its keys`.

### `mcp/end-sign-in-revoked-keys`

When `marfa_end_sign_in` ends an app, the server MUST answer under `revoked_keys` the number of keys it revoked.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends the app, its token chains and webhooks with the confirmation the preview gave, and keeps its keys`, `› revokes the app's keys with it when the preview asked for revoke_keys, and says how many`.

### `mcp/end-sign-in-key`

While a credential holds `sign_ins.manage`, if a `marfa_end_sign_in` call names a key, whether or not it sets `revoke_keys` or `remove_data`, then the server MUST refuse the call with the tool error code `validation_error` and `use_tool` as `marfa_revoke_key`.

**Reason:** a key has one way to be revoked from MCP, whose confirmation binds the key as the person saw it (`mcp/revoke-confirmed`).

**Tests:** `compliance/mcp-sign-in-acts.test.ts › refuses a key with a pointer to marfa_revoke_key, and revokes nothing`.

### `mcp/end-sign-in-keys-app-only`

If a `marfa_end_sign_in` call sets `revoke_keys` to `true` and names a browser sign-in or a passkey, then the server MUST refuse the call with the tool error code `validation_error`.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › refuses revoke_keys for a browser sign-in or a passkey, and ends nothing`.

### `mcp/end-sign-in-app-changed`

If an app's name, approved scopes or approved destinations changed, or one of its webhooks was made, changed or deleted, since a `marfa_end_sign_in` preview of ending it, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale` and a new preview with a `confirm` token of its own.

**Reason:** the person agreed to end the app as the preview showed it: its name, what it may reach and where it may be sent a code, and the webhooks that are deleted with it.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › refuses a confirmation once a webhook was made, changed or deleted since the preview, with a new preview`, `› refuses a confirmation once the app's access was narrowed since the preview, with a new preview`, `› refuses a confirmation once the app was renamed since the preview, with a new preview`, `› refuses a confirmation once a new approval added a destination since the preview, with a new preview`.

### `mcp/end-sign-in-app-keys-changed`

Where a `marfa_end_sign_in` preview of ending an app set `revoke_keys` to `true`, if the app made a key, or a key it made was changed or revoked, since the preview, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale`.

**Reason:** the keys are what the person agreed to revoke. Without `revoke_keys` the app's keys stay, so the confirmation does not cover them.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › refuses a confirmation that revokes keys once the app made, changed or lost a key since the preview`.

### `mcp/end-sign-in-preview-data`

Where a `marfa_end_sign_in` preview of ending an app sets `remove_data` to `true`, the server MUST answer under `data` each vendor the app holds, with its `vendor`, its `types` with their items counted by state, the number of its `items` and, under `links`, the number of links between its items and other items that `keys-and-oauth/end-dry-run-data` counts.

**Reason:** the person agrees to the data that is removed for good with the app, and sees that it is there before agreeing.

**Tests:** `compliance/app-data.test.ts › previews ending an app with remove_data naming its data, ends nothing on a stale confirmation, and ends it with its data on a fresh one`, `compliance/app-data.test.ts › counts the links in a marfa_end_sign_in preview and refuses a confirmation given before one was made`.

### `mcp/end-sign-in-data-changed`

Where a `marfa_end_sign_in` preview of ending an app set `remove_data` to `true`, if an item the confirming call would remove changed, or an item was added under a vendor the app holds or removed from one, or the sign-ins and keys a vendor's `still_used_by` names changed, a webhook under `webhooks_dropped` was made, changed or deleted, or a link counted under `data` was made, changed or removed, since the preview, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale`, or `bulk_cap_exceeded` once the app holds more than 1,000 items under its vendors, and end nothing.

**Reason:** a confirmation shown for a few items must not remove more written in between.

**Tests:** `compliance/app-data.test.ts › previews ending an app with remove_data naming its data, ends nothing on a stale confirmation, and ends it with its data on a fresh one`, `compliance/app-vendors.test.ts › previews ending one of two sign-ins that hold a vendor with its data, naming the other and its key, then removes the data`, `compliance/app-data.test.ts › names a webhook one of the app's keys made on its types in a marfa_end_sign_in preview, and refuses a confirmation given before it`, `compliance/app-data.test.ts › counts the links in a marfa_end_sign_in preview and refuses a confirmation given before one was made`.

### `mcp/end-sign-in-preview-webhooks`

Where a `marfa_end_sign_in` preview of ending an app sets `remove_data` to `true`, the server MUST answer under `webhooks_dropped` each webhook `keys-and-oauth/end-dry-run-webhooks-dropped` names.

**Reason:** the person sees every webhook the removal deletes before agreeing, including those the app's own `webhooks` do not list.

**Tests:** `compliance/app-data.test.ts › names a webhook one of the app's keys made on its types in a marfa_end_sign_in preview, and refuses a confirmation given before it`.

### `mcp/end-sign-in-preview-refuses`

If a `marfa_end_sign_in` call sets `remove_data` to `true` for an app and the call that confirms it would be refused with `forbidden` for `schema.write`, `type_not_permitted`, `type_in_use` or `type_has_subtypes`, then the server MUST refuse the preview with that code and give no `confirm` token.

**Reason:** a confirmation the confirming call would refuse promises what cannot be done.

**Tests:** `compliance/app-data.test.ts › refuses a marfa_end_sign_in preview with remove_data at once, as the confirmed call would be refused, and gives a confirmation without it`.

### `mcp/end-sign-in-data-cap`

If a `marfa_end_sign_in` call sets `remove_data` to `true` for an app that holds more than 1,000 items under its vendors, then the server MUST refuse the preview with the tool error code `bulk_cap_exceeded` and `use_tool` as `marfa_app_data`, and give no `confirm` token.

**Reason:** ending an app with its data is one write, which takes at most 1,000 items, so a confirmation for more could only fail. `marfa_app_data` removes the data in pages first.

**Tests:** `compliance/app-data.test.ts › refuses a marfa_end_sign_in preview with remove_data while the app holds more than 1,000 items, naming marfa_app_data`.

### `mcp/end-sign-in-data-bound`

If a confirmation from a `marfa_end_sign_in` preview that did not set `remove_data` is sent with `remove_data` set to `true`, then the server MUST refuse the call with the tool error code `confirmation_stale` and end nothing.

**Tests:** `compliance/app-data.test.ts › previews ending an app with remove_data naming its data, ends nothing on a stale confirmation, and ends it with its data on a fresh one`.

### `mcp/end-sign-in-data-users`

Where a `marfa_end_sign_in` preview of ending an app sets `remove_data` to `true`, the server MUST name under `still_used_by`, for each vendor under `data`, the clients and keys `keys-and-oauth/app-data-end-users` names.

**Reason:** the person confirms a removal that another sign-in of the app finds out about, so sees it before agreeing.

**Tests:** `compliance/app-vendors.test.ts › previews ending one of two sign-ins that hold a vendor with its data, naming the other and its key, then removes the data`.

### `mcp/end-sign-in-data-users-answer`

When a call confirming a `marfa_end_sign_in` preview that set `remove_data` to `true` ends the app, the server MUST answer under `data` what `keys-and-oauth/app-data-end-users` states.

**Tests:** `compliance/app-vendors.test.ts › previews ending one of two sign-ins that hold a vendor with its data, naming the other and its key, then removes the data`.

### `mcp/end-sign-in-data-purge`

If a credential without `items.purge` calls `marfa_end_sign_in` with `remove_data` set to `true` for an app, then the server MUST answer the tool error code `forbidden`.

**Tests:** `compliance/app-data.test.ts › refuses remove_data in marfa_end_sign_in to a credential without items.purge`.

### `mcp/end-sign-in-chains-unbound`

When an app only refreshed its tokens between a `marfa_end_sign_in` preview of ending it and the confirmation, the server MUST end the app on the confirmation.

**Reason:** an app refreshes its tokens as it works, so a confirmation bound to them would rarely hold. The preview's `token_chains` is counted when it is read, and ending the app ends every token chain it has when it happens.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends the app on a confirmation after it refreshed its token since the preview`.

### `mcp/end-sign-in-codes-unbound`

When only a code was issued or redeemed for an app, or events were queued for its webhooks, between a `marfa_end_sign_in` preview of ending it and the confirmation, the server MUST end the app on the confirmation.

**Reason:** a code becomes a token chain once redeemed, and an event is queued for a webhook on every item write it matches, so a confirmation bound to them would rarely hold. Ending the app removes every code it has not redeemed and deletes its webhooks with every delivery queued for them when it happens.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › ends the app on a confirmation after codes were issued and redeemed for it and an event was queued for its webhook since the preview`.

### `mcp/end-sign-in-passkey-changed`

If a passkey was renamed since a `marfa_end_sign_in` preview of removing it, then the server MUST refuse the call that confirms it with the tool error code `confirmation_stale` and a new preview with a `confirm` token of its own.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › refuses a confirmation once the passkey was renamed since the preview, with a new preview`.

### `mcp/end-sign-in-passkey-use-unbound`

When a passkey only signed the owner in between a `marfa_end_sign_in` preview of removing it and the confirmation, the server MUST remove the passkey on the confirmation.

**Reason:** each use rewrites the passkey's stored credential and its last use, so a confirmation bound to them would not hold past the owner's next sign-in.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › removes the passkey on a confirmation after it signed the owner in since the preview`.

### `mcp/end-sign-in-gone`

If the browser sign-in, the app or the passkey that a `marfa_end_sign_in` call with a `confirm` token names was ended or removed since the preview, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Reason:** the call answers the confirmation it was sent with, so it names nothing as missing.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › refuses a confirmation when the sign-in or passkey is gone, without saying it was not found`.

### `mcp/end-sign-in-other-credential`

If a `marfa_end_sign_in` call carries a `confirm` token a preview gave another credential, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › refuses a confirmation another credential got`.

### `mcp/end-sign-in-expired`

If a `marfa_end_sign_in` call carries a `confirm` token from a preview more than five minutes earlier, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › refuses a confirmation once five minutes have passed since the preview`.

### `mcp/end-sign-in-token-first`

If a `marfa_end_sign_in` call carries a `confirm` token that another credential got, that expired, or that a preview of another `kind`, `id` or `revoke_keys` gave, then the server MUST answer `confirmation_stale` without a new preview.

**Reason:** the server judges the token before it reads what the call names, so a token that does not hold tells the caller nothing about it.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › refuses a confirmation sent for another sign-in, kind or revoke_keys before reading it`, `› refuses a confirmation once five minutes have passed since the preview`, `› refuses a confirmation another credential got`.

### `mcp/end-sign-in-atomic`

If a `marfa_end_sign_in` call with a `confirm` token that holds fails after it has begun its change, then the server MUST leave the browser sign-in, the app with its tokens, webhooks and keys, and the passkey as they were.

**Reason:** a person who agreed to a change must not find part of it done.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › leaves everything and the confirmation as they were when the confirmed change fails, and changes it without the fault`.

### `mcp/end-sign-in-spent-on-commit`

If a `marfa_end_sign_in` call fails before its change commits, then the server MUST make the change on the same `confirm` token when it is sent again within five minutes.

**Reason:** a token is recorded as used in the transaction of the change it allowed, so a change that never happened does not use it up.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › leaves everything and the confirmation as they were when the confirmed change fails, and changes it without the fault`.

### `mcp/end-sign-in-single-use`

If a `marfa_end_sign_in` call carries a `confirm` token that an earlier call already used, then the server MUST NOT change anything on it.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › changes nothing more on a confirmation an earlier call used, and says it already did`.

### `mcp/end-sign-in-repeated`

When a `marfa_end_sign_in` call carries a `confirm` token that an earlier call by the same credential used for the same change, within five minutes of the preview, the server MUST answer `already_done` as `true`, with the `kind` and, for an app, the `revoked_keys` that earlier call answered.

**Reason:** a client that did not see the first answer, such as one that timed out, learns that the change landed.

**Tests:** `compliance/mcp-sign-in-acts.test.ts › changes nothing more on a confirmation an earlier call used, and says it already did`.

## Revoking a key

`marfa_revoke_key` revokes a key in two calls: a preview of the key, with a `confirm` token, and a call with that token.

### `mcp/revoke-preview`

When `marfa_revoke_key` is called without `confirm`, the server MUST NOT revoke the key.

**Tests:** `compliance/mcp.test.ts › revokes nothing when called without a confirmation`.

### `mcp/revoke-confirmed`

When `marfa_revoke_key` is called with the `confirm` token its preview of the same key gave, by the same credential, within five minutes, while the key is unchanged apart from when it was last used, the server MUST revoke the key.

**Tests:** `compliance/mcp.test.ts › revokes the key with the confirmation the preview gave`.

### `mcp/revoke-other-credential`

If a `marfa_revoke_key` call carries a `confirm` token a preview gave another credential, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Reason:** the person agreed to a revoke through the agent they spoke to, not through whoever holds the token.

**Tests:** `compliance/mcp.test.ts › refuses a revoke confirmation another credential got`.

## Making a key

`marfa_manage_key` makes a key or narrows one.

### `mcp/key-made-owner-key`

When an app's access token holding `keys.mint` and `keys.manage` calls `marfa_manage_key` to make a key with `owner_key: true`, the server MUST make a key that carries no `oauth_client_id`.

**Reason:** The same call without `owner_key` makes a key that carries the app's `oauth_client_id`, so an app reaches the same choice through MCP as through `POST /keys` (`keys-and-oauth/owner-key-mint`).

**Tests:** `compliance/owner-keys.test.ts › makes an owner's key through an app that holds keys.mint and keys.manage, and an app's key without owner_key`.

### `mcp/key-made-claims`

When an app's access token holding `keys.mint` and `keys.manage` calls `marfa_manage_key` to make a key naming `sources`, the server MUST make a key that claims them.

**Reason:** A claim `keys-and-oauth/claims-manage` lets an app grant through `POST /keys` is granted through MCP the same way.

**Tests:** `compliance/owner-keys.test.ts › grants a claim through an app that holds keys.manage, and refuses it to one that does not`.

### `mcp/key-narrow-fields`

If a `marfa_manage_key` call with `action: "narrow"` names `owner_key` or `sources`, then the server MUST answer it with a tool error carrying `validation_error`.

**Reason:** Making a key is where its maker and its claims are chosen, so a narrowing that names them would otherwise be ignored without a word.

**Tests:** `compliance/owner-keys.test.ts › refuses owner_key through an app that does not hold keys.manage, and both fields where a key is narrowed`.

## Managing a webhook

`marfa_manage_webhook` makes, changes and deletes webhooks, and replaces a webhook's signing secret. Making a webhook, or changing its `url`, `events` or `type_filter`, takes two calls, as `marfa_delete` trashes: a preview of where the webhook would post and what it would send, with a `confirm` token, and a call with that token. A token is refused, as `marfa_delete`'s is, when five minutes have passed, and a token to make a webhook is refused once the credential has registered a webhook, the one it confirmed included, or one it registered has been deleted, since the preview. A new webhook starts active. Pausing, resuming or deleting a webhook, or replacing its secret, takes one call.

### `mcp/webhook-preview`

When `marfa_manage_webhook` is called without `confirm` to make a webhook, or to change a webhook's `url`, `events` or `type_filter`, the server MUST NOT make or change any webhook.

**Reason:** a webhook posts what it sends outside the instance, so the person agrees to where it posts and what it sends before the first event leaves.

**Tests:** `compliance/mcp.test.ts › makes and changes no webhook when called without a confirmation`.

### `mcp/webhook-confirmed`

When `marfa_manage_webhook` is called with the `confirm` token its preview of the same arguments gave, by the same credential, within five minutes, while the webhook it would change is unchanged or, to make one, while the webhooks the credential registered are those it had registered at the preview, the server MUST make or change the webhook as the preview showed.

**Tests:** `compliance/mcp.test.ts › makes a webhook with the confirmation the preview gave`.

### `mcp/webhook-changed`

If the `url`, `events`, `type_filter` or active state a `marfa_manage_webhook` call would leave a webhook with differ from what the preview that gave its `confirm` token showed, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Reason:** the person agreed to what the preview showed, not to what the call would do now.

**Tests:** `compliance/mcp.test.ts › refuses a webhook confirmation once where it posts or what it sends changed`.

### `mcp/webhook-made-once`

If a `marfa_manage_webhook` call to make a webhook carries a `confirm` token and the credential has registered a webhook, or one it registered has been deleted, since the preview that gave it, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Reason:** a token stays unexpired after the webhook it confirmed is made, so a client that retries the confirmation, or sends it twice, would otherwise make a second webhook posting the same events to the same address.

**Tests:** `compliance/mcp.test.ts › makes one webhook for a confirmation, however often it is sent`.

### `mcp/webhook-other-credential`

If a `marfa_manage_webhook` call carries a `confirm` token a preview gave another credential, then the server MUST refuse the call with the tool error code `confirmation_stale`.

**Tests:** `compliance/mcp.test.ts › refuses a webhook confirmation another credential got`.

### `mcp/webhook-one-step`

When `marfa_manage_webhook` is called to delete a webhook, to change only whether it is active, or to replace its secret, the server MUST make the change without a `confirm` token.

**Reason:** none sends anything to an address, or of a kind, that the person has not already agreed to.

**Tests:** `compliance/mcp.test.ts › pauses and deletes a webhook in one call`, `› replaces a webhook's secret in one call, answering the new one`.

### `mcp/webhook-secret-replaced`

When `marfa_manage_webhook` is called with `action` `replace_secret`, the server MUST answer the webhook with its new `secret` in plaintext.

**Reason:** as on making one, the answer is the only place the secret is ever shown, and the person gives it to whoever receives the deliveries.

**Tests:** `compliance/mcp.test.ts › replaces a webhook's secret in one call, answering the new one`.

### `mcp/webhook-secret-alone`

If a `marfa_manage_webhook` call with `action` `replace_secret` names `url`, `events`, `type_filter`, `active` or `confirm`, then the server MUST refuse it with the tool error code `validation_error`, leaving the secret as it was.

**Tests:** `compliance/mcp.test.ts › replaces a webhook's secret in one call, answering the new one`.

## Saving under a natural key

`marfa_create` takes a `source_id` and a `version`, and lands on the item they name as `POST /items` does: by the credential's source and `source_id`. Its answer says what the call did in `created` and `updated`.

### `mcp/create-source-id-new`

When `marfa_create` names a `source_id` that no item of the credential's source holds, the server MUST create an item with that `source_id`.

**Reason:** an agent gives a stable key to find its item again on a later call (`mcp/create-source-id-update`).

**Tests:** `compliance/mcp.test.ts › creates the item under the source_id when no item holds it`.

### `mcp/create-new-answer`

When `marfa_create` creates an item, the server MUST answer `created` `true` and `updated` `false`.

**Tests:** `compliance/mcp.test.ts › creates the item under the source_id when no item holds it`.

### `mcp/create-source-id-update`

When `marfa_create` names a `source_id` that an active or archived item of the credential's source holds, of the type the call names, the server MUST apply the call to that item as an update instead of creating an item.

**Reason:** an agent that raises a notice on each run updates the open one instead of adding another, as `POST /items` does for the same body (`items/natural-key-upsert`).

**Tests:** `compliance/mcp.test.ts › updates the item a source_id of the credential's source holds and creates none`, `› updates an archived item a source_id holds and leaves one in the trash as it stands`.

### `mcp/create-updated-answer`

When `marfa_create` writes a field, a tag or an edge of an item it does not create, an edge to the item that a reverse name adds included, the server MUST answer `created` `false` and `updated` `true`.

**Reason:** `updated` says the call wrote to an item that was already saved. An edge is not one of the item's own fields, so a call that writes only edges answers the version the item held (`versions/update-edges-only`).

**Tests:** `compliance/mcp.test.ts › updates the item a source_id of the credential's source holds and creates none`, `compliance/mcp-item-edges.test.ts › answers updated when a repeat adds only an edge to the item by a reverse name, at the version it held`, `compliance/mcp-scripted.test.ts › refuses to attach a file to the item in the trash a repeat lands on, by source_id or id, and writes no edge`.

### `mcp/create-unchanged-answer`

When `marfa_create` lands on an active or archived item by its `source_id` or its `id` and writes nothing, the server MUST answer that item's `id` with `created` `false` and `updated` `false`.

**Reason:** a repeat that would leave the item, its tags and its edges as they stand writes nothing, as `POST /items` acknowledges it (`versions/unchanged-upsert`).

**Tests:** `compliance/mcp.test.ts › answers created and updated false for a repeat that would leave the item as it stands`.

### `mcp/create-source-id-bin`

When `marfa_create` names a `source_id` that an item of the credential's source in the trash holds, of the type the call names, and `items/natural-key-expired` does not apply, the server MUST leave the item as it stands, in the trash.

**Reason:** an agent repeating a save must neither bring back an item the person deleted nor fail, as `POST /items` acknowledges it (`items/natural-key-trashed`).

**Tests:** `compliance/mcp.test.ts › updates an archived item a source_id holds and leaves one in the trash as it stands`.

### `mcp/create-source-id-expired`

When `marfa_create` names a `source_id` that an item of the credential's source holds in the trash where `items/natural-key-expired` applies, the server MUST create a new item and answer `created: true`.

**Reason:** an agent saving what a feed still lists gets the item back as `POST /items` gives it.

**Tests:** `compliance/housekeeping-feed-expiry.test.ts › creates the item on a save through marfa_create`, `› attaches the file to the new item on a save through marfa_create that names attach_to`.

### `mcp/create-bin-answer`

When a `marfa_create` call that names no `attach_to` lands on an item in the trash by its `source_id` or its `id`, the server MUST answer that item's `id` with `created` `false` and `updated` `false`.

**Tests:** `compliance/mcp.test.ts › updates an archived item a source_id holds and leaves one in the trash as it stands`.

### `mcp/create-source-id-other-type`

If `marfa_create` names a `source_id` that an item of the credential's source holds and a `type` other than that item's, then the server MUST answer a tool error with code `type_mismatch`.

**Reason:** a write does not move an item to another type, as `POST /items` refuses it (`items/natural-key-other-type`).

**Tests:** `compliance/mcp.test.ts › refuses a source_id an item of another type holds with type_mismatch, as POST /items does`.

### `mcp/create-source-id-stale`

If `marfa_create` names a `source_id` that an active or archived item holds, a `version` the item no longer holds, whose snapshot the credential may read, and a change to a field that has changed since, then the server MUST answer a tool error with code `version_conflict`.

**Reason:** an update by natural key never lands on a change the agent has not seen, as `POST /items` refuses it (`versions/create-stale-collides`).

**Tests:** `compliance/mcp.test.ts › refuses a stale version that changes a field changed since with version_conflict, and writes nothing`.

### `mcp/create-source-id-stale-kept`

If `marfa_create` names a `source_id` that an active or archived item holds, a `version` the item no longer holds, whose snapshot the credential may read, and a change to a field that has changed since, then the server MUST leave the item as it was.

**Tests:** `compliance/mcp.test.ts › refuses a stale version that changes a field changed since with version_conflict, and writes nothing`.

### `mcp/create-source-id-no-ancestor`

If `marfa_create` names a `source_id` that an active or archived item holds and a `version` other than the one the item holds, which no snapshot covers, 0 included, then the server MUST answer a tool error with code `ancestor_unavailable`.

**Reason:** with no snapshot of the version the agent read, the server cannot tell which fields changed since, as `POST /items` refuses it (`versions/create-ancestor-none`).

**Tests:** `compliance/mcp.test.ts › refuses a version the item never held, 0 included, with ancestor_unavailable, and writes nothing`.

### `mcp/create-source-id-stale-merge`

When `marfa_create` names a `source_id` that an active or archived item holds and a `version` the item no longer holds, whose snapshot the credential may read, and carries no change to a field that has changed since, the server MUST apply the call's changes over the current item where the result meets its type and takes no link another item holds.

**Reason:** the change made since and the agent's change touch different fields, so both are kept, as `POST /items` merges them (`versions/create-stale-merges`).

**Tests:** `compliance/mcp.test.ts › merges a stale version that changes no field changed since`.

### `mcp/create-source-id-tags`

When `marfa_create` lands on an active or archived item by its `source_id` and names `tags`, the server MUST replace the item's tags with the tags it names.

**Reason:** the list is read as `POST /items` reads it (`items/natural-key-tags-named`), so a tag a person added goes unless the list names it.

**Tests:** `compliance/mcp.test.ts › replaces the item's tags when a repeat names tags, and keeps a person's tag when it names none`.

### `mcp/create-source-id-tags-kept`

When `marfa_create` lands on an item by its `source_id` and names no `tags`, the server MUST leave the item's tags as they stand.

**Reason:** an agent that raises a notice again leaves `tags` out to keep the tags a person added (`items/natural-key-tags`).

**Tests:** `compliance/mcp.test.ts › replaces the item's tags when a repeat names tags, and keeps a person's tag when it names none`.

### `mcp/create-source-id-edges`

When `marfa_create` lands on an active or archived item by its `source_id` and names an edge type's ID in `edges`, the server MUST replace the item's outbound edges of that type with edges to the items listed.

**Reason:** the list is read as `POST /items` reads it (`items/update-inline-edges-all`).

**Tests:** `compliance/mcp-item-edges.test.ts › replaces the item's edges of a type listed by source_id and only adds those of a reverse name`.

### `mcp/create-source-id-reverse-adds`

When `marfa_create` lands on an item by its `source_id` and names a reverse name in `edges`, the server MUST NOT remove any edge to the item, including where the list is empty.

**Reason:** an edge to the item belongs to the item it runs from, which the call does not describe.

**Tests:** `compliance/mcp-item-edges.test.ts › replaces the item's edges of a type listed by source_id and only adds those of a reverse name`.

## Saving a file

`marfa_create` saves a file from a web address in `url`, or from the `download_url` of a file a chat attached in `file`. The fetch is the one `POST /blobs/fetch` makes, so its limits, its settings and its record are in `blobs.md`, under "Fetching a blob from an address" and the sections after it.

### `mcp/file-saved`

When `marfa_create` names the address of a file at a public address, the server MUST save the file's bytes as a blob and create an item of the file type its MIME type names, whose `blob_ref` is the blob's hash and whose `source_url` is the address.

**Tests:** `compliance/mcp-scripted.test.ts › saves a file from a public address as a file item with its bytes and address`.

### `mcp/file-not-fetched`

If the server refuses a fetch that `marfa_create` asked for with a reason a `blobs/fetch-` statement names, then the server MUST answer a tool error with code `file_not_fetched` and that reason.

**Tests:** `compliance/mcp-scripted.test.ts › answers each reason a host's answer is refused for with file_not_fetched and that reason`.

### `mcp/file-address-form`

If `marfa_create` names an address that `blobs/fetch-address-form` refuses, then the server MUST answer a tool error with code `file_not_fetched` and reason `bad_url`, without connecting to it.

**Tests:** `compliance/mcp-scripted.test.ts › refuses an address that is not a plain http or https one with reason bad_url, without connecting`.

### `mcp/file-not-public`

If the address `marfa_create` names resolves to an address that is not public, then the server MUST answer a tool error with code `file_not_fetched` and reason `not_public` without connecting to it.

**Reason:** a tool call must not reach the instance's own network on the caller's behalf.

**Tests:** `compliance/mcp-scripted.test.ts › refuses a file at a loopback address with file_not_fetched and reason not_public, without connecting`.

### `mcp/file-redirect-source`

When the server follows a redirect from the address `marfa_create` names (`blobs/fetch-redirect-followed`), the server MUST save the address the call named, not the one it led to, as the `source_url` of the item.

**Reason:** the address a redirect leads to often works for a short time only.

**Tests:** `compliance/mcp-scripted.test.ts › follows a redirect to the file, and saves the address it was given as source_url`.

### `mcp/file-too-large`

If the file `marfa_create` names is larger than the stored `file_fetch_max_bytes`, then the server MUST answer a tool error with code `file_not_fetched` and reason `too_large`.

**Tests:** `compliance/mcp-scripted.test.ts › refuses a file larger than file_fetch_max_bytes with reason too_large and saves nothing`.

### `mcp/file-status`

If the host of a file `marfa_create` names answers a status `blobs/fetch-status` refuses, then the server MUST answer a tool error with code `file_not_fetched`, reason `status` and that status.

**Reason:** a chat's link to an attached file works for a short time, and the agent asks the person to attach the file again.

**Tests:** `compliance/mcp-scripted.test.ts › answers a chat file whose link has gone with file_not_fetched and the status`.

### `mcp/file-attach-repeat`

When `marfa_create` names an `attach_to` item that the item it saved, or the item it answers with `created: false`, already has an `attached-to` edge to, the server MUST answer the item with `attached_to` naming that item.

**Reason:** an agent repeats a call whose answer it lost, and the repeat finds the edge the first call wrote.

**Tests:** `compliance/mcp-scripted.test.ts › answers a repeated save naming attach_to as attached, with one edge`.

### `mcp/create-attach-in-trash`

If `marfa_create` names `attach_to` and its `source_id` or its `id` resolves an item in the trash, of the type the call names, that the credential may read, and `items/natural-key-expired` does not apply, then the server MUST answer a tool error with the `code`, `message` and `details` that `PATCH /items/{id}` answers the credential for that item (`items/write-in-bin`), and the item's `id` in `item.id`.

**Reason:** the call writes nothing to an item in the trash, so the agent learns which item to restore before it saves the file again. A `type` other than the item's answers `type_mismatch` first (`mcp/create-source-id-other-type`), and a type the credential may not read `type_not_permitted` (`items/natural-key-unreadable`).

**Tests:** `compliance/mcp-scripted.test.ts › refuses to attach a file to the item in the trash a repeat lands on, by source_id or id, and writes no edge`.

### `mcp/create-attach-in-trash-no-edge`

If `marfa_create` names `attach_to` and its `source_id` or its `id` resolves an item in the trash, and `items/natural-key-expired` does not apply, then the server MUST NOT write an `attached-to` edge from that item.

**Tests:** `compliance/mcp-scripted.test.ts › refuses to attach a file to the item in the trash a repeat lands on, by source_id or id, and writes no edge`.

### `mcp/file-attach-failed-saved`

If `marfa_create` creates an item or writes to the item it lands on, and the server then refuses the `attached-to` edge that `attach_to` names, then the server MUST answer the edge write's tool error with the item's `id` in `saved.id`.

**Reason:** the item stands, so the agent attaches the file to it with `marfa_update` rather than saving it again.

**Tests:** `compliance/mcp-scripted.test.ts › names the saved item when an attach fails after the save wrote, and the item as it stands when the save wrote nothing`.

### `mcp/file-attach-failed-unchanged`

If `marfa_create` writes nothing to the item it lands on, and the server then answers the refusal of the `attached-to` edge that `attach_to` names as a tool error, then the server MUST carry the item's `id` in `item.id` of that error and no `saved`.

**Reason:** the call wrote nothing, so the answer does not say it saved the item. An app refused for a scope it lacks is answered with the challenge of `keys-and-oauth/mcp-challenge-scope` instead.

**Tests:** `compliance/mcp-scripted.test.ts › names the saved item when an attach fails after the save wrote, and the item as it stands when the save wrote nothing`.

### `mcp/file-repeat-other-bytes`

When `marfa_create` answers with `created: false` and the stored item's `blob_ref` is not the hash of the file the call fetched, the server MUST leave `file` out of the answer.

**Reason:** `file` describes the file the item holds, and a repeat leaves the item's file as stored.

**Tests:** `compliance/mcp-scripted.test.ts › leaves file out of a repeated save whose stored item holds other bytes`.

### `mcp/file-busy`

If `marfa_create` is asked to fetch a file while the server is running four fetches (`blobs/fetch-busy`), then the server MUST answer a tool error with code `file_not_fetched` and reason `busy` without connecting to the address.

**Tests:** `compliance/mcp-scripted.test.ts › refuses a fifth fetch at once with reason busy, without connecting`.

### `mcp/file-rate-limited`

Where rate limiting is on, if a credential that has asked for 30 fetches within `rate_limit_window_seconds` (`blobs/fetch-allowance-shared`) calls `marfa_create` to fetch a file in that window, then the server MUST answer a tool error with code `file_not_fetched`, reason `rate_limited` and `retry_after_seconds`, without connecting to the address.

**Tests:** `compliance/mcp-scripted.test.ts › refuses a credential's 31st fetch in a window with reason rate_limited, and not another credential's`.

### `mcp/file-disabled`

While the stored `file_fetch_enabled` is false, if `marfa_create` is asked to save a file from `url` or `file`, then the server MUST answer a tool error with code `file_not_fetched` and reason `disabled` without connecting to the address.

**Tests:** `compliance/mcp-scripted.test.ts › refuses url and file with reason disabled while file_fetch_enabled is false, without connecting`.
