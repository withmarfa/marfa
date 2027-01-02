<!-- Generated from the command tree by `MARFA_WRITE_COMMANDS=1 cargo test -p marfa-cli --bin marfa reference`. Do not edit by hand. -->

# Command reference

Marfa from the command line: every operation of one instance, a working copy of a slice of it under `device`, and folders that hold a slice as files.

## Global options

Every command accepts these.

| Option | Description |
| --- | --- |
| `--profile <NAME>` | A profile in profiles.toml: a server, and where its key comes from. Not the owner's profile, which `marfa profile` changes. The file is ~/Library/Application Support/Marfa/profiles.toml on macOS, and $XDG_CONFIG_HOME/marfa/profiles.toml, else ~/.config/marfa/profiles.toml, elsewhere. Each profile is a section with a url line and, optionally, key_command: a program and its arguments, run without a shell, that prints the key. Without key_command, the key is the credential the keychain keeps for that server. The server and key come from the first of these that is given: --profile, which refuses --url and --key beside it and reads none of MARFA_API_URL, MARFA_API_KEY and MARFA_PROFILE; --url or --key, as below, without MARFA_PROFILE; MARFA_PROFILE, which refuses MARFA_API_URL and MARFA_API_KEY beside it; MARFA_API_URL and MARFA_API_KEY, then the keychain. A profile's key is sent only to its server, and no other key is. |
| `--url <URL>` | The server's base URL. Falls back to MARFA_API_URL, then to the server a kept credential made current. MARFA_PROFILE is not read beside it. A command that sends a key from --key or MARFA_API_KEY needs the URL named, and so does any command with the keychain off. MARFA_API_KEY is sent to it only when MARFA_API_URL names the same server; otherwise, pass --key. |
| `--key <KEY>` | A key or a token for that server. Prefer MARFA_API_KEY or the keychain: a command line is readable by other users of the machine and stays in shell history. Falls back to MARFA_API_KEY, which is refused beside a --url unless MARFA_API_URL names the same server, then to the keychain: the file MARFA_KEYCHAIN names, where it names one, unless the keychain is off. MARFA_PROFILE is not read beside it. |
| `--no-keychain` | Treat the keychain as absent: read nothing from it and write nothing to it, so the server and the key must come from --url, --key, MARFA_API_URL or MARFA_API_KEY, or a profile with a key_command. A command that needs to keep something refuses. MARFA_NO_KEYCHAIN=1 does the same. |
| `--allow-http` | Send a credential over plain http to a host that is not this machine without the warning, for a network that is private. MARFA_ALLOW_HTTP=1 does the same. |
| `--socket <PATH>` | Use private local process authority through this Unix socket, without a keychain. Item properties, edges, tags, search, counts, events and exports still need a key. `items summaries`, `items bin`, `items trash`, `items restore` and `items purge` of one item, the `blobs` commands and bulk-action job status and cancel do not. |
| `--json` | Print the answer as JSON. A refusal is the last line of stderr, one JSON object, after any plain lines such as a warning or the write line. |

`marfa` itself also accepts these.

| Option | Description |
| --- | --- |
| `-V, --version` | Print version. |

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Done. |
| 1 | The server refused the request (a wrong or spent setup code included), the CLI refused it before sending, the answer came from another contract, a docs page does not exist, the archive of an export or a restore lacks blobs it names, an import left records unsaved (refused, changed after the preview, failed or not tried), or a new plugin's first run failed; a retry does not change it. |
| 2 | The command line or the profile file was wrong, or named no store or server. |
| 3 | The environment failed (unreachable, timed out, a 5xx, a 408, a 425, a 429, an answer naming no contract, full local storage, a working copy another program was writing to, a folder `folders forget` could not read or change, a docs site that cannot be read, a check for a new release that failed or was already running, a new build installed under `folders watch --exit-on-new-build`, a sign-in code that is no longer valid); try again. |
| 4 | The working copy or the queue refused under the device rules, a folder's server answers as another Marfa instance, the keychain cannot be used (locked, missing, unreadable, or none on this system), or the core stopped on a fault of its own. |
| 5 | There is no credential, a profile's key command gave none, the credential was refused, or the sign-in ended; run `marfa login` to start one. |
| 6 | `plugins install` installed the plugin, and its connector needs a step that this command can't take before it runs; the answer lists each one with its command, and the same command goes on from there. |
| 130 | You ended a long-lived command (`folders watch`, `events`, `device changes`, `cloud link`) with Ctrl-C, or ended one that was still stopping with a second Ctrl-C. |

`marfa device drain` prints its complete report on stdout and sets the exit code from it: 0 when the pass completed (refused writes included), 3 when writes went undelivered or the pass could not run, and 5 when a credential stopped the pass. These exits print no additional refusal on stderr. The report counts refused verdicts separately, in plain text.

When `marfa device catch-up` fails, the refusal says whether the catch-up had already changed the catalog the copy holds; the copy keeps that change. With --json, the refusal carries this as "catalog_changed" beside "exit".

When the server refuses a command, the refusal ends with the server's `X-Request-ID` on a line of its own, `Request ID: <id>`; quote it when you report the problem. With --json the refusal carries it as "server.request_id". A failure the command line met without a server's answer shows none.

With --json a refusal is the last line of stderr, one JSON object, after any plain lines such as a warning or the write line:

```text
{"error":{"code":...,"message":...,"server":{"status":...,"code":...,"details":...,"request_id":...}|null,"local":{"code":...,"details":...}|null,"retry_after_seconds":...},"exit":N}
```

where error.code is one of: `not_found`, `unauthorized`, `forbidden`, `validation`, `unknown_type`, `rate_limited`, `server`, `io`, `network`, `unnamed_answer`, `decoding`, `store`, `store_busy`, `storage_full`, `signed_out`, `no_keychain`, `redirect`, `no_server`, `no_cursor`, `hydration_incomplete`, `no_catalog`, `reading_handle`, `wrong_schema`, `store_damaged`, `unsent_differs`, `copy_expired`, `stream_incomplete`, `wrong_server`, `bytes_absent`, `no_room`, `contract_mismatch`, `server_too_old`, `canceled`, `first_sync_waiting`, `sync_paused`, `renewal_refused`, `invalid`, `not_answerable`, `fault`, `watch`, `instance_changed`, `server_restored`, `usage`, `install`, `no_store`, `no_credential`, `key_command`, `device_code_ended`, `sign_in_ended`, `preview_ended`, `file_name_mismatch`, `cloud_link_failed`, `blobs_missing`, `docs_page_not_found`, `docs_section_not_found`, `docs_unreachable`, `connector_host`, `apple_bridge`, `first_run_failed`, `plugins_unreachable`, `plugins_unproven`, `release_check_failed`, `conflict`, `too_large`.

## Telemetry

A command sends one trace to an OpenTelemetry collector when the environment names one, and no trace when it does not. The settings are the standard OpenTelemetry variables.

| Variable | Description |
| --- | --- |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | The collector's base address, `http` or `https`. The trace is posted to `v1/traces` under it. Setting it turns traces on. |
| `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` | The address the trace is posted to, used as written. It also turns traces on, and takes precedence over `OTEL_EXPORTER_OTLP_ENDPOINT`. |
| `OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_EXPORTER_OTLP_TRACES_HEADERS` | Headers to send, as comma-separated `key=value` pairs with percent-encoded values. The traces variable overrides the other for a header both name. |
| `OTEL_EXPORTER_OTLP_TIMEOUT`, `OTEL_EXPORTER_OTLP_TRACES_TIMEOUT` | The longest one send may take, in milliseconds. The default is 2000. The command waits no longer than this at its end. |
| `OTEL_TRACES_SAMPLER`, `OTEL_TRACES_SAMPLER_ARG` | `always_on` (the default), `always_off`, or `traceidratio` with a ratio from 0 to 1 as the argument. The `parentbased_` forms act as the sampler they wrap. |
| `OTEL_SERVICE_NAME` | The service name on the trace. The default is `marfa-cli`. It takes precedence over a `service.name` in `OTEL_RESOURCE_ATTRIBUTES`. |
| `OTEL_RESOURCE_ATTRIBUTES` | Attributes to add to the trace, as comma-separated `key=value` pairs with percent-encoded values, such as `deployment.environment=staging`. One named here replaces the command's own of the same name. A list with a pair that cannot be read is ignored whole. |
| `OTEL_SDK_DISABLED` | `true` turns the trace off. |

The trace's root span is named for the command, such as `marfa items create`, and carries the exit code. The core's operations are beneath it, with their counts and outcomes. A command that fails adds an `error` event with the exit code and, for a refusal, the error code from the list above. The trace holds no argument, address, credential, item content or message. A collector that is unreachable, slow or refusing changes neither the command's output nor its exit code.

## Owner tasks

The instance draws no owner console, so each task an owner has is a command. Each takes a key or an app that holds the permission the command names, or `--socket`, the private socket on the server's machine. Claiming the instance and recovering the owner's password take `--socket` alone.

| Task | Commands |
| --- | --- |
| See what needs attention | `marfa attention` |
| Check the instance's health | `marfa status` |
| Read the instance's metrics | `marfa metrics` |
| Install a plugin with a connector | `marfa plugins install` |
| Remove a plugin with a connector | `marfa plugins remove` |
| Set up, link and remove the machines that run connectors | `marfa hosts install`, `marfa hosts add`, `marfa hosts list`, `marfa hosts get`, `marfa hosts link`, `marfa hosts remove` |
| Choose which machine runs a plugin's connector | `marfa plugins assign` |
| Set or clear a plugin connector's settings and secrets | `marfa plugins settings`, `marfa plugins secret` |
| Map what a connector brings, preview it, and rewrite its items | `marfa plugins mapping set`, `marfa plugins mapping preview`, `marfa plugins mapping rewrite` |
| Pause a connector, resume it, or run it now | `marfa plugins pause`, `marfa plugins resume`, `marfa plugins run` |
| Set how often a connector runs, or return it to its plugin's interval | `marfa plugins interval` |
| Sign a plugin's connector in to its service | `marfa plugins sign-in` |
| See what a key can read | `marfa overview` |
| Read the instance's name and enforcement | `marfa config get` |
| Change one setting, or return it to its default | `marfa config set`, `marfa config unset` |
| Change many settings at once | `marfa config update`, `marfa config replace` |
| List every setting and the value in force | `marfa config settings` |
| Check what changing the addresses would do | `marfa config check-address` |
| Make, list, change and revoke a key | `marfa keys create`, `marfa keys list`, `marfa keys update`, `marfa keys revoke` |
| List the browsers, apps and keys that can sign in | `marfa sign-ins list` |
| Rename a sign-in | `marfa sign-ins rename` |
| End one sign-in | `marfa sign-ins end` |
| End every sign-in of a kind at once | `marfa sign-ins end-all` |
| Link the instance to Marfa Cloud, read the link and unlink | `marfa cloud link`, `marfa cloud status`, `marfa cloud unlink` |
| List, narrow and revoke a connected app | `marfa apps list`, `marfa apps narrow`, `marfa apps revoke` |
| List the app vendors, and give one to another app | `marfa apps vendors list`, `marfa apps vendors move` |
| List and delete an app's own data | `marfa apps vendors data list`, `marfa apps vendors data delete` |
| Manage the owner's passkeys | `marfa owner passkeys list`, `marfa owner passkeys add`, `marfa owner passkeys rename`, `marfa owner passkeys delete` |
| Change the owner's password | `marfa owner password` |
| Recover the owner's password | `marfa owner recover` |
| Claim a new instance | `marfa setup status`, `marfa setup code`, `marfa setup open`, `marfa setup claim` |
| Read and change the owner's username, email, name and avatar, or clear the email or the avatar | `marfa profile show`, `marfa profile update`, `marfa profile avatar` |
| See connectors, their runs and their problems | `marfa connectors list`, `marfa connectors get`, `marfa connectors runs` |
| Remove a connector, or only its state | `marfa connectors delete`, `marfa connectors state delete` |
| See and delete what a removed plugin's connector left | `marfa connectors kept list`, `marfa connectors kept clear` |
| Manage a connector's inbound endpoints and deliveries | `marfa connectors endpoints list`, `marfa connectors endpoints create`, `marfa connectors endpoints retire`, `marfa connectors deliveries list`, `marfa connectors deliveries body`, `marfa connectors deliveries handle` |
| List, make, update and revoke folders, read their sync reports, and list their directories | `marfa folders inventory`, `marfa folders create`, `marfa folders update`, `marfa folders revoke`, `marfa folders health`, `marfa folders directories` |
| Manage webhooks and their deliveries | `marfa webhooks create`, `marfa webhooks list`, `marfa webhooks get`, `marfa webhooks update`, `marfa webhooks replace-secret`, `marfa webhooks delete`, `marfa webhooks deliveries`, `marfa webhooks redeliver` |
| Read the audit log | `marfa audit` |
| List and run the housekeeping jobs, and confirm the server's clock | `marfa housekeeping list`, `marfa housekeeping run`, `marfa housekeeping confirm-clock` |
| See whether a newer release exists, check for one now, and update the server | `marfa update status`, `marfa update check`, `marfa update start` |
| List, take and restore backups, and start afresh on a replaced backup disk | `marfa backups list`, `marfa backups run`, `marfa backups restore`, `marfa backups folder adopt` |
| Manage blob stores and copies | `marfa blobs stores`, `marfa blobs copies`, `marfa blobs delete-copy`, `marfa blobs orphans` |
| Trash, restore and purge an item, and empty the bin | `marfa items trash`, `marfa items restore`, `marfa items purge`, `marfa items bin list`, `marfa items bin empty`, `marfa items bulk-action purge`, `marfa device items purge` |
| Export and restore the instance | `marfa export`, `marfa restore` |

## status

What the instance says about itself, and item counts where the credential reaches them.

### marfa status

```text
marfa status [OPTIONS]
```

## metrics

Instance-wide counters and process uptime. Needs `instance.read`.

### marfa metrics

```text
marfa metrics [OPTIONS]
```

## overview

What the credential can reach: types with counts, edge types, top tags, views, folders and what the credential may do.

### marfa overview

```text
marfa overview [OPTIONS]
```

## whoami

Which server, instance and credential a bare command would use.

### marfa whoami

```text
marfa whoami [OPTIONS]
```

## login

Sign in to a server as an app: a code the owner approves in the browser.

### marfa login

```text
marfa login [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--scope <SCOPE>` | The scopes to ask for. Defaults to everything an owner can hold that the server supports; the consent screen narrows it. |
| `--no-browser` | Print the page to open rather than opening it. |
| `--print-token` | Print the token set instead of keeping it in the keychain, which this leaves unread and unchanged. The server must come from --url, MARFA_API_URL or a profile. |
| `--client-id <ID>` | The client id an earlier sign-in registered, where no keychain remembers it; without one the binary registers again. |
| `--name <NAME>` | The name this sign-in registers under, which is sent to the server and shown to its owner among their sign-ins. Defaults to `marfa on` and this machine's host name without its domain. Giving it registers the binary again. |
| `--fresh-sign-in` | Ask the owner to sign in again in the browser before approving, so the sign-in counts as recent for fifteen minutes: restoring an archive or a backup, moving the sign-in address, changing where backups and files are kept, changing `allow_private_addresses`, adding or relinking a connector host, and installing a newer version of a plugin that changes its connector's code or sign-in ask for one. |

## logout

Sign out of a server: the token is revoked and forgotten. With the keychain off, it revokes the token passed with --key or MARFA_API_KEY.

### marfa logout

```text
marfa logout [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--client-id <ID>` | With the keychain off, the client id the token was issued to, as `marfa login --print-token` printed it. The server revokes a token only for that client. |

## setup

Claim a new instance, obtain a setup code, or open a browser handoff.

### marfa setup

```text
marfa setup [OPTIONS] <COMMAND>
```

### marfa setup status

Show whether this instance has been claimed. Without `--socket`, it asks the one Marfa on this machine.

```text
marfa setup status [OPTIONS]
```

### marfa setup code

Replace the setup code and invalidate earlier setup sessions. Without `--socket`, it asks the one Marfa on this machine.

```text
marfa setup code [OPTIONS]
```

### marfa setup open

Issue a single-use browser handoff and open it. Without `--socket`, it asks the one Marfa on this machine.

```text
marfa setup open [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--no-browser` | Print the handoff link without opening a browser. |
| `--address <URL>` | The address devices sign in at, such as `https://marfa.example.com`. The server holds it, and the link is at it, so it is set first, unless the instance is claimed: an owner's instance keeps the address its owner signs in at. |

### marfa setup claim

Claim the instance. Password and remote setup code use hidden prompts or structured stdin.

```text
marfa setup claim [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--username <USERNAME>` | The username the owner signs in with. Required when using terminal prompts. |
| `--email <EMAIL>` | The owner's email address. It plays no part in signing in. |
| `--name <NAME>` | The owner's display name. It defaults to the username. |
| `--stdin` | Read JSON containing username, password, optional email and name, and code for a remote claim. |
| `--address <URL>` | The address devices sign in at, such as `https://marfa.example.com`. Private socket only. It is set on the server first, before the owner is made, so a claimed instance is never moved by it. |

## owner

The owner's way in: passkeys, the password and recovering it.

### marfa owner

```text
marfa owner [OPTIONS] <COMMAND>
```

### marfa owner passkeys

Manage the owner's registered passkeys.

```text
marfa owner passkeys [OPTIONS] <COMMAND>
```

### marfa owner passkeys list

List every registered owner passkey. Requires `sign_ins.manage`.

```text
marfa owner passkeys list [OPTIONS]
```

### marfa owner passkeys rename

Rename one owner passkey. Requires `sign_ins.manage`.

```text
marfa owner passkeys rename [OPTIONS] --name <NAME> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The passkey's ID. |

| Option | Description |
| --- | --- |
| `--name <NAME>` | The new name. Spaces at each end are trimmed. |

### marfa owner passkeys delete

Delete one passkey. Existing sign-ins and other passkeys stay usable. Requires `sign_ins.manage`.

```text
marfa owner passkeys delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The passkey's ID. |

### marfa owner passkeys add

Open the owner sign-in page, where you sign in yourself and then reach the passkey page. Requires `sign_ins.manage`.

```text
marfa owner passkeys add [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--no-browser` | Print the sign-in URL without opening a browser. |

### marfa owner password

Replace the owner's password. Asks for the current password and the new one with no echo, or reads them from standard input with `--stdin`; a password is never an argument. Ends every browser sign-in and keeps keys and apps. Requires `sign_ins.manage`.

```text
marfa owner password [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--stdin` | Read a JSON object holding `current_password` and `new_password` from standard input instead of asking for them. |

### marfa owner recover

Recover the owner's password using private machine authority; revoke browser sessions. Requires `--socket`.

```text
marfa owner recover [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--stdin` | Read a JSON object containing password from standard input instead of a hidden prompt. |
| `--remove-passkeys` | Remove every passkey in the same recovery. Without this option, passkeys still sign in. |

## profile

The owner's name, username, email address and avatar, with a key or an app's profile permissions.

### marfa profile

```text
marfa profile [OPTIONS] <COMMAND>
```

### marfa profile show

Show the owner's name, username, email address and avatar, as far as profile read permission reaches.

```text
marfa profile show [OPTIONS]
```

### marfa profile update

Change the owner's username, email address, name or avatar with profile write permission for each field.

```text
marfa profile update [OPTIONS] <--username <USERNAME>|--email <EMAIL>|--clear-email|--name <NAME>|--avatar <FILE>|--clear-avatar>
```

| Option | Description |
| --- | --- |
| `--username <USERNAME>` | The username the owner signs in with. Signing in with the old one stops at once. |
| `--email <EMAIL>` | The owner's email address. It plays no part in signing in. |
| `--clear-email` | Remove the owner's email address. |
| `--name <NAME>` | The owner's new display name. |
| `--avatar <FILE>` | A PNG, JPEG or WebP avatar file of 2 MiB or less. The server decides the kind from the bytes. |
| `--clear-avatar` | Remove the owner's avatar. |

### marfa profile avatar

Fetch the owner's avatar. Needs profile read permission for the avatar.

```text
marfa profile avatar [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--output <PATH>` | Where to write the avatar. Omitted, its bytes go to stdout. |

## apps

List, narrow or revoke approved apps.

### marfa apps

```text
marfa apps [OPTIONS] <COMMAND>
```

### marfa apps list

List approved apps, each with the `app.<vendor>` namespaces it holds. Requires `grants.manage`.

```text
marfa apps list [OPTIONS]
```

### marfa apps narrow

Reduce an app's access. Ends tokens and refresh chains that exceed it. Requires `grants.manage`.

```text
marfa apps narrow [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The app grant's ID. |

| Option | Description |
| --- | --- |
| `--scope <SCOPE>` | One scope to keep; repeat for the complete resulting set. |
| `--clear` | Remove every scope. |

### marfa apps revoke

End an app's grant. Its keys and its own data stay unless asked. Requires `grants.manage`. With --remove-data, also `items.purge`; a key or an app's sign-in also needs write on every type under the app's namespaces, and `schema.write` while a type is registered there.

To end only what you have seen, run it with --dry-run, then again with the --confirm value the dry run printed. --remove-data without either asks at a terminal, and elsewhere ends nothing.

```text
marfa apps revoke [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The app grant's ID. |

| Option | Description |
| --- | --- |
| `--revoke-keys` | Also revoke every key the app minted, and every key those keys minted, but an owner's key. |
| `--remove-data` | Also delete for good, in the same write, every item and type of the `app.<vendor>` namespaces the app holds, as `marfa apps vendors data delete` does, with every webhook that names one of those types, whoever made it. Run `marfa backups run` first: only a backup taken before brings them back. Refused, ending nothing, above 1,000 items. It goes ahead while another sign-in of the app uses that data, and then names the sign-ins and keys that did. `marfa apps list` shows beforehand which grants hold the same namespaces. |
| `--dry-run` | Show what would end and be deleted, and end nothing. It refuses as the command without it would. |
| `--confirm <VALUE>` | The value a dry run printed. Nothing ends if what it showed has changed since, or if --revoke-keys or --remove-data differs from the dry run. |

### marfa apps vendors

The `app.<vendor>` namespaces apps hold. An app holds the namespace it registered the first type under; the owner holds one no single app is known to have made, until they give it to an app. Requires `grants.manage`.

```text
marfa apps vendors [OPTIONS] <COMMAND>
```

### marfa apps vendors list

List each vendor with the client ID it was last given to, or `null` for one the owner holds and has not given to an app, and the `software_id` it is bound to. A client that registers that `software_id` holds it too, once the owner approves it.

```text
marfa apps vendors list [OPTIONS]
```

### marfa apps vendors move

Give a vendor to an app, such as one with a new identity, or one the owner holds. The vendor is bound to the `software_id` the client registered, or to the client where it registered none, and the app named reaches its items in place of whoever held it. Only the owner's own credentials may: an app's sign-in or a key an app made is refused.

```text
marfa apps vendors move [OPTIONS] <VENDOR> <CLIENT_ID>
```

| Argument | Description |
| --- | --- |
| `<VENDOR>` | The namespace, such as `app.acme`. |
| `<CLIENT_ID>` | The client ID of the app to give it to, as `marfa apps list` shows it. |

### marfa apps vendors data

What an app keeps under one of its namespaces, hidden from ordinary listings: list it, or delete it for good. An app's sign-in or a key an app made reaches another app's namespace only where the owner allowed the app every app's own data, or that namespace by name.

```text
marfa apps vendors data [OPTIONS] <COMMAND>
```

### marfa apps vendors data list

List the namespace's types, with how many items each holds by state, and its items in every state, the bin included. Requires `grants.manage`; a key or an app's sign-in also needs read on every type under the namespace.

```text
marfa apps vendors data list [OPTIONS] <VENDOR>
```

| Argument | Description |
| --- | --- |
| `<VENDOR>` | The namespace, such as `app.acme`. |

| Option | Description |
| --- | --- |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa apps vendors data delete

Delete for good every item of the namespace in every state, the bin included, then its types, 1,000 items a request, saying how many have gone as it does. Run `marfa backups run` first: only a backup taken before brings them back, and `marfa items restore` cannot. Items of other types that link to them stay and lose the link. The namespace stays with the app that holds it. Requires `grants.manage` and `items.purge`; a key or an app's sign-in also needs write on every type under the namespace, and `schema.write` while a type is registered there.

```text
marfa apps vendors data delete [OPTIONS] --confirm <WORD> <VENDOR>
```

| Argument | Description |
| --- | --- |
| `<VENDOR>` | The namespace, such as `app.acme`. |

| Option | Description |
| --- | --- |
| `--confirm <WORD>` | Confirm permanent deletion with `PURGE`. One of `PURGE`. |

## sign-ins

Sign-ins: every browser, app and key that can reach the server. Requires `sign_ins.manage`.

### marfa sign-ins

```text
marfa sign-ins [OPTIONS] <COMMAND>
```

### marfa sign-ins list

List every browser, app and key that can reach the server, each with its name, its kind and when it was last used. Requires `sign_ins.manage`.

```text
marfa sign-ins list [OPTIONS]
```

### marfa sign-ins rename

Give an app or a key a new name. A key's name is its label; a browser's comes from the browser and can't be changed. Requires `sign_ins.manage`.

```text
marfa sign-ins rename [OPTIONS] <ID> <NAME>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The sign-in's id. |
| `<NAME>` | The new name, which may start with `-`. |

### marfa sign-ins end

End a sign-in at once: its next request is refused, and an app can't refresh its tokens. What it wrote stays unless --remove-data is given, and so do the keys an app minted unless --revoke-keys is given. Requires `sign_ins.manage`. With --remove-data, also `items.purge`; a key or an app's sign-in also needs write on every type under the app's namespaces, and `schema.write` while a type is registered there.

To end only what you have seen, run it with --dry-run, then again with the --confirm value the dry run printed. --remove-data without either asks at a terminal, and elsewhere ends nothing.

```text
marfa sign-ins end [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The sign-in's id. |

| Option | Description |
| --- | --- |
| `--revoke-keys` | For an app, also revoke every key it minted, and every key those keys minted, but an owner's key. Refused for a browser or a key. |
| `--remove-data` | For an app, also delete for good, in the same write, every item and type of the `app.<vendor>` namespaces it holds, with every webhook that names one of those types, whoever made it. Run `marfa backups run` first: only a backup taken before brings them back. Refused for a browser or a key, and above 1,000 items. It goes ahead while another sign-in of the app uses that data, and then names the sign-ins and keys that did. `marfa apps list` shows beforehand which grants hold the same namespaces. |
| `--dry-run` | Show what would end and be deleted, and end nothing. It refuses as the command without it would. |
| `--confirm <VALUE>` | The value a dry run printed. Nothing ends if what it showed has changed since, or if --revoke-keys or --remove-data differs from the dry run. |

### marfa sign-ins end-all

End every sign-in of the chosen kinds at once, except the ones named with --keep. With no --kind it ends every browser. It refuses, ending nothing, when a --keep names no sign-in. It ends them one at a time, carries on past one it cannot end, says how many it ended and names each one it could not, with the server's request ID where it sent one. Requires `sign_ins.manage`.

```text
marfa sign-ins end-all [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--kind <KIND>` | The kinds to end. Repeat it for several; the default is browser. One of `browser`, `app`, `key`. |
| `--keep <ID>` | A sign-in to leave as it is. Repeat it for several. |

## cloud

Marfa Cloud: link this instance to it, read the link and unlink. Requires `config.manage`.

### marfa cloud

```text
marfa cloud [OPTIONS] <COMMAND>
```

### marfa cloud link

Link this instance to Marfa Cloud: print a code and an approval page, wait for the owner to approve the link there, then show the link. Needs `config.manage`.

Marfa Cloud is in alpha, and the command says so before it starts.

Check that the code on the approval page matches the one printed here, and approve only if it does. The page is opened in a browser only when this command runs on the instance's own machine and reaches it through its local socket; with a key or an app sign-in it is printed and never opened, so nothing the server sends can lead a browser to approve another instance.

The command waits until the link is approved, refused or has expired, as the server decides; it has no time limit of its own. Ctrl-C leaves the link pending: run `marfa cloud link` again to wait on it, or `marfa cloud unlink` to cancel it. A link that is already pending is waited on as it was started, and a link that is already made is refused.

The instance's sign-in address moves to Marfa Cloud by default. A key cannot move it: the link is made, the address stays, and the command that moves it from an app sign-in or the local socket is printed. When the move needs confirming, the consequences are printed and asked about at a terminal; without one, pass --confirm-address-change to accept them, or --keep-sign-in-address to leave the address alone.

Exit 0: linked, or the sign-in address move waits as printed. Exit 1: the server refused, or the link was refused, expired or ended. Exit 3: the server could not be reached for a minute. Exit 5: the credential was refused. Exit 130: ended with Ctrl-C.

Under --json two records come out on standard output, one per line: the pending link as soon as it exists, then the link as the wait ended. The code, the approval page and the instruction to check the code are printed on standard error.

```text
marfa cloud link [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--keep-sign-in-address` | Leave the sign-in address where it is instead of moving it to Marfa Cloud. |
| `--confirm-address-change` | Accept moving the sign-in address, which signs everyone out and can strand passkeys and apps, without being asked. |

### marfa cloud unlink

End the link, or cancel one that is still pending. Needs `config.manage`.

Where the link moved the sign-in address, unlinking puts it back, which signs everyone out. That needs an app sign-in from the last fifteen minutes or the local socket, never a key, and it needs confirming: the consequences are printed and asked about at a terminal; without one, pass --confirm-address-change.

Marfa Cloud is told when the instance is unlinked. If it cannot be reached the command says so, and the instance keeps trying.

Exit 0: nothing is linked any more. Exit 1: the server refused, ending nothing. Exit 5: the credential was refused.

```text
marfa cloud unlink [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--confirm-address-change` | Accept putting the sign-in address back, which signs everyone out and can strand passkeys and apps, without being asked. |

### marfa cloud status

The link to Marfa Cloud: whether it is waiting for approval, made, failed or absent, with its name, address, the connector and where the sign-in address stands. Needs `config.manage`.

Exit 0 whenever the link could be read, whatever its state. Exit 1: the server refused. Exit 5: the credential was refused.

```text
marfa cloud status [OPTIONS]
```

## items

Items: create, read, change, tag, link, attach, and the bulk operations.

### marfa items

```text
marfa items [OPTIONS] <COMMAND>
```

### marfa items list

List items on the server, a page at a time.

```text
marfa items list [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | A type identifier, with its subtypes; repeat it for more, up to ten. |
| `--state <STATE>` | A state to answer; repeat it for more. `any` is every state, and is given alone. Unset answers the active state. One of `active`, `archived`, `trashed`, `revoked`, `any`. |
| `--source <SOURCE>` | The source the items were written under. |
| `--tier <TIER>` | One tier, or `all`. One of `library`, `feed`, `all`. |
| `--tag <TAG>` | Items must carry every tag given. |
| `--filter <FILTER>` | A property filter in the server's filter grammar. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. With `--cursor`, name the zone the first page was read in if this computer's zone has changed since. |
| `--sort <SORT>` | The field to order by: `created-at` (the server's default), `updated-at`, `occurred-at`, `last-activity-at` or `properties.<name>`. |
| `--direction <DIRECTION>` | `asc` or `desc`; the server's default is newest first. One of `asc`, `desc`. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--updated-after <TIME>` | Inclusive lower bound on the modification time: the catch-up filter. |
| `--updated-before <TIME>` | Exclusive upper bound on the modification time. |
| `--include <NAME>` | Extra to add to each item: `display` (its name and preview), `edges`, `extensions` or `metadata`; `hidden` also returns `system.*` and `app.*` items. Repeatable. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa items summaries

Item names, sources and creation times, newest first, of the types the credential reads.

```text
marfa items summaries [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | Only items of this exact type. |
| `--query <QUERY>` | Text to find in item names, ignoring case. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa items bin

Read and empty the bin, as far as the credential reads its types. Requires `items.purge`.

```text
marfa items bin [OPTIONS] <COMMAND>
```

### marfa items bin list

List what the bin holds, when each item is eligible for automatic deletion, and the retention, one page at a time.

```text
marfa items bin list [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | Only this exact item type. |
| `--id <ID>` | Only this item, by its id; repeat for more, up to 50. |
| `--query <QUERY>` | Match item names, ignoring case. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa items bin empty

Permanently delete everything in the bin, 200 at a time, and say how many have gone as it does. It stops where a deletion could not be confirmed; run it again to carry on, as an interrupted run is safe to repeat. Items that changed meanwhile stay in the bin, and it says how many. If a batch fails, the error says how many had gone, and with --json carries the count as "purged".

```text
marfa items bin empty [OPTIONS] --confirm <WORD>
```

| Option | Description |
| --- | --- |
| `--confirm <WORD>` | Confirm permanent deletion with `PURGE`. One of `PURGE`. |

### marfa items get

One item by id, in any state, the bin included.

```text
marfa items get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--include <NAME>` | Extra to add to the item: `backrefs`, `display` (its name and preview, and each neighbor's), `neighbors`, `reading` (what became of a file item's file), `versions` or `writer`; repeatable. |

### marfa items link

Print an item's link, one line, or open it. The link is the address the item's own server gives, the bin included.

```text
marfa items link [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--app` | Give the link that opens the item in a Marfa app on this device, `marfa://` and the instance and item ids, in place of the address that opens in a browser. |
| `--open` | Open the link with the system's opener in place of printing it. If nothing opens it, the link is printed and the command fails. |

### marfa items create

Create an item.

```text
marfa items create [OPTIONS] --type <TYPE>
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | The type the item is. |
| `--properties <JSON>` | The properties, as a JSON object. |
| `--prop <KEY=VALUE>` | One property as key=value, repeatable. The value is read as the field's kind, which the CLI looks up on the server: a whole number, a number, true or false, or JSON for an object or a list. A field the type does not name is sent as text. |
| `--tag <TAG>` | A tag, repeatable. |
| `--tier <TIER>` | The tier to write it at; the server's default is the library. One of `library`, `feed`. |
| `--state <STATE>` | The state to create it in. One of `active`, `archived`, `trashed`, `revoked`. |
| `--occurred-at <TIME>` | The item's own time, RFC 3339. Defaults to now. |
| `--source <SOURCE>` | The source to key and stamp it with: the key's own, one it claims, or an import source `import:TYPE/NAME` of this item's type. Any other is refused. |
| `--source-id <SOURCE_ID>` | The id this item has in the system it came from: the natural key. |
| `--id <ID>` | The id to mint it under. Omitted, the server mints one. |
| `--create-only` | Create only: where an item already holds the source and source id, or the id, the server writes nothing and answers `item_exists`. |
| `--version <VERSION>` | The version this create is conditional on, where its natural key resolves an item the server already holds. |
| `--edges <JSON>` | Edges to write with it, as the JSON object the operation takes. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items update

Change an item's properties or fields, conditional on the version read.

```text
marfa items update [OPTIONS] --version <VERSION> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version the edit was based on. Required: the server refuses an update that names no version. |
| `--properties <JSON>` | The properties, as a JSON object. |
| `--prop <KEY=VALUE>` | One property as key=value, repeatable. The value is read as the field's kind, which the CLI looks up on the server: a whole number, a number, true or false, or JSON for an object or a list. A field the type does not name is sent as text. |
| `--replace` | Replace the properties whole instead of merging the ones given. |
| `--clear-property <NAME>` | A property to remove from the item, leaving every other as it is. Repeat it to remove more than one. |
| `--type <TYPE>` | Move the item to this type. |
| `--retype` | Let the type change even where the target type is enforced. |
| `--tier <TIER>` | The tier to move the item to. One of `library`, `feed`. |
| `--occurred-at <TIME>` | The item's own time, RFC 3339. |
| `--source-id <KEY>` | The natural key to move the item to. The server refuses one another item already holds. |
| `--edges <JSON>` | Edges to write with it, as the JSON object the operation takes. |
| `--conflict <CONFLICT>` | How a colliding write is settled: `auto` asks the server to resolve within its own transaction. One of `auto`. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items trash

Move one or more items to the bin, all of them or none. With `--socket`, name one item and its `--version` from `items summaries`.

```text
marfa items trash [OPTIONS] <ID>...
```

| Argument | Description |
| --- | --- |
| `<ID>...` | One or more item ids, up to 20. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version you read, for one item. If the item has changed since, nothing is moved. With `--socket` it is required. |
| `--dry-run` | Show what the trash would move to the bin, the items beneath included, and move nothing. |
| `--digest <DIGEST>` | The digest `--dry-run` gave for the same ids. If what the trash would move to the bin has changed since, nothing is moved. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items trash-named

Move only the items named to the bin, all of them or none. Nothing beneath them goes too: their children and parts stay where they are.

```text
marfa items trash-named [OPTIONS] <ID[@VERSION]>...
```

| Argument | Description |
| --- | --- |
| `<ID[@VERSION]>...` | One to 20 items, each an `ID`, or `ID@VERSION` to move it only if it still holds the version you read. |

| Option | Description |
| --- | --- |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items restore

Take an item out of the bin. With `--socket`, name its `--version` from `items bin list`.

```text
marfa items restore [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version you read. If the item has changed since, nothing is restored. With `--socket` it is required. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items transition

Move an item to another lifecycle state.

```text
marfa items transition [OPTIONS] --state <STATE> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--state <STATE>` | The state to move it to. One of `active`, `archived`, `trashed`. |
| `--from <FROM>` | The state you read the item in. If it is in another state now, nothing moves and the server answers `state_conflict`. One of `active`, `archived`, `trashed`. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items purge

Destroy an item in the bin irrecoverably. Needs `items.purge`, or a plugin's connector key and an item only its connector wrote. With `--socket`, name its `--version` from `items bin list`.

```text
marfa items purge [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version you read before the item went to the bin. If the item has changed since, nothing is purged. With `--socket` it is required. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items versions

One page of the snapshots an item's history holds, oldest first. Pass the answer's `next_cursor` as `--cursor` for the next page.

```text
marfa items versions [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa items tags

An item's tags: add, remove or replace them.

```text
marfa items tags [OPTIONS] <COMMAND>
```

### marfa items tags add

Put tags on an item.

```text
marfa items tags add [OPTIONS] <ID> <TAGS>...
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TAGS>...` | One or more tags. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The item version you read. If the item has changed since, no tag is added. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items tags remove

Take one tag off an item.

```text
marfa items tags remove [OPTIONS] <ID> <TAG>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TAG>` | The tag to take off. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The item version you read. If the item has changed since, the tag stays. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items tags replace

Write an item's tags whole, dropping any not named; none at all clears them.

```text
marfa items tags replace [OPTIONS] <ID> [TAGS]...
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `[TAGS]...` | The tags the item is to carry. |

| Option | Description |
| --- | --- |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items edges

The edges leaving an item.

```text
marfa items edges [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--type <TYPE>` | Only edges of this type. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa items backrefs

The edges arriving at an item.

```text
marfa items backrefs [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--type <TYPE>` | Only edges of this type. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa items add

Add a file as an item of its own: upload its bytes and create a file item for them.

```text
marfa items add [OPTIONS] <FILE>
```

| Argument | Description |
| --- | --- |
| `<FILE>` | The file to add. |

| Option | Description |
| --- | --- |
| `--mime-type <TYPE>` | The file's MIME type. Guessed from the extension when omitted. |
| `--title <TITLE>` | The file item's title. Defaults to the file's name. |
| `--type <TYPE>` | The file item's type. Defaults to `core.file`, or the image, audio, video or web page subtype when the MIME type says. |
| `--tag <TAG>` | A tag, repeatable. |
| `--tier <TIER>` | The tier to write it at; the server's default is the library. One of `library`, `feed`. |
| `--if-duplicate <WHAT>` | What to do when an item already holds this file's bytes: `ask` says what matches and asks at a terminal, and elsewhere adds the file and says what matched; `add` adds without looking; `skip` adds nothing. One of `ask`, `add`, `skip`. Default: `ask`. |

### marfa items attach

Attach a file: upload its bytes, create a file item for them, and link it to the item with an `attached-to` edge.

```text
marfa items attach [OPTIONS] <ID> <FILE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item the file belongs to. |
| `<FILE>` | The file to attach. |

| Option | Description |
| --- | --- |
| `--mime-type <TYPE>` | The file's MIME type. Guessed from the extension when omitted. |
| `--title <TITLE>` | The file item's title. Defaults to the file's name. |
| `--type <TYPE>` | The file item's type. Defaults to `core.file`, or the image, audio, video or web page subtype when the MIME type says. |
| `--if-duplicate <WHAT>` | What to do when an item already holds this file's bytes: `ask` says what matches and asks at a terminal, and elsewhere adds the file and says what matched; `add` adds without looking; `skip` adds nothing. One of `ask`, `add`, `skip`. Default: `ask`. |

### marfa items stats

Item counts, by state, by type or by source.

```text
marfa items stats [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--by <BY>` | What to count by. One of `state`, `type`, `source`. |

### marfa items occurrences

Occurrences of `core.event` items in a window.

```text
marfa items occurrences [OPTIONS] --from <TIME> --to <TIME>
```

| Option | Description |
| --- | --- |
| `--from <TIME>` | The window's start, RFC 3339. |
| `--to <TIME>` | The window's end, RFC 3339. |
| `--type <TYPE>` | A type identifier to narrow to. |
| `--include <NAME>` | Extra to add to each item: `display`, its name and preview. |

### marfa items bulk

Upsert many items in one request.

```text
marfa items bulk [OPTIONS] --file <PATH>
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A JSON file holding the items, or the whole body with `items` in it; `-` reads stdin. |
| `--mode <MODE>` | `upsert` or `create_only`. |
| `--atomic` | Refuse the whole request if any entry is refused. |
| `--no-fanout` | Do not deliver the writes to webhooks. |
| `--retype` | Let entries change the type of the items they land on. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa items bulk-get

Read many items by id in one request.

```text
marfa items bulk-get [OPTIONS] <ID>...
```

| Argument | Description |
| --- | --- |
| `<ID>...` | The item ids. |

| Option | Description |
| --- | --- |
| `--include <NAME>` | Extra to add to each item: `display` (its name and preview), `edges`, `extensions`, `metadata` or `writer`; `hidden` also returns `system.*` and `app.*` items. Repeatable. |

### marfa items counts

Count, for each item, the active items an edge type links to it or the rows it holds in a table, in one request.

```text
marfa items counts [OPTIONS] <--backref <EDGE_TYPE>|--edge <EDGE_TYPE>|--table <TABLE>> <ID>...
```

| Argument | Description |
| --- | --- |
| `<ID>...` | The item ids, at most 100. |

| Option | Description |
| --- | --- |
| `--backref <EDGE_TYPE>` | Count the items an edge of this type leaves each item for, such as `parent-of` for children. |
| `--edge <EDGE_TYPE>` | Count the items with an edge of this type to each item, such as `in-collection` for a collection's members. |
| `--table <TABLE>` | Count the rows each item holds in this table. |

### marfa items titles

Find the items titled by each name, in one request.

```text
marfa items titles [OPTIONS] <NAMES>...
```

| Argument | Description |
| --- | --- |
| `<NAMES>...` | The titles to look for, at most 200. |

### marfa items blobs

Find the items the credential can read that hold each file hash, in one request: what `items add` and `items attach` ask before they upload.

```text
marfa items blobs [OPTIONS] <HASHES>...
```

| Argument | Description |
| --- | --- |
| `<HASHES>...` | The hashes to look for, each `sha256:` and 64 lowercase hexadecimal digits, at most 200. |

### marfa items addresses

Find the items that hold each web address in a `url` field, however the address is written, in one request. Each item names the fields that hold it: `url` for the item's own web address, another field such as `source_url` for one that mentions it.

```text
marfa items addresses [OPTIONS] <ADDRESS>...
```

| Argument | Description |
| --- | --- |
| `<ADDRESS>...` | The web addresses to look for, each an absolute URL, at most 100. |

| Option | Description |
| --- | --- |
| `--state <STATE>` | A state to answer; repeat it for more. Unset answers active and archived items; name `trashed` to find items in the bin. One of `active`, `archived`, `trashed`, `revoked`. |
| `--field <FIELD>` | Match only this field, such as `url`; repeat it for more. |
| `--type <TYPE>` | Answer only items of this type and its subtypes; repeat it for more, at most 10. |
| `--include <NAME>` | `hidden` also answers `system.*` and `app.*` items. |

### marfa items lookup

Items by link, natural key or id, in every state, with the tombstones purges left for the keys named.

```text
marfa items lookup [OPTIONS] --type <TYPE>
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | The type the links are held in and the tombstones kept under. |
| `--link <VALUE>` | A link value; repeat for more. |
| `--source <SOURCE>` | The source the `--source-id` natural keys are under. |
| `--source-id <ID>` | A natural key's `source_id`; repeat for more. |
| `--id <ID>` | An item id; repeat for more. |
| `--include <NAME>` | Extra to add to each item: `display` (its name and preview) or `edges`; repeatable. |

### marfa items tombstones

Settle the tombstones purges left at a later time.

```text
marfa items tombstones [OPTIONS] --type <TYPE> --settled-at <TIME>
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | The type the tombstones are kept under. |
| `--link <VALUE>` | A link value; repeat for more. |
| `--source <SOURCE>` | The source the `--source-id` natural keys are under. |
| `--source-id <ID>` | A natural key's `source_id`; repeat for more. |
| `--settled-at <TIME>` | The vendor-side change time, RFC 3339; one earlier than a tombstone holds leaves it as it is. |

### marfa items bulk-action

Apply one action to every item a filter selects, as a job.

```text
marfa items bulk-action [OPTIONS] <COMMAND>
```

### marfa items bulk-action transition

Move every matching item to a state.

```text
marfa items bulk-action transition [OPTIONS] <STATE>
```

| Argument | Description |
| --- | --- |
| `<STATE>` | The state to move them to. The options below select which items move, so `--state` there is the state they are in now. One of `active`, `archived`, `trashed`. |

| Option | Description |
| --- | --- |
| `--type <TYPE>` | A type identifier; its subtypes are included. |
| `--state <STATE>` | One state. Unset excludes the bin, as a listing does; there is no `any` on this operation. One of `active`, `archived`, `trashed`, `revoked`. |
| `--source <SOURCE>` | The source the items were written under. |
| `--tier <TIER>` | One tier. One of `library`, `feed`. |
| `--tag <TAG>` | Items must carry every tag given. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--filter <FILTER>` | A property filter in the server's filter grammar. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. |
| `--dry-run` | Report what the action would touch and touch nothing. |
| `--max-items <MAX_ITEMS>` | Refuse if more than this many items match. |
| `--no-fanout` | Do not deliver the writes to webhooks. |

### marfa items bulk-action purge

Destroy every matching item that is in the bin when the job reaches it; any other match is left as it is and reported. Match the bin with `--state trashed`. Needs `items.purge` and `--confirm PURGE`.

```text
marfa items bulk-action purge [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--confirm <WORD>` | The word `PURGE`, because the operation asks for it out loud. |
| `--type <TYPE>` | A type identifier; its subtypes are included. |
| `--state <STATE>` | One state. Unset excludes the bin, as a listing does; there is no `any` on this operation. One of `active`, `archived`, `trashed`, `revoked`. |
| `--source <SOURCE>` | The source the items were written under. |
| `--tier <TIER>` | One tier. One of `library`, `feed`. |
| `--tag <TAG>` | Items must carry every tag given. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--filter <FILTER>` | A property filter in the server's filter grammar. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. |
| `--dry-run` | Report what the action would touch and touch nothing. |
| `--max-items <MAX_ITEMS>` | Refuse if more than this many items match. |
| `--no-fanout` | Do not deliver the writes to webhooks. |

### marfa items bulk-action tags

Add tags to, and remove tags from, every matching item.

```text
marfa items bulk-action tags [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--add <TAG>` | A tag to add, repeatable. |
| `--remove <TAG>` | A tag to remove, repeatable. |
| `--type <TYPE>` | A type identifier; its subtypes are included. |
| `--state <STATE>` | One state. Unset excludes the bin, as a listing does; there is no `any` on this operation. One of `active`, `archived`, `trashed`, `revoked`. |
| `--source <SOURCE>` | The source the items were written under. |
| `--tier <TIER>` | One tier. One of `library`, `feed`. |
| `--tag <TAG>` | Items must carry every tag given. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--filter <FILTER>` | A property filter in the server's filter grammar. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. |
| `--dry-run` | Report what the action would touch and touch nothing. |
| `--max-items <MAX_ITEMS>` | Refuse if more than this many items match. |
| `--no-fanout` | Do not deliver the writes to webhooks. |

### marfa items bulk-action tier

Move every matching item to a tier.

```text
marfa items bulk-action tier [OPTIONS] <TIER>
```

| Argument | Description |
| --- | --- |
| `<TIER>` | The tier to move them to. The options below select which items move, so `--tier` there is the tier they are in now. One of `library`, `feed`. |

| Option | Description |
| --- | --- |
| `--type <TYPE>` | A type identifier; its subtypes are included. |
| `--state <STATE>` | One state. Unset excludes the bin, as a listing does; there is no `any` on this operation. One of `active`, `archived`, `trashed`, `revoked`. |
| `--source <SOURCE>` | The source the items were written under. |
| `--tier <TIER>` | One tier. One of `library`, `feed`. |
| `--tag <TAG>` | Items must carry every tag given. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--filter <FILTER>` | A property filter in the server's filter grammar. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. |
| `--dry-run` | Report what the action would touch and touch nothing. |
| `--max-items <MAX_ITEMS>` | Refuse if more than this many items match. |
| `--no-fanout` | Do not deliver the writes to webhooks. |

### marfa items bulk-action properties

Merge a patch into every matching item's properties.

```text
marfa items bulk-action properties [OPTIONS] --patch <JSON>
```

| Option | Description |
| --- | --- |
| `--patch <JSON>` | The patch, as a JSON object. |
| `--type <TYPE>` | A type identifier; its subtypes are included. |
| `--state <STATE>` | One state. Unset excludes the bin, as a listing does; there is no `any` on this operation. One of `active`, `archived`, `trashed`, `revoked`. |
| `--source <SOURCE>` | The source the items were written under. |
| `--tier <TIER>` | One tier. One of `library`, `feed`. |
| `--tag <TAG>` | Items must carry every tag given. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--filter <FILTER>` | A property filter in the server's filter grammar. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. |
| `--dry-run` | Report what the action would touch and touch nothing. |
| `--max-items <MAX_ITEMS>` | Refuse if more than this many items match. |
| `--no-fanout` | Do not deliver the writes to webhooks. |

### marfa items bulk-action occurred-at

Set every matching item's own time.

```text
marfa items bulk-action occurred-at [OPTIONS] --occurred-at <TIME>
```

| Option | Description |
| --- | --- |
| `--occurred-at <TIME>` | The time to set, RFC 3339. |
| `--type <TYPE>` | A type identifier; its subtypes are included. |
| `--state <STATE>` | One state. Unset excludes the bin, as a listing does; there is no `any` on this operation. One of `active`, `archived`, `trashed`, `revoked`. |
| `--source <SOURCE>` | The source the items were written under. |
| `--tier <TIER>` | One tier. One of `library`, `feed`. |
| `--tag <TAG>` | Items must carry every tag given. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--filter <FILTER>` | A property filter in the server's filter grammar. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. |
| `--dry-run` | Report what the action would touch and touch nothing. |
| `--max-items <MAX_ITEMS>` | Refuse if more than this many items match. |
| `--no-fanout` | Do not deliver the writes to webhooks. |

### marfa items bulk-action job

A bulk-action job's state.

```text
marfa items bulk-action job [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The job id. |

### marfa items bulk-action cancel

Cancel a bulk-action job.

```text
marfa items bulk-action cancel [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The job id. |

### marfa items import

Read a CSV, TSV, JSON, JSON Lines or Excel file and write its records as items of one type. A record finds its item again by the column `--match-key` names, under the source `import:TYPE/NAME` that `--as` names, or by a column of item ids that `--match-id` names. With neither, a column of item ids headed `id` is matched. Shows what would change first and asks before it saves, or saves at once with `--yes`. With `--json`, or without a terminal, and without `--yes`, nothing is saved. An item whose fields another writer changed after the preview, or whose key another item took, is left as it is and reported as changed since the preview. Tags are checked only when the file changes them: tags added in Marfa since the preview are kept, and the file's other fields are written, when the file's tags are the item's tags at the preview; when the file changes the tags and the item's tags changed since the preview, the item is left as it is and reported. A column headed `occurred_at`, or sent there with `--map`, sets the item's own time. It is read as a `datetime` field is, with `--date-format` and `--time-zone`, except that a date alone is midnight in the zone `--time-zone` names and is refused without one. A blank cell leaves the time as it is, with or without `--blanks clear`.

```text
marfa items import [OPTIONS] --type <TYPE> --as <NAME> <FILE>
```

| Argument | Description |
| --- | --- |
| `<FILE>` | The file to read. |

| Option | Description |
| --- | --- |
| `--type <TYPE>` | The type of the items to write. |
| `--as <NAME>` | The name of this import: 1 to 64 lowercase letters, digits, `.`, `_` or `-`. Items are written under the source `import:TYPE/NAME`, where TYPE is `--type`, and a later import finds them again by the key under that source. Two files whose keys can repeat use two names, and the same name under another type is another source. |
| `--link <HEADER=EDGE_TYPE:TARGET>` | Link each item to the item a column of the file names, as `HEADER=EDGE_TYPE:TARGET`: an edge of `EDGE_TYPE` from the file's item to that one. `TARGET` says how a cell names it: `TYPE` matches the title of an item of that type, `TYPE/FIELD` matches a field, and `import:TYPE/NAME` matches the source id that import gave. A cell that matches no item, or more than one, refuses its record. A later run that names another item moves or replaces the links an import of this name wrote, and never changes others. A blank cell leaves the links as they are, and with `--blanks clear` removes the import's. The column fills a field only when `--map` also sends it to one. Repeat it for more. |
| `--format <FORMAT>` | The file's format. Left out, the file's extension names it. One of `csv`, `tsv`, `json`, `jsonl`, `xlsx`. |
| `--sheet <NAME>` | The sheet of a workbook to read, by name. A workbook with several sheets needs one. |
| `--encoding <NAME>` | The text encoding of a CSV, TSV, JSON or JSON Lines file, such as `windows-1252`. Left out, the file is read as UTF-8. |
| `--map <HEADER=NAME>` | Send a header of the file to the column or field it names, as `HEADER=NAME`. Repeat it for more. |
| `--skip <HEADER>` | Leave a column of the file out. Repeat it for more. |
| `--match-key <HEADER>` | The file's column whose values find each record again: a column of the table for rows, and the identifier at the source for items. With `--new-table`, it checks that no two rows of the file share a key, and it lets a run that stopped be run again against the new table, which finds the saved rows by the key. |
| `--match-id <HEADER>` | The file's column that holds the ids of the rows or items to change. |
| `--date-format <HEADER=LAYOUT>` | How a column writes its dates and times, as `HEADER=LAYOUT`, such as `Date=DD/MM/YYYY`. A layout is made of `YYYY`, `MM`, `DD`, `HH`, `mm` and `ss`; any other character stands for itself. Repeat it for more columns. |
| `--time-zone <NAME>` | The time zone a date and time without one is read in, as an IANA name such as `Europe/London`. |
| `--blanks <BLANKS>` | What a blank cell does to a record that already holds a value: `skip` leaves the value as it is, and `clear` clears it. A blank `occurred_at` cell of an item leaves its time as it is in both. One of `skip`, `clear`. Default: `skip`. |
| `--preview` | Show what the import would do and save nothing. It exits with status 1 when any record is refused, as a save does. |
| `--yes` | Save without asking, after showing what will change. Without it, a terminal is asked; with `--json`, or with no terminal, nothing is saved. |

### marfa items export

Write the items of one type, the items a filter selects or the items of a saved view to a file, as CSV, TSV, JSON or JSON Lines, which `items import` reads back as it is. Each item is written with its tags and its own time, `occurred_at`, in UTC. With `--type` or `--filter`, active and archived items are written and items in the bin are left out; with `--view`, the items the view lists are written. The items a view or a filter selects must all be of one type, or `--type` must name the one to write.

```text
marfa items export [OPTIONS] <--type <TYPE>|--filter <FILTER>|--view <ID>>
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | The type of the items to write: the columns are its fields. Items of its subtypes are left out and counted. |
| `--filter <FILTER>` | Only the items a property filter in the server's filter grammar selects. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the filter or the view's filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. |
| `--view <ID>` | Only the items a saved view lists, in its order. |
| `--format <FORMAT>` | The file's format: `csv`, `tsv`, `json` or `jsonl`. Left out, the extension of `--output` names it, and a CSV file is written otherwise. One of `csv`, `tsv`, `json`, `jsonl`. |
| `--output <PATH>` | Write the file here, which takes the place of a file already there only once the whole file has arrived. Left out, the file goes to standard output and the report to standard error. |
| `--guard-formulas` | Put an apostrophe before each text cell a spreadsheet would read as a formula (one that starts with `=`, `+`, `-`, `@`, a tab or a carriage return), in a CSV or TSV file. An import of the file keeps the apostrophe. |

## edges

Edges between items.

### marfa edges

```text
marfa edges [OPTIONS] <COMMAND>
```

### marfa edges list

List edges on the server, a page at a time.

```text
marfa edges list [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | Only edges of this type. |
| `--updated-after <TIME>` | Inclusive lower bound on the modification time: the catch-up filter. |
| `--updated-before <TIME>` | Exclusive upper bound on the modification time. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa edges get

One edge by id.

```text
marfa edges get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The edge id. |

### marfa edges create

Link two items with an edge.

```text
marfa edges create [OPTIONS] --from-id <ID> --to-id <ID> --type <TYPE>
```

| Option | Description |
| --- | --- |
| `--from-id <ID>` | The item the edge points from. |
| `--to-id <ID>` | The item the edge points to. |
| `--type <TYPE>` | The edge type. |
| `--properties <JSON>` | The edge's properties, as a JSON object. |
| `--id <ID>` | The id to mint it under. Omitted, the server mints one. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa edges update

Change an edge's properties, or move one of its ends, conditional on the version read.

```text
marfa edges update [OPTIONS] --version <VERSION> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The edge id. |

| Option | Description |
| --- | --- |
| `--properties <JSON>` | The properties, as a JSON object. Whole values. |
| `--from-id <ID>` | Move the edge's from end to this item, where each to end holds one edge of its type. |
| `--to-id <ID>` | Move the edge's to end to this item, where each from end holds one edge of its type. |
| `--version <VERSION>` | The version the edit was based on. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa edges delete

Remove an edge.

```text
marfa edges delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The edge id. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | Remove the edge only if it is still at this version; otherwise Marfa keeps it and answers `version_conflict`. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa edges bulk

Upsert many edges in one request.

```text
marfa edges bulk [OPTIONS] --file <PATH>
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A JSON file holding the edges, or the whole body with `edges` in it; `-` reads stdin. |
| `--mode <MODE>` | `upsert` or `create_only`. |
| `--atomic` | Refuse the whole request if any entry is refused. |
| `--no-fanout` | Do not deliver the writes to webhooks. |

## edge-types

The edge types an instance holds.

### marfa edge-types

```text
marfa edge-types [OPTIONS] <COMMAND>
```

### marfa edge-types list

Every edge type the instance holds.

```text
marfa edge-types list [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--counts` | Add to each edge type the key reads the `count` of its edges the key can read. |

### marfa edge-types register

Register an edge type from its definition. Needs `metadata.edge_types:write` and write on its id and any reverse name in the key's edge map.

```text
marfa edge-types register [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |

### marfa edge-types delete

Remove a registered edge type. Needs `schema.write` and write on its id and any reverse name in the key's edge map.

```text
marfa edge-types delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The edge type id. |

## transfers

Transfers: start an import or an export on the server, read one or list the open ones, confirm what an import previewed, cancel one, and fetch an export's file.

### marfa transfers

```text
marfa transfers [OPTIONS] <COMMAND>
```

### marfa transfers start

Start an import or an export on the server from the request body, an `import` or an `export` object. An import names the file, its target and its options, and without `confirm: true` stops at `previewed` and saves nothing. An export names what to write and its format, and its file is fetched with `marfa transfers file`.

```text
marfa transfers start [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |

### marfa transfers show

A transfer's phase, progress, preview and report. Only the key that started it, or any access token of the refresh chain of the app that started it, reads it.

```text
marfa transfers show [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The transfer id. |

### marfa transfers list

The open transfers this key or app started, each as its phase and times, without its preview or report. A key that maintains the instance sees every open transfer.

```text
marfa transfers list [OPTIONS]
```

### marfa transfers confirm

Write a previewed import. Refused on any other phase.

```text
marfa transfers confirm [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The transfer id. |

### marfa transfers cancel

Stop a transfer: nothing more is sent, what was saved stands and the report says what was not attempted. The key that started it, any access token of the refresh chain of the app that started it, or a key that maintains the instance may cancel it.

```text
marfa transfers cancel [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The transfer id. |

### marfa transfers file

Fetch a completed export's file, kept for 7 days. Only the key that started it, or any access token of the refresh chain of the app that started it, reads it.

```text
marfa transfers file [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The transfer id. |

| Option | Description |
| --- | --- |
| `--output <PATH>` | Where to write the file. Omitted, it goes to stdout. |

## hosts

Connector hosts, the machines that run connectors: make one and print its one-time link, list, read, link again and remove them.

### marfa hosts

```text
marfa hosts [OPTIONS] <COMMAND>
```

### marfa hosts install

Set up the connector host on this computer, so that it runs connectors for the Marfa this command is signed in to, which may be on another computer. It checks GitHub's proof of the newest plugins release, makes the host, installs and links its program, starts it and waits until Marfa hears from it. When this computer already has a host for this Marfa, it says which and changes nothing, and exits 1 if the host's program isn't running, unless you set it up with `--no-service`. Requires `connectors.manage` and a sign-in from the last fifteen minutes, which it asks for in the browser, or the private local command (`--socket`).

```text
marfa hosts install [OPTIONS] [NAME]
```

| Argument | Description |
| --- | --- |
| `[NAME]` | The name people see for the host. Defaults to this computer's name. |

| Option | Description |
| --- | --- |
| `--replace` | Replace a link this computer's program already holds. That deletes every connector's key and code on this computer. |
| `--no-service` | Install no service, where you run `marfa-connector-host run` under a supervisor of your own. |

### marfa hosts add

Make a connector host, a machine that runs connectors, and print its one-time link, for a host on another computer: `marfa hosts install` sets one up on this computer. Give the link to the host program once, within 15 minutes. Requires `connectors.manage` and a sign-in from the last fifteen minutes, or the private local command (`--socket`).

```text
marfa hosts add [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The name people see for the host, such as the machine's. |

### marfa hosts list

Every connector host, with the connectors assigned to each. Requires `connectors.manage`.

```text
marfa hosts list [OPTIONS]
```

### marfa hosts get

One connector host, with the connectors assigned to it. Requires `connectors.manage`.

```text
marfa hosts get [OPTIONS] <HOST>
```

| Argument | Description |
| --- | --- |
| `<HOST>` | The host's ID or name. |

### marfa hosts link

Make a fresh one-time link for a host, to move it to another computer: `marfa hosts install` sets one up on this computer. Redeeming it revokes the host's key. Requires `connectors.manage` and a sign-in from the last fifteen minutes, or the private local command (`--socket`).

```text
marfa hosts link [OPTIONS] <HOST>
```

| Argument | Description |
| --- | --- |
| `<HOST>` | The host's ID or name. |

### marfa hosts remove

Remove a host: revoke its key and every connector key it minted, and assign its connectors to no host. When the host is the one on this computer, a terminal also offers to remove its program. Requires `connectors.manage`.

```text
marfa hosts remove [OPTIONS] <HOST>
```

| Argument | Description |
| --- | --- |
| `<HOST>` | The host's ID or name. |

| Option | Description |
| --- | --- |
| `--uninstall` | Also remove the host's program, its files and its service from this computer, asking nothing. Refused for a host on another computer. |

## plugins

Plugins: install one, by name or from a file or folder, assign its connector to a host, set its connector's settings and secrets, sign it in to its service, list and remove them, and check or build a plugin's source folder.

### marfa plugins

```text
marfa plugins [OPTIONS] <COMMAND>
```

### marfa plugins install

Install a plugin by name from the latest plugins release, from a bundle file, or from a source folder. By name, it takes a new plugin with a connector to its first run: it asks for the settings the connector requires, takes you through the service's own sign-in where there is one, assigns the connector to your connector host, sets up this computer as one where you have none, waits for the first run and says what arrived. Run it again after it stopped, and it does only what is left. Without a terminal, or with `--json`, it asks nothing: it lists each step that is missing with its command and exits 6. Once a run has succeeded, it only updates the plugin. A plugin that reads a Mac's own apps through the Apple bridge, such as `apple-reminders`, is set up on that Mac, which needs macOS 27 or later: the command uses that Mac's own connector host, installs the bridge and turns it on, takes you through the permissions that only you can give, and has the bridge approve the plugin. Where another computer's host has such a plugin, it changes nothing until a run there has succeeded, and from then on it only updates the plugin, from any computer. A plugin from a release installs only once GitHub's proof holds that the plugins repository's release workflow built the release's `plugins.json` and the plugin's bundle. Requires `schema.write` and write access to each type and each forward and reverse edge name. A bundle with a connector also requires `connectors.manage`, and `--host` names the connector host to assign it to, which is looked up before anything is installed. A newer version may only add to its types and keeps its connector's source; one that changes its connector's code or sign-in also requires a sign-in from the last fifteen minutes, or the private local command (`--socket`).

```text
marfa plugins install [OPTIONS] <NAME_OR_PATH>
```

| Argument | Description |
| --- | --- |
| `<NAME_OR_PATH>` | A plugin's name, or the path of a `.plugin.json` bundle or a source folder. A name is read from the release even beside a folder of that name, so give such a folder as `./tickets`. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version a source folder is built at, such as `1.4.0`. A folder installs at `0.0.0` without it. |
| `--host <HOST>` | The connector host, by ID or name, to assign the plugin's connector to once it is installed. |
| `--no-setup` | Install the plugin and do nothing else: assign no host, ask nothing and run nothing. |

### marfa plugins list

Every installed plugin: its name, version, whether it has a connector, and the host it is assigned to. A host is named by its ID where the credential cannot read hosts, which takes `connectors.manage`. `--json` carries each plugin in full.

```text
marfa plugins list [OPTIONS]
```

### marfa plugins get

One installed plugin, with the types it installed.

```text
marfa plugins get [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

### marfa plugins remove

Remove a plugin's install record. Its types, edge types and items stay, and keep saying which plugin they came from. A connector stops: its key is revoked and its registration goes, and its source keeps its state, agreements and purged links, which `marfa connectors kept clear` deletes. Needs `schema.write`, and `connectors.manage` for a plugin with a connector.

```text
marfa plugins remove [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

### marfa plugins assign

Assign a plugin's connector to a connector host, or to none. Moving it revokes the key its former host minted for it. Requires `connectors.manage`.

```text
marfa plugins assign [OPTIONS] <--host <HOST>|--none> <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

| Option | Description |
| --- | --- |
| `--host <HOST>` | The connector host, by ID or name, to run the connector. |
| `--none` | Assign the connector to no host. |

### marfa plugins settings

A plugin connector's settings, each with its value or default, or set some with `--set` and clear some with `--clear`, in one request. A secret is listed as set or not, never shown, and set with `marfa plugins secret`. Requires `connectors.manage`.

```text
marfa plugins settings [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

| Option | Description |
| --- | --- |
| `--set <NAME=VALUE>` | A setting to set, as `name=value`; repeat it for more. The value is sent as the setting's kind: a number, `true` or `false`, or text. |
| `--clear <NAME>` | A setting whose value to remove, so it takes its default if it has one; a secret too. Repeat it for more. |

### marfa plugins secret

Set a secret setting of a plugin's connector from standard input, or from a prompt that does not echo at a terminal, where a setting that holds many lines ends at an empty one, or clear it with `--clear`. The value is never an argument and never printed. Requires `connectors.manage`.

```text
marfa plugins secret [OPTIONS] <NAME> <SETTING>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |
| `<SETTING>` | The secret setting's name. |

| Option | Description |
| --- | --- |
| `--clear` | Remove the value set, reading nothing. |

### marfa plugins pause

Pause a plugin's connector: it stops itself and its host does not start it, and a run asked for is dropped. Marfa still takes its writes, so a run under way finishes. Requires `connectors.manage`.

```text
marfa plugins pause [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

### marfa plugins resume

Resume a plugin's paused connector. Requires `connectors.manage`.

```text
marfa plugins resume [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

### marfa plugins interval

Set how often a plugin's connector runs, in minutes, or return it to the interval the plugin declares with `--default`. The server takes a whole number from 5 to 1440. Requires `connectors.manage`.

```text
marfa plugins interval [OPTIONS] <NAME> [MINUTES]
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |
| `[MINUTES]` | How many minutes the connector's host waits between runs. |

| Option | Description |
| --- | --- |
| `--default` | Return to the interval the plugin declares. |

### marfa plugins run

Ask a plugin's connector to run now. It reads the request and runs, and the run it reports naming that request clears it. A paused connector is refused. Requires `connectors.manage`.

```text
marfa plugins run [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

### marfa plugins status

What the owner wants of a plugin's connector: its host and registration, whether it is paused, a run asked for, its mapping's version, and the rewrites and previews waiting on it. Works with `connectors.manage` or the connector's own key.

```text
marfa plugins status [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

### marfa plugins mapping

A plugin connector's mapping: for each kind it brings, whether it comes in, the type and tier it lands as, its status words and its fields, and, where the plugin declares them, where its tags land and whether its favorites carry.

```text
marfa plugins mapping [OPTIONS] <COMMAND>
```

### marfa plugins mapping show

Show the mapping. A kind no mapping was saved for shows its default, at version 0. Works with `connectors.manage` or the connector's own key.

```text
marfa plugins mapping show [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

### marfa plugins mapping set

Replace the mapping with the `kinds` a JSON or YAML file holds, such as one `marfa plugins mapping show` printed and you edited. Sends the file's `version`, or the version read now if it names none, so a mapping saved since is refused rather than overwritten. A kind or member left out takes its default. On a two-way kind, `owner_items: true` lets the connector's key read, write and delete your own items of the target type, existing ones included, as it does its own there, so edits and deletions made at the service reach them; items another connector holds stay closed. Needs `connectors.manage`.

```text
marfa plugins mapping set [OPTIONS] <NAME> <FILE>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |
| `<FILE>` | The file, JSON or YAML. |

### marfa plugins mapping rewrite

Count the connector's items that a rewrite moves onto each kind's target type, from the kind's own type and from each type the kind was mapped onto before, and ask the connector to move them to the mapping on its next run, as a numbered request it clears when done. Until it does, the connector's key reaches its own items on those former types to move them. Marfa changes no item itself. Needs `connectors.manage`.

```text
marfa plugins mapping rewrite [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

| Option | Description |
| --- | --- |
| `--dry-run` | Only count the items. |
| `--kind <KIND>` | A kind to rewrite; repeat for more. Without it, every kind that comes in. |

### marfa plugins mapping preview

Ask the connector to render how one kind would land, on one of its items, and print the preview. The connector answers on its next look; a preview is kept for 10 minutes. With `--wait`, stay until the connector answers or the preview expires. Needs `connectors.manage`.

```text
marfa plugins mapping preview [OPTIONS] --kind <KIND> <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

| Option | Description |
| --- | --- |
| `--kind <KIND>` | The kind to preview. |
| `--item <ID>` | The ID of an item the connector brought to render it from. Without it, the connector chooses a recent one. |
| `--file <DRAFT>` | A JSON or YAML file holding a draft of the kind's mapping to render with, checked as a save checks it. Without it, the mapping in force. |
| `--wait` | Stay until the connector answers, printing the fields it rendered, or until the preview fails or expires. |

### marfa plugins sign-in

Start a plugin connector's sign-in to its provider and print the address to open in a browser, where the owner signs in; nothing is opened for you. With `--wait`, stay until the browser finishes this sign-in, printing a second line, or it fails, expires or a later start replaces it. Requires `connectors.manage`, and the connector's client ID and client secret set.

```text
marfa plugins sign-in [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The plugin's name. |

| Option | Description |
| --- | --- |
| `--return-to <PATH>` | A path on the server, or an address on its sign-in address, to send the browser to once the sign-in finishes. |
| `--wait` | Stay until the browser finishes this sign-in, and exit 0 once the token is set. Exits 1 if it fails, expires or a later start replaces it. |

### marfa plugins check

Judge a plugin's source folder as installing it would, with no server: `common.*` types are taken, and the roots kept for Marfa, apps and the owner are refused.

```text
marfa plugins check [OPTIONS] <FOLDER>
```

| Argument | Description |
| --- | --- |
| `<FOLDER>` | The source folder, holding `plugin.json`, `types/` and `edge-types/`. |

### marfa plugins bundle

Build a source folder into the bundle that installs it, `<name>.plugin.json`, in the output folder.

```text
marfa plugins bundle [OPTIONS] <FOLDER>
```

| Argument | Description |
| --- | --- |
| `<FOLDER>` | The source folder. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version to stamp, such as `1.4.0`. Default: `0.0.0`. |
| `--output <OUTPUT>` | The folder to write the bundle in. Default: `.`. |

### marfa plugins index

Write `plugins.json`, the index a release lists, from the bundles in a folder.

```text
marfa plugins index [OPTIONS] <FOLDER>
```

| Argument | Description |
| --- | --- |
| `<FOLDER>` | The folder of `*.plugin.json` bundles; the index is written beside them. |

## types

The types an instance holds, and the shipped ones it has outgrown.

### marfa types

```text
marfa types [OPTIONS] <COMMAND>
```

### marfa types list

Every type the instance holds.

```text
marfa types list [OPTIONS]
```

### marfa types get

One type by id, with its schema, its guidance and the guidance of the types above it.

```text
marfa types get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The type id, such as `core.note` or `user.recipe`. |

### marfa types scaffold

Print a starting definition for an item type.

Use a `common.*` definition in a plugin. Register other definitions with `types register`. An app can also declare an `app.*` definition with `device types declare`.

Needs no server, working copy or key, sends nothing, and takes none of `--url`, `--key` and `--socket`. An id, field or parent the registry would refuse for its form is refused here with the reason. What only a server knows is left to it: whether a parent exists, and whether a key may register the type.

A field is `NAME:TYPE`, given once for each field, in the order it is printed. An `enum` field takes its allowed values after a second colon, as `effort:enum:easy,hard`, an `array` field the type of its elements, as `tags:array:string`, and a `status` field its words, each with its group, as `stage:status:open=not_started,closed=completed`. The groups are `not_started`, `in_progress`, `completed` and `canceled`. A type that inherits a status field may give it without words, or with only the words it adds.

```text
marfa types scaffold [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The type id, such as `user.recipe` or `app.notes.entry`. |

| Option | Description |
| --- | --- |
| `--field <SPEC>` | A field of the type, as `NAME:TYPE`, `NAME:enum:VALUE,VALUE`, `NAME:array:TYPE` or `NAME:status:WORD=GROUP,WORD=GROUP`. Repeatable. |
| `--required <NAME>` | A field an item of the type must have. Repeatable; each names a field given with `--field`. |
| `--parent <ID>` | The id of the type this one inherits from. A parent Marfa ships is checked against its fields; any other is taken as named. |
| `--description <TEXT>` | What the type is for. |

### marfa types check

Check a folder of type definitions the way a server checks each at registration, with no server.

Reads each `*.json` file directly in the folder (not its subfolders, and not a file whose name starts with a dot) as an item type definition, in the body `types register --file` sends. The file is named `ID.json`, after the type's `id`. The entry named exactly `ID.md` beside it (a link is followed, and `ID.MD` is not it) is read as the type's `guidance`, as `register --file` reads it: a regular file, UTF-8 with no byte-order mark, trailing whitespace removed, and no `guidance` also in the definition. An `ID.md` that cannot be read, or is a folder or a link to nothing, is refused first, whether or not the definition names `guidance`. A `.md` file named for a type with no `ID.json` beside it is refused. Other files are ignored. An edge type is not checked.

Needs no server, key or keychain, sends nothing, and takes none of `--url`, `--key`, `--profile` and `--socket`. Each type is judged with the registration rules that need no instance, against the types Marfa ships and the types of the folder that passed before it: a type goes after the folder types it names, as its `parent` or in a table column's `type_constraints`, except a type that names itself and the types in a loop. A file refused for any reason supplies no type to the others. Types that name one another in a loop cannot be registered in any order, so each is judged with the others absent, which is the answer a server gives whichever it is given first. Every problem is reported, each with its file, its path in the definition, and the code and message a server gives for that file; a type whose parent or other named type is absent also says why, beside the server's answer. The command reports its own codes, `file_name_mismatch`, `file_unreadable`, `guidance_file_unreadable`, `guidance_named_twice` and `guidance_file_without_definition`, first. What only an instance knows is left to it: whether the type already exists, what a key may register, and the body size an instance allows. Exits 1 when any file is refused or none is found, and 2 when the path is not a folder.

```text
marfa types check [OPTIONS] <FOLDER>
```

| Argument | Description |
| --- | --- |
| `<FOLDER>` | The folder that holds the type definitions, one `ID.json` for each type. |

### marfa types register

Register a type from its definition. Needs `metadata.types:write` and write on the type in the key's type map, and `schema.write` for a type that carries guidance.

Given `--file PATH.json`, the entry named exactly `PATH.md` beside it (a link is followed, and `PATH.MD` is not it) is sent as the type's `guidance`, with its trailing whitespace removed. A `PATH.md` that is not UTF-8, starts with a byte-order mark, or is a folder or a link to nothing is refused first. Then a definition that also names `guidance` is refused, even if `PATH.md` is empty. A `PATH.md` with only white space and a definition with no `guidance` mean no guidance. `--body` and `--file -` read no Markdown file.

```text
marfa types register [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |

### marfa types normalize

Normalize a definition and compare it with the registered type. Any authenticated key can use this command. A `PATH.md` beside `--file PATH.json` is read as guidance, as `register` reads it.

```text
marfa types normalize [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |

### marfa types replace

Replace a registered type's definition. Needs write on the type in the key's type map and `schema.write` or `metadata.types:write`. A `PATH.md` beside `--file PATH.json` is read as guidance, as `register` reads it.

A replacement without guidance removes the type's guidance, and adding, changing or removing guidance needs `schema.write`. A replacement that leaves it as it is needs nothing more.

A replacement names the `revision` of the type it replaces, and is refused if the type has changed since. It is the one `--revision` gives, or else the one in the definition, as `types get --json` prints it, or else the one the command reads just before it writes.

`metadata.types:write` alone covers adding optional fields that no stored item holds a value under, adding a table or an optional column, and naming an order for a table without one. It also covers changes to the type's label, plural, description, display hints and version, to field, table and column labels and descriptions, and to status word descriptions. Removing a field, table or column needs `schema.write`.

```text
marfa types replace [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The type id. |

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |
| `--revision <REVISION>` | The `revision` of the type you read. |

### marfa types set-icon

Set the icon the owner wants for a type, one Marfa ships included. Reads of the type then answer it in place of the author's icon, and a subtype with no icon of its own inherits it. Needs `schema.write` and write on the type in the key's type map, as replacing the type does. The owner's own sign-in and a local command can always set it.

The icon is an Iconify icon ID, `<set>:<name>`, from a set and version Marfa pins: `lucide`, such as `lucide:calendar-days`, or `simple-icons` for brand marks, such as `simple-icons:github`. Marfa refuses any other value, a bare name included.

```text
marfa types set-icon [OPTIONS] <ID> <ICON>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The type id. |
| `<ICON>` | The icon ID, such as `lucide:book-open`. |

### marfa types clear-icon

Remove the icon the owner set for a type, so the author's shows again. Needs the same access as `set-icon`.

```text
marfa types clear-icon [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The type id. |

### marfa types delete

Remove a registered type. Needs `schema.write` and write on the type in the key's type map. Refused while items of the type exist or a folder, view or webhook names it. `marfa types move` moves the items and changes those settings.

```text
marfa types delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The type id. |

| Option | Description |
| --- | --- |
| `--force` | Remove it even where items of the type exist or a setting names it, leaving both as they are. |
| `--revision <REVISION>` | The `revision` of the type you read. The type is not removed if it has changed since. Without this option, the command reads the `revision` just before it removes the type. |

### marfa types move

Move every item of a type, in any state, to another type. Needs write on both types in the key's type map.

It moves only the items the key can see. Once no item of the type remains, the folders, views and webhooks that name it are changed to name the new one. An item the new type refuses stays where it is, and the command names it. The command waits for the move to finish, and exits with an error, saying why, when it leaves the settings unchanged: an item it couldn't move, one written while it ran, one the key can't see, or a setting it can't change. Run it again once those are dealt with.

To move only what you have seen, run it with `--dry-run`, then again with the `--confirm` value the dry run printed.

```text
marfa types move [OPTIONS] <FROM> <TO>
```

| Argument | Description |
| --- | --- |
| `<FROM>` | The type the items are in now. |
| `<TO>` | The type to move them to. |

| Option | Description |
| --- | --- |
| `--dry-run` | Show what would move and change, and change nothing. |
| `--properties <JSON>` | Properties to merge into every item as it moves, as a JSON object, such as a field the new type requires. |
| `--confirm <CONFIRM>` | The value a dry run printed. Nothing moves if the items or settings that name the type have changed since, and only the settings the dry run showed are changed; any other is listed and left. A shown setting the move can't change by then is also left, with the reason; the others are changed, and the command exits with an error. |

## search

Full-text search on the server, best match first unless a sort is given.

### marfa search

```text
marfa search [OPTIONS] <QUERY>
```

| Argument | Description |
| --- | --- |
| `<QUERY>` | What to look for. |

| Option | Description |
| --- | --- |
| `--type <TYPE>` | A type identifier, with its subtypes; repeat it for more, up to ten. |
| `--state <STATE>` | A state to answer; repeat it for more. `any` is every state, and is given alone. Unset answers the active state; the bin is never searched. One of `active`, `archived`, `trashed`, `revoked`, `any`. |
| `--source <SOURCE>` | The source the items were written under. |
| `--tier <TIER>` | One tier, or `all`. One of `library`, `feed`, `all`. |
| `--tag <TAG>` | Hits must carry every tag given. |
| `--filter <FILTER>` | A property filter in the server's filter grammar. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. With `--cursor`, name the zone the first page was read in if this computer's zone has changed since. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--updated-after <TIME>` | Inclusive lower bound on the modification time, RFC 3339. |
| `--updated-before <TIME>` | Exclusive upper bound on the modification time, RFC 3339. |
| `--sort <FIELD>` | What to order by: `relevance` (the default), `created-at`, `updated-at`, `occurred-at`, `last-activity-at` or `properties.<field>`. |
| `--direction <DIRECTION>` | `asc` or `desc`; the server's default is best match or newest first. One of `asc`, `desc`. |
| `--include <NAME>` | `display` adds each item's name and preview; `hidden` also returns `system.*` and `app.*` items, which are left out by default. Repeatable. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

## tags

Every distinct tag in use on the instance. An item's own tags are under `items tags`.

### marfa tags

```text
marfa tags [OPTIONS]
```

## extensions

An item's extension namespaces.

### marfa extensions

```text
marfa extensions [OPTIONS] <COMMAND>
```

### marfa extensions list

The extension namespaces an item carries.

```text
marfa extensions list [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

### marfa extensions get

One namespace's contents.

```text
marfa extensions get [OPTIONS] <ID> <NAMESPACE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<NAMESPACE>` | The namespace, such as `app.cursor`. |

### marfa extensions write

Write one namespace whole.

```text
marfa extensions write [OPTIONS] <ID> <NAMESPACE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<NAMESPACE>` | The namespace, such as `app.cursor`. |

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |
| `--read-revision <REVISION>` | The namespace's `revision` as `extensions get` printed it. If the namespace changed since, Marfa refuses the change. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa extensions delete

Remove one namespace.

```text
marfa extensions delete [OPTIONS] <ID> <NAMESPACE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<NAMESPACE>` | The namespace, such as `app.cursor`. |

| Option | Description |
| --- | --- |
| `--read-revision <REVISION>` | The namespace's `revision` as `extensions get` printed it. If the namespace changed since, Marfa refuses the change. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

## tables

The tables an item's type declares.

### marfa tables

```text
marfa tables [OPTIONS] <COMMAND>
```

### marfa tables list

The tables an item's type declares, with how many rows the item holds in each and when one last changed.

```text
marfa tables list [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

## rows

The rows of an item's tables, what a table adds up to, and the batches that changed it.

### marfa rows

```text
marfa rows [OPTIONS] <COMMAND>
```

### marfa rows list

One page of a table's rows, in the table's own order unless a sort is given, and by id for a table that names none. Pass the answer's `next_cursor` as `--cursor` for the next page.

```text
marfa rows list [OPTIONS] <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--filter <FILTER>` | Only the rows this expression matches, in the server's filter grammar, where `values.<column>` names a column, and `id` and `updated_at` are the row's own. |
| `--sort <FIELD>` | What to order by: `id`, `updated_at` or `values.<column>`. The default is the table's own order, or `id` for a table that names none. |
| `--direction <DIRECTION>` | `asc` or `desc`; the server's default is `asc`. One of `asc`, `desc`. |
| `--columns <COLUMNS>` | Only these columns of each row, as a comma-separated list such as `amount,memo`. A row's `id`, `updated_at` and `version` always come back, and `--filter` and `--sort` may still name any column. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa rows get

One row of a table.

```text
marfa rows get [OPTIONS] <ID> <TABLE> <ROW>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |
| `<ROW>` | The row id. |

| Option | Description |
| --- | --- |
| `--columns <COLUMNS>` | Only these columns, as a comma-separated list such as `amount,memo`. The row's `id`, `updated_at` and `version` always come back. |

### marfa rows write

Apply a batch of `put`, `patch` and `delete` operations to a table, all of them or none. The batch is a JSON object holding `operations`, up to 1000, applied in order. A `delete` may name the `version` of the row that was read, and the batch is refused if the row has changed since.

```text
marfa rows write [OPTIONS] <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa rows put

Write one whole row: create it, or replace the row `--id` names.

```text
marfa rows put [OPTIONS] --values <JSON> <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--id <ID>` | The row id to write; the server makes one when it is left out. |
| `--values <JSON>` | The row's values as a JSON object, keyed by column. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa rows patch

Set the columns named on one row, leaving the others as they are. A `null` value clears a column.

```text
marfa rows patch [OPTIONS] --values <JSON> <ID> <TABLE> <ROW>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |
| `<ROW>` | The row id. |

| Option | Description |
| --- | --- |
| `--values <JSON>` | The values to set as a JSON object, keyed by column. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa rows delete

Delete one or more rows, all of them or none. A row that is not there is answered `absent`.

```text
marfa rows delete [OPTIONS] <ID> <TABLE> <ROWS>...
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |
| `<ROWS>...` | One or more row ids. |

| Option | Description |
| --- | --- |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa rows totals

How many rows a filter selects, and the total of each column that names `adds_up`.

```text
marfa rows totals [OPTIONS] <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--filter <FILTER>` | Only the rows this expression matches, in the server's filter grammar, where `values.<column>` names a column. Unset totals every row. |

### marfa rows groups

The totals `rows totals` answers, and the same totals for each group of rows that share a column's value, or the start of a date's day, week, month or year. A second `--group` groups the rows of each group of the first.

```text
marfa rows groups [OPTIONS] --group <FIELD> <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--group <FIELD>` | A column to group by, as `values.<column>`, or `values.<column>:<bucket>` to group a date or datetime column by `day`, `week`, `month` or `year`. Weeks start on Monday. Give it once or twice. |
| `--filter <FILTER>` | Only the rows this expression matches, in the server's filter grammar, where `values.<column>` names a column. |
| `--time-zone <ZONE>` | The IANA time zone in which a datetime falls on a date, such as `Europe/Paris`. This computer's own zone if not given, not UTC, so a script that needs the same groups everywhere names one, such as `--time-zone UTC`. |

### marfa rows batches

One page of the batches a table's change log holds, newest first, with how many rows each changed and the batch it undid. Pass the answer's `next_cursor` as `--cursor` for the next page.

```text
marfa rows batches [OPTIONS] <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa rows undo

Put back every row a batch changed as it was before the batch, all of them or none, as a new batch. Undo an undo to redo it.

```text
marfa rows undo [OPTIONS] <ID> <TABLE> <BATCH>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |
| `<BATCH>` | The batch id, as a write or `rows batches` answers it. |

| Option | Description |
| --- | --- |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa rows import

Read a CSV, TSV, JSON, JSON Lines or Excel file and write its rows into a table, or into a new table that `--new-table` makes. Shows what would change first and asks before it saves, or saves at once with `--yes`. With `--json`, or without a terminal, and without `--yes`, nothing is saved.

```text
marfa rows import [OPTIONS] <ITEM> [TABLE] [FILE]...
```

| Argument | Description |
| --- | --- |
| `<ITEM> [TABLE] [FILE]...` | The item id, the table name and the file, in that order. With `--new-table`, only the file. |

| Option | Description |
| --- | --- |
| `--new-table <TITLE>` | Make a new table with this title, holding a column for each column of the file, and put the file's rows in it. |
| `--kind <HEADER=KIND>` | The kind of a column of a new table, named by its header in the file, as `HEADER=KIND`: `string`, `number`, `integer`, `boolean`, `url`, `email`, `date` or `datetime`. Left out, a kind is chosen from the values, and a column whose values fit no other kind is `string`. Repeat it for more. |
| `--format <FORMAT>` | The file's format. Left out, the file's extension names it. One of `csv`, `tsv`, `json`, `jsonl`, `xlsx`. |
| `--sheet <NAME>` | The sheet of a workbook to read, by name. A workbook with several sheets needs one. |
| `--encoding <NAME>` | The text encoding of a CSV, TSV, JSON or JSON Lines file, such as `windows-1252`. Left out, the file is read as UTF-8. |
| `--map <HEADER=NAME>` | Send a header of the file to the column or field it names, as `HEADER=NAME`. Repeat it for more. |
| `--skip <HEADER>` | Leave a column of the file out. Repeat it for more. |
| `--match-key <HEADER>` | The file's column whose values find each record again: a column of the table for rows, and the identifier at the source for items. With `--new-table`, it checks that no two rows of the file share a key, and it lets a run that stopped be run again against the new table, which finds the saved rows by the key. |
| `--match-id <HEADER>` | The file's column that holds the ids of the rows or items to change. |
| `--date-format <HEADER=LAYOUT>` | How a column writes its dates and times, as `HEADER=LAYOUT`, such as `Date=DD/MM/YYYY`. A layout is made of `YYYY`, `MM`, `DD`, `HH`, `mm` and `ss`; any other character stands for itself. Repeat it for more columns. |
| `--time-zone <NAME>` | The time zone a date and time without one is read in, as an IANA name such as `Europe/London`. |
| `--blanks <BLANKS>` | What a blank cell does to a record that already holds a value: `skip` leaves the value as it is, and `clear` clears it. A blank `occurred_at` cell of an item leaves its time as it is in both. One of `skip`, `clear`. Default: `skip`. |
| `--preview` | Show what the import would do and save nothing. It exits with status 1 when any record is refused, as a save does. |
| `--yes` | Save without asking, after showing what will change. Without it, a terminal is asked; with `--json`, or with no terminal, nothing is saved. |

### marfa rows export

Write a table's rows to a file, as CSV, TSV, JSON or JSON Lines, which `rows import` reads back as it is.

```text
marfa rows export [OPTIONS] <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--format <FORMAT>` | The file's format: `csv`, `tsv`, `json` or `jsonl`. Left out, the extension of `--output` names it, and a CSV file is written otherwise. One of `csv`, `tsv`, `json`, `jsonl`. |
| `--output <PATH>` | Write the file here, which takes the place of a file already there only once the whole file has arrived. Left out, the file goes to standard output and the report to standard error. |
| `--guard-formulas` | Put an apostrophe before each text cell a spreadsheet would read as a formula (one that starts with `=`, `+`, `-`, `@`, a tab or a carriage return), in a CSV or TSV file. An import of the file keeps the apostrophe. |

## blobs

Bytes stored by content hash, and the stores that hold them.

### marfa blobs

```text
marfa blobs [OPTIONS] <COMMAND>
```

### marfa blobs upload

Store a file's bytes by content hash. For a web address, the server fetches the file itself, from a public host, and follows up to five redirects.

```text
marfa blobs upload [OPTIONS] <FILE|URL>
```

| Argument | Description |
| --- | --- |
| `<FILE\|URL>` | The file, or its `http://` or `https://` address. Put `./` before the name of a file that starts that way. |

| Option | Description |
| --- | --- |
| `--mime-type <TYPE>` | The file's MIME type. Guessed from the extension when omitted. Refused with a web address, whose host says what the file is. |

### marfa blobs download

Fetch a blob's bytes.

```text
marfa blobs download [OPTIONS] <HASH>
```

| Argument | Description |
| --- | --- |
| `<HASH>` | The blob hash, `sha256:<hex>`. |

| Option | Description |
| --- | --- |
| `--output <PATH>` | Where to write the bytes. Omitted, they go to stdout. |

### marfa blobs url

A time-limited link that fetches a blob without the API in between.

```text
marfa blobs url [OPTIONS] <HASH>
```

| Argument | Description |
| --- | --- |
| `<HASH>` | The blob hash, `sha256:<hex>`. |

| Option | Description |
| --- | --- |
| `--ttl-seconds <SECONDS>` | How long the link lives, in seconds. |

### marfa blobs stores

Every store the instance has attached, and the copies a blob keeps at the least. Requires `instance.read`.

```text
marfa blobs stores [OPTIONS]
```

### marfa blobs copies

The copies of one blob: the stores recorded as holding its bytes, and when each copy was last found intact.

```text
marfa blobs copies [OPTIONS] <HASH>
```

| Argument | Description |
| --- | --- |
| `<HASH>` | The blob hash, `sha256:<hex>`. |

### marfa blobs delete-copy

Delete one store's copy of a blob, where enough live copies remain. Requires `blobs.manage`.

```text
marfa blobs delete-copy [OPTIONS] --store <STORE> <HASH>
```

| Argument | Description |
| --- | --- |
| `<HASH>` | The blob hash, `sha256:<hex>`. |

| Option | Description |
| --- | --- |
| `--store <STORE>` | The store whose copy goes, as `blobs stores` names it. |

### marfa blobs orphans

The blobs the last orphan sweep found nothing referencing, with how many there are, their size in bytes and when the sweep last ran, for the whole list. Requires `instance.read`.

```text
marfa blobs orphans [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

## keys

Keys: the credentials that reach the API.

### marfa keys

```text
marfa keys [OPTIONS] <COMMAND>
```

### marfa keys create

Mint a key. Needs `keys.mint` or local authority.

The key holds exactly what the flags name. A permission, a map entry or a claim each names a part of what it holds, and a part left unnamed is held as nothing. `--all-access` names every permission, every map at its widest and every app's own data. With none named, a key sent to a server takes the caller's whole set, and through `--socket` the command is refused, since the socket's authority has no limit to take.

A key made through a sign-in or a key that holds `keys.manage`, as `marfa login`'s does, is the owner's: it carries no app, so it keeps working when the app sign-in that made it is disconnected or narrowed. Another app's data is the exception: a key made through an app reaches it only while that app still has the access. An app's access token passed with `--key` or `MARFA_API_KEY` makes an app's key. With `keys.manage`, `--claim` can name any source but one starting `oauth:`, `restored:`, `connector-host:` or `import:`, which the server keeps for itself.

```text
marfa keys create [OPTIONS] --label <LABEL> --source <SOURCE>
```

| Option | Description |
| --- | --- |
| `--label <LABEL>` | What the key is for. |
| `--source <SOURCE>` | The key's own source, which an item written under the key is keyed by and stamped with unless the write names one the key claims. |
| `--permission <PERMISSION>` | A permission, repeatable. One of `schema.write`, `keys.mint`, `items.purge`, `webhooks.manage`, `config.manage`, `audit.read`, `grants.manage`, `instance.read`, `instance.maintain`, `connectors.manage`, `blobs.manage`, `backups.manage`, `sign_ins.manage`, `keys.manage`. |
| `--type-permission <PATTERN=LEVEL>` | A type pattern and its level, `core.note=write`, repeatable. |
| `--extension-permission <NAMESPACE=LEVEL>` | An extension namespace and its level, `app.cursor=write`, repeatable. |
| `--edge-permission <TYPE=LEVEL>` | An edge type and its level, `references=write`, repeatable. |
| `--metadata-permission <NAME=LEVEL>` | A kind of registration and its level, `types=write` or `edge_types=write`, repeatable. |
| `--profile-permission <FIELD=LEVEL>` | A profile field and its level, `name=write`, repeatable. Only `username=write` lets the key change the username; `*=write` does not. |
| `--enforcement-override <JSON>` | The enforcement override, as the JSON object the operation takes. |
| `--claim <SOURCE>` | A source a write under the key may name, so its items are keyed by it. Repeatable. |
| `--no-claims` | Claim no source besides the key's own, asked for out loud. On a mint naming no permission or map, naming the claims is naming what the key holds: it holds no map and no permission either. |
| `--default-tier <DEFAULT_TIER>` | The tier a write under the key lands at when it names none. One of `library`, `feed`. |
| `--expires-in <DURATION>` | Stop the key working this long from now: a whole number and a unit, `s`, `m`, `h`, `d` or `w`, such as `90m` or `7d`. Measured on this machine's clock. |
| `--expires-at <TIME>` | Stop the key working at this time, as an RFC 3339 time such as `2030-01-31T12:00:00Z`. |
| `--no-permissions` | A key that holds nothing at all, asked for out loud. |
| `--all-access` | A key that holds every permission, `*=write` in each of the five maps and `app.*=write` in the type map for every app's own data, asked for out loud. Made through a sign-in, it reaches other apps' data only while that sign-in does. |

### marfa keys list

List key metadata. Needs `keys.manage`, `keys.mint` (the keys within the caller's reach) or local authority.

```text
marfa keys list [OPTIONS]
```

### marfa keys current

The key this call bears, without plaintext: what it holds and what it claims. Any key may read itself.

```text
marfa keys current [OPTIONS]
```

### marfa keys update

Change a key's label, tier, expiry or permission maps. Needs `keys.manage`, `keys.mint` (a key within the caller's reach) or local authority.

`keys.mint` widens a key within what the caller holds and no later than the caller's own expiry. `keys.manage` without `keys.mint` only narrows what a key reaches. `keys.manage` also moves any key's expiry later, or clears it with `--no-expiry`, but never past the caller's own expiry; the key keeps its secret. A key an app made only narrows what it reaches, whoever changes it.

```text
marfa keys update [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The key id. |

| Option | Description |
| --- | --- |
| `--label <LABEL>` | What the key is for. |
| `--permission <PERMISSION>` | A permission, repeatable. One of `schema.write`, `keys.mint`, `items.purge`, `webhooks.manage`, `config.manage`, `audit.read`, `grants.manage`, `instance.read`, `instance.maintain`, `connectors.manage`, `blobs.manage`, `backups.manage`, `sign_ins.manage`, `keys.manage`. |
| `--type-permission <PATTERN=LEVEL>` | A type pattern and its level, `core.note=write`, repeatable. |
| `--extension-permission <NAMESPACE=LEVEL>` | An extension namespace and its level, `app.cursor=write`, repeatable. |
| `--edge-permission <TYPE=LEVEL>` | An edge type and its level, `references=write`, repeatable. |
| `--metadata-permission <NAME=LEVEL>` | A kind of registration and its level, `types=write` or `edge_types=write`, repeatable. |
| `--profile-permission <FIELD=LEVEL>` | A profile field and its level, `name=write`, repeatable. Only `username=write` lets the key change the username; `*=write` does not. |
| `--enforcement-override <JSON>` | The enforcement override, as the JSON object the operation takes. |
| `--no-type-permissions` | Empty the type permission map on this update. |
| `--no-extension-permissions` | Empty the extension permission map on this update. |
| `--no-edge-permissions` | Empty the edge permission map on this update. |
| `--no-metadata-permissions` | Empty the metadata permission map on this update. |
| `--no-profile-permissions` | Empty the profile permission map on this update. |
| `--claim <SOURCE>` | A source a write under the key may name, so its items are keyed by it. Repeatable. |
| `--no-claims` | Claim no source besides the key's own, asked for out loud. On a mint naming no permission or map, naming the claims is naming what the key holds: it holds no map and no permission either. |
| `--default-tier <DEFAULT_TIER>` | The tier a write under the key lands at when it names none. One of `library`, `feed`. |
| `--expires-in <DURATION>` | Stop the key working this long from now: a whole number and a unit, `s`, `m`, `h`, `d` or `w`, such as `90m` or `7d`. Measured on this machine's clock. |
| `--expires-at <TIME>` | Stop the key working at this time, as an RFC 3339 time such as `2030-01-31T12:00:00Z`. |
| `--no-expiry` | Clear the key's expiry, so it never expires. |
| `--no-permissions` | Take every permission and every map from the key, so a key minted too wide is narrowed in place. |

### marfa keys revoke

Revoke a key; the next request bearing it is refused. Needs `keys.manage`, `keys.mint` (a key within the caller's reach) or local authority.

```text
marfa keys revoke [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The key id. |

### marfa keys keep

Keep a key for this server in the operating system's keychain, and make this server the one a bare command talks to. The key is read from MARFA_API_KEY or from stdin, or from `--key`, which other users of the machine can read in the process list; never from a file. Where `folders autostart on` installed folder syncing, it starts again.

```text
marfa keys keep [OPTIONS]
```

### marfa keys forget

Forget the key kept for this server.

```text
marfa keys forget [OPTIONS]
```

## sources

Sources: the codes items carry to say what wrote them, and the name and mark each is shown by.

### marfa sources

```text
marfa sources [OPTIONS] <COMMAND>
```

### marfa sources list

List the sources you can see, each with the name and mark it's shown by: your own, those you claim, and those of items you can read. With keys.manage, every source in use or named.

```text
marfa sources list [OPTIONS]
```

### marfa sources get

Show a source's name, where the name comes from, and its mark.

```text
marfa sources get [OPTIONS] <SOURCE>
```

| Argument | Description |
| --- | --- |
| `<SOURCE>` | The source code, as items carry it in `source`. |

### marfa sources update

Change the name or mark a source is shown by. A key can change its own source and the sources it claims; any other needs keys.manage.

The mark is an Iconify icon ID from the sets a type's icon uses: `lucide`, such as `lucide:book-open`, or `simple-icons` for brand marks, such as `simple-icons:github`.

```text
marfa sources update [OPTIONS] <SOURCE>
```

| Argument | Description |
| --- | --- |
| `<SOURCE>` | The source code, as items carry it in `source`. |

| Option | Description |
| --- | --- |
| `--name <NAME>` | The name to show, such as `GitHub`. |
| `--mark <MARK>` | The icon ID to show, such as `simple-icons:github`. |

### marfa sources clear

Clear a source's name or mark, so the name falls back to the app's sign-in name, the key's label or the code. Needs the same access as `update`.

```text
marfa sources clear [OPTIONS] <SOURCE>
```

| Argument | Description |
| --- | --- |
| `<SOURCE>` | The source code, as items carry it in `source`. |

| Option | Description |
| --- | --- |
| `--name` | Clear the name. |
| `--mark` | Clear the mark. |

## config

The instance configuration.

### marfa config

```text
marfa config [OPTIONS] <COMMAND>
```

### marfa config get

The instance configuration: the name, enforcement levers and live settings. Needs `config.manage`.

```text
marfa config get [OPTIONS]
```

### marfa config replace

Replace the instance configuration whole. A body that carries the `enforcement_revision` from `config get` is refused if it would change `enforcement` and `enforcement` has changed since. Needs `config.manage`.

```text
marfa config replace [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |
| `--confirm-address-change` | Confirm a change to the sign-in address, which signs out every browser and app, and leaves passkeys made for the old address unusable until it moves back. It needs a sign-in from the last fifteen minutes, or the private local command (`--socket`). Without this the server answers what the change would do and writes nothing. |
| `--skip-sign-in-address-check` | Move the sign-in address without first checking that it answers as this instance, for a host that answers only after the move. Only the private local command (`--socket`) may skip the check. |

### marfa config update

Change only the settings the body names; `null` removes one. With `enforcement`, send the `enforcement_revision` from `config get`, so a change made since is refused rather than undone. Needs `config.manage`.

```text
marfa config update [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |
| `--confirm-address-change` | Confirm a change to the sign-in address, which signs out every browser and app, and leaves passkeys made for the old address unusable until it moves back. It needs a sign-in from the last fifteen minutes, or the private local command (`--socket`). Without this the server answers what the change would do and writes nothing. |
| `--skip-sign-in-address-check` | Move the sign-in address without first checking that it answers as this instance, for a host that answers only after the move. Only the private local command (`--socket`) may skip the check. |

### marfa config set

Change one setting by name. The value is sent as the setting's own kind: a number, `true` or `false`, a comma-separated list or text. A secret setting never takes its value as an argument: it is read from standard input, or asked for with no echo at a terminal. After `backup_path`, it says whether macOS refuses the server the folder or may be asking about it, and at a terminal it waits up to two minutes for the folder to open. Needs `config.manage`.

```text
marfa config set [OPTIONS] <NAME> [VALUE]
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The setting's key, as `config settings` lists it. |
| `[VALUE]` | The new value. Leave it out for a secret setting. |

| Option | Description |
| --- | --- |
| `--confirm-address-change` | Confirm a change to the sign-in address, which signs everyone out and can strand passkeys and apps. Without this the server answers what the change would do and writes nothing. |

### marfa config unset

Remove one setting's stored value, so it takes its default. Needs `config.manage`.

```text
marfa config unset [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The setting's key, as `config settings` lists it. |

| Option | Description |
| --- | --- |
| `--confirm-address-change` | Confirm a change to the sign-in address, which signs everyone out and can strand passkeys and apps. Without this the server answers what the change would do and writes nothing. |

### marfa config settings

Every stored setting with the value in force and where it comes from, and whether each setting only the environment sets is set. `--json` adds each stored setting's default and rule, and the rules across settings. Needs `config.manage` or `instance.read`.

```text
marfa config settings [OPTIONS]
```

### marfa config check-address

What changing the addresses would do, whether a write needs confirming, and whether a new sign-in address answers as this instance; nothing is written. Needs `config.manage`.

```text
marfa config check-address [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |

## export

Export the whole instance as one archive.

### marfa export

The archive holds every item, edge, table, setting and file the key may read, the bin included, which `restore` brings back. `--state` narrows the items. It moves a whole instance: to move one table's rows or one type's items as CSV, TSV, JSON or JSON Lines, use `rows export` and `rows import`, or `items export` and `items import`.

An archive is kept even when it lacks blobs it names: a blob no store could read whole, or a file's blob the key may not read, such as one only an earlier version names. A key holding `blobs.manage` reads every blob. Its `files.ndjson.gz` marks each blob it lacks `not_carried` or `lost`, and the command then exits 1 with `blobs_missing`, naming up to ten of them.

With `--output`, such an archive is not written to the path. It is kept beside it as `<PATH>.incomplete`, which replaces only an earlier file of that name, and the file at the path stays as it was, so a script that reads the path never gets an archive that lacks files. The message names both paths. When that name cannot be taken, the archive stays in a hidden partial file beside the path, and the message names it. Without `--output`, the archive goes to standard output, which it refuses when that is a terminal: save it with `--output <PATH>`, such as `marfa-export.tar`, or redirect it.

```text
marfa export [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--output <PATH>` | Where to write. Omitted, the export goes to stdout, which is refused when stdout is a terminal. The path is replaced only by an archive that ends whole and lacks no blobs. |
| `--type <TYPE>` | A type identifier, with its subtypes; repeat it for more, up to ten. |
| `--state <STATE>` | A state to answer; repeat it for more. `any` is every state, and is given alone. Unset, the archive carries every state, the bin included. One of `active`, `archived`, `trashed`, `revoked`, `any`. |
| `--source <SOURCE>` | The source the items were written under. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |

## restore

Restore an archive that `export` wrote, which moves a whole instance. Needs `backups.manage` and a sign-in from the last fifteen minutes, or the private local command (`--socket`). To bring in one table's rows or one type's items from a file, use `rows import` or `items import`.

### marfa restore

Preserves item and edge IDs, created_at and updated_at dates, current versions, tags, extensions, and the item's earlier versions carried in the archive. Existing items and their history remain unchanged.

The archive contains only data the exporting credential could read, including history allowed by each snapshot's type permissions and blobs that credential could read. It holds no sign-in, keys, apps, webhooks, inbound endpoints, connector keys, addresses, name or logs, so set those up again after a restore; the command prints one line for each. Each setting, enforcement setting, type icon, source name, and connector state comes back only where this instance has none of its own. After a restore of another instance's archive, the command names where the backup destination keeps that instance's backups: delete them only once that instance no longer runs and nothing else restores from them. An archive holds the items in the bin only if its export did: `marfa export` carries them unless `--state` names other states.

A build restores every archive version up to its own and refuses a later one, or one whose `manifest.json` names no format or another format, as every release before 0.0.72 wrote, naming the build or the format. An entry the build does not know, such as one a tar tool adds, is skipped, and the answer names it in `entries_skipped`, which the command also prints.

When the archive lacks blobs it names and this instance does not hold them either, the answer lists them in `blobs_missing`, and the command prints it and exits 1 with `blobs_missing`. Upload their bytes again with `blobs upload` to restore them.

```text
marfa restore [OPTIONS] <FILE>
```

| Argument | Description |
| --- | --- |
| `<FILE>` | The archive, as `export` wrote it. |

## backups

Backups the server puts in its backup folder or object store on a schedule, and takes and restores when asked. Each holds every item, edge and setting, the bin included, and no file, which the folder or object store already holds a copy of.

### marfa backups

```text
marfa backups [OPTIONS] <COMMAND>
```

### marfa backups list

The backups where the instance keeps them, its backup folder or its object store, newest first, from every instance that put them there. Requires `backups.manage`.

```text
marfa backups list [OPTIONS]
```

### marfa backups run

Take a backup now, whether or not anything changed since the last one. Requires `backups.manage`.

```text
marfa backups run [OPTIONS]
```

### marfa backups restore

Restore a backup from the instance's backup folder or object store. The server reads it itself, files included, so nothing is downloaded here. It restores as `restore` does an archive, and holds no sign-in, keys, apps, webhooks or inbound endpoints. Needs `backups.manage` and a sign-in from the last fifteen minutes, or the private local command (`--socket`).

```text
marfa backups restore [OPTIONS] <INSTANCE_ID> <NAME>
```

| Argument | Description |
| --- | --- |
| `<INSTANCE_ID>` | The id of the instance that took the backup, as `backups list` shows it. |
| `<NAME>` | The backup's name, as `backups list` shows it. |

| Option | Description |
| --- | --- |
| `--allow-missing-files` | Restore without the files the backup needs that neither its destination nor this instance holds whole, instead of refusing. |

### marfa backups folder

The backup folder that the `backup_path` setting names. Requires `backups.manage`.

```text
marfa backups folder [OPTIONS] <COMMAND>
```

### marfa backups folder adopt

Start afresh on a disk that replaced the backup folder's disk. The server forgets the backups and file copies it kept on the old disk, which are gone, and copies every file again with the next backup. It changes no other store, and refuses while the folder still holds this instance's files or is not there.

```text
marfa backups folder adopt [OPTIONS]
```

## views

Views: saved lists of items, held as `system.view` and shared by every app. Writing one needs write on `system.view`.

### marfa views

```text
marfa views [OPTIONS] <COMMAND>
```

### marfa views create

Create a view, as a `system.view`.

```text
marfa views create [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the settings as a JSON object; `-` reads stdin. |
| `--body <JSON>` | The settings as a JSON object, inline. |
| `--title <TITLE>` | The view's name. |
| `--query <JSON>` | Which items the view lists, as a JSON object: `types`, `tier`, `state`, `filter` and `beneath`. |
| `--sort <JSON>` | The keys the view sorts by, as a JSON array of `{"by", "direction"}` objects, first key first. |
| `--group <JSON>` | How the view groups its items, as a JSON object: `by` (a field, `source`, `status_group`, `edge[<type>]` or `backref[<type>]`), and optionally `bucket` (`day`, `week`, `month`, `year`, or `presence` for whether a value is set), `order` and `hidden`. `null` removes the grouping, on a change. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa views update

Change a view's settings, each named one replaced whole.

```text
marfa views update [OPTIONS] --version <VERSION> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The view's `system.view` id. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version the change was based on. |
| `--file <PATH>` | A file holding the settings as a JSON object; `-` reads stdin. |
| `--body <JSON>` | The settings as a JSON object, inline. |
| `--title <TITLE>` | The view's name. |
| `--query <JSON>` | Which items the view lists, as a JSON object: `types`, `tier`, `state`, `filter` and `beneath`. |
| `--sort <JSON>` | The keys the view sorts by, as a JSON array of `{"by", "direction"}` objects, first key first. |
| `--group <JSON>` | How the view groups its items, as a JSON object: `by` (a field, `source`, `status_group`, `edge[<type>]` or `backref[<type>]`), and optionally `bucket` (`day`, `week`, `month`, `year`, or `presence` for whether a value is set), `order` and `hidden`. `null` removes the grouping, on a change. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa views delete

Delete a view at once, with no bin.

```text
marfa views delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The view's `system.view` id. |

| Option | Description |
| --- | --- |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa views get

One view by id, read through the item operations; an id that holds another type is refused.

```text
marfa views get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The view's `system.view` id. |

### marfa views items

The items a view lists on the server, in the view's sort order, a page at a time. Items of types the key cannot read are left out.

```text
marfa views items [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The view's `system.view` id. |

| Option | Description |
| --- | --- |
| `--include <NAME>` | Extra to add to each item: `display`, its name and preview. |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for dates relative to today in the view's filter, such as `today-7`. This computer's own zone if not given, not UTC, so a script that needs the same day everywhere names one, such as `--time-zone UTC`. With `--cursor`, name the zone the first page was read in if this computer's zone has changed since. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa views groups

A view's groups on the server, each with the count of items the view lists to the key, in the view's group order and without its hidden groups.

```text
marfa views groups [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The view's `system.view` id. |

| Option | Description |
| --- | --- |
| `--time-zone <ZONE>` | An IANA time zone, such as `Europe/Paris`, for date buckets and for dates relative to today in the view's filter. A whole day, such as an all-day event, is on its date in the item's own time zone. This computer's own zone if not given, not UTC, so a script that needs the same groups everywhere names one, such as `--time-zone UTC`. |

## webhooks

Outbound subscriptions that send events out. Every command needs `webhooks.manage`.

### marfa webhooks

```text
marfa webhooks [OPTIONS] <COMMAND>
```

### marfa webhooks create

Register a subscription. The secret is answered once, in plaintext.

The secret leads the output on a line of its own, as `keys create` leads with a new key, and with `--json` it is the `secret` field. A secret given with `--secret` is not printed back.

```text
marfa webhooks create [OPTIONS] --delivery-url <URL> --event <EVENT>
```

| Option | Description |
| --- | --- |
| `--delivery-url <URL>` | Where to deliver. Named `--delivery-url` because `--url` is the server. |
| `--event <EVENT>` | An event name from the vocabulary, repeatable; `*` is refused. |
| `--type-filter <TYPE>` | Only events for items of this type or pattern. Without it, items of hidden types (`system.*` and `app.*`) are left out: to hear them, name the type, or a pattern under `app.`. |
| `--secret <SECRET>` | The secret deliveries are signed with. Omitted, the server mints one. |

### marfa webhooks list

Every subscription.

```text
marfa webhooks list [OPTIONS]
```

### marfa webhooks get

One subscription by id.

```text
marfa webhooks get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The webhook id. |

### marfa webhooks update

Change a subscription's URL, events, type filter or whether it is active.

The change names the version of the subscription it was made over, and is refused if the subscription has changed since. Without `--version`, the command reads it just before it writes.

```text
marfa webhooks update [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The webhook id. |

| Option | Description |
| --- | --- |
| `--delivery-url <URL>` | Where to deliver. Named `--delivery-url` because `--url` is the server. |
| `--event <EVENT>` | The events, whole; repeatable. |
| `--type-filter <TYPE>` | Only events for items of this type. |
| `--active` | Resume deliveries. |
| `--inactive` | Pause deliveries. |
| `--version <VERSION>` | The version of the subscription you read. |

### marfa webhooks replace-secret

Replace a subscription's signing secret. The new one is answered once.

Deliveries sent from then on are signed with it, retries included, and what is pending is kept. The secret leads the output on a line of its own, and with `--json` it is the `secret` field. A secret given with `--secret` is not printed back. If you lose the answer, replace it again.

```text
marfa webhooks replace-secret [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The webhook id. |

| Option | Description |
| --- | --- |
| `--secret <SECRET>` | The secret to sign deliveries with. Omitted, the server mints one. |

### marfa webhooks delete

Remove a subscription.

```text
marfa webhooks delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The webhook id. |

### marfa webhooks deliveries

The deliveries a subscription was sent, newest first.

```text
marfa webhooks deliveries [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The webhook id. |

| Option | Description |
| --- | --- |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa webhooks redeliver

Queue a failed delivery again using the subscription's current address.

```text
marfa webhooks redeliver [OPTIONS] <ID> <DELIVERY_ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The webhook id. |
| `<DELIVERY_ID>` | The delivery id. |

## audit

The audit log: every write, with the acting sign-in. Needs `audit.read`.

### marfa audit

```text
marfa audit [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--kind <KIND>` | Only entries of this kind. One of `access`, `data`, `settings`, `housekeeping`. |
| `--query <QUERY>` | Match every word literally in the recorded entry. |
| `--action <ACTION>` | Only entries with this action, such as `item.create`. |
| `--resource-type <TYPE>` | Only entries about this kind of resource. |
| `--resource-id <ID>` | Only entries about this resource. |
| `--created-after <TIME>` | Exclusive lower bound on the entry's time, RFC 3339. |
| `--created-before <TIME>` | Exclusive upper bound on the entry's time, RFC 3339. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

## events

The event stream, one frame per line. It ends with an error and a non-zero exit when the stream closes on `cursor_ahead`, `catchup_too_old` or `stream_incomplete`.

### marfa events

```text
marfa events [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | A type identifier to narrow to, repeatable up to ten; subtypes are included. |
| `--edges <EDGES>` | Whether edge events ride along: `all` (the default) or `none`. One of `all`, `none`. |
| `--cursor <CURSOR>` | Resume from this cursor, replaying what the log holds after it. |
| `--cursor-fingerprint <FINGERPRINT>` | The fingerprint the stream gave with the cursor, as `cursor_fingerprint` on a marker or `event_fingerprint` on an event. The server then refuses the cursor with `log_went_back` if it was put back to an earlier copy of its data since. Unset, the command sends `none`, which asks for `cursor_fingerprint` on the markers. |
| `--for-seconds <SECONDS>` | Stop after this many seconds. Unset, it reads until you interrupt it or the stream ends. |

## attention

What needs the owner's attention: a degraded component, a failed job, a connector or folder with a problem, a key about to expire, and any check that could not answer. It also names this machine's folders that macOS refuses the folder watch or may be asking about, which the server does not know, under `this_machine` in the JSON. Requires `instance.read`.

### marfa attention

```text
marfa attention [OPTIONS]
```

## housekeeping

The housekeeping jobs the server runs on itself. Explicit management permission required.

### marfa housekeeping

```text
marfa housekeeping [OPTIONS] <COMMAND>
```

### marfa housekeeping list

Every housekeeping job the server runs on itself: its cadence, when it is next due, and what its last run did. Requires `instance.read`.

```text
marfa housekeeping list [OPTIONS]
```

### marfa housekeeping run

Run one housekeeping job now and report what it did. Requires `instance.maintain`.

```text
marfa housekeeping run [OPTIONS] <NAME>
```

| Argument | Description |
| --- | --- |
| `<NAME>` | The housekeeping job's name, as `housekeeping list` shows it. |

### marfa housekeeping confirm-clock

Take the server's clock as right. Requires `instance.maintain`. While the clock reads more than 7 days later than the server's trusted time, the jobs that delete old records do nothing; this lets them run now. A clock more than an hour behind that time is named on the attention list until this runs or the clock catches up.

```text
marfa housekeeping confirm-clock [OPTIONS]
```

## update

Whether a newer release is ready, and updating the server to it.

### marfa update

```text
marfa update [OPTIONS] <COMMAND>
```

### marfa update status

The release the server runs, the newest release it found and when, when it next checks, and whether and how it can be updated. It asks GitHub nothing: `marfa update check` checks now. Requires `instance.read`.

```text
marfa update status [OPTIONS]
```

### marfa update check

Have the server ask GitHub for the newest release now, then print what `marfa update status` prints. When the check fails, or one is already running, the command exits 3 and gives the reason. Requires `instance.maintain` to check and `instance.read` to print what the check found: with `instance.maintain` alone, the check runs and the server then refuses to say what it found.

```text
marfa update check [OPTIONS]
```

### marfa update start

Have the server update itself to the newest release it found, where it runs as the service `marfa server install` set up. Elsewhere it changes nothing and says the step to take on the host. It also changes nothing while the server keeps the record of an earlier update, and names that release and the step. Requires `instance.maintain`.

Before anything it downloaded runs, the server checks GitHub's proof that Marfa's release workflow made the release. When the proof is missing or does not hold, the update ends with nothing changed, and `marfa update status` gives the reason in `last`.

A release opens the database of any earlier release from 0.0.86 on, except one that 0.0.88 wrote, and upgrades it in place. When the database holds rows, the release first keeps a copy beside it as `marfa.db.before-upgrade`. The server asks the newer release first, and when it cannot open the database, the update ends with nothing changed: the server stays on its release, and `marfa update status` gives the reason in `last`. The way to move is then to export, make a new install of the newer release and restore the archive there.

```text
marfa update start [OPTIONS]
```

## connectors

Programs outside the server that run a plugin's connector: heard from, and reporting their runs. The key a connector host mints for the plugin registers it; `connectors.manage` sees every registration and may remove one.

### marfa connectors

```text
marfa connectors [OPTIONS] <COMMAND>
```

### marfa connectors list

Registered connectors, newest first: every one with `connectors.manage` or local authority, otherwise the key's own.

```text
marfa connectors list [OPTIONS]
```

### marfa connectors get

One connector's registration.

```text
marfa connectors get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

### marfa connectors delete

Remove a registration. The connector's own key, or `connectors.manage`.

```text
marfa connectors delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

### marfa connectors heartbeat

Say the connector is alive. Only the key the connector is registered under can.

```text
marfa connectors heartbeat [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

### marfa connectors report

Report one run of a connector. Only the key the connector is registered under can.

```text
marfa connectors report [OPTIONS] --outcome <OUTCOME> --started-at <TIME> --finished-at <TIME> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--outcome <OUTCOME>` | How the run ended. One of `succeeded`, `failed`. |
| `--started-at <TIME>` | When the run started, RFC 3339. |
| `--finished-at <TIME>` | When the run finished, RFC 3339. |
| `--summary <SUMMARY>` | What the run did, in a sentence. |
| `--error <ERROR>` | What went wrong, for a run that failed. |

### marfa connectors runs

The runs a connector has reported, newest first.

```text
marfa connectors runs [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa connectors endpoints

The addresses a sender posts inbound webhooks to.

```text
marfa connectors endpoints [OPTIONS] <COMMAND>
```

### marfa connectors endpoints create

Make an endpoint. Its address is shown in full this once. The connector's own key, or `connectors.manage`.

```text
marfa connectors endpoints create [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--label <LABEL>` | What the endpoint is for. |
| `--duplicate-header <HEADER>` | A header whose value names a delivery, such as X-GitHub-Delivery, so a repeat is marked as one. |

### marfa connectors endpoints list

A connector's endpoints, newest first, each address redacted.

```text
marfa connectors endpoints list [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

### marfa connectors endpoints retire

Retire an endpoint: its address stops answering.

```text
marfa connectors endpoints retire [OPTIONS] <ID> <ENDPOINT>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |
| `<ENDPOINT>` | The endpoint id. |

### marfa connectors deliveries

What arrived at a connector's endpoints. Its own key only.

```text
marfa connectors deliveries [OPTIONS] <COMMAND>
```

### marfa connectors deliveries list

A connector's deliveries, oldest first, the pending ones unless --state says otherwise.

```text
marfa connectors deliveries list [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--state <STATE>` | Which deliveries: `pending` is those not yet handled, leaving out deliveries the server holds unchecked; `handled` is those handled; `any` is both, held deliveries included. One of `pending`, `handled`, `any`. |
| `--endpoint <ENDPOINT>` | Only what this endpoint received. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa connectors deliveries body

A delivery's body, byte for byte.

```text
marfa connectors deliveries body [OPTIONS] <ID> <DELIVERY>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |
| `<DELIVERY>` | The delivery id. |

| Option | Description |
| --- | --- |
| `--output <PATH>` | Where to write the bytes. Omitted, they go to stdout. |

### marfa connectors deliveries handle

Mark deliveries handled. The first mark stands.

```text
marfa connectors deliveries handle [OPTIONS] --outcome <OUTCOME> <ID> <DELIVERIES>...
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |
| `<DELIVERIES>...` | The delivery ids. |

| Option | Description |
| --- | --- |
| `--outcome <OUTCOME>` | What the connector made of them. One of `processed`, `duplicate`, `rejected`. |

### marfa connectors hold

Take or renew the hold for one process, which alone may then write the state and the agreements. Its own key only.

```text
marfa connectors hold [OPTIONS] --process <PROCESS> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--process <PROCESS>` | The process's own name for itself, such as a UUID. |

### marfa connectors release

Give up the hold, if this process holds it. Its own key only.

```text
marfa connectors release [OPTIONS] --process <PROCESS> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--process <PROCESS>` | The process's own name for itself. |

### marfa connectors state

The state document a connector keeps on the instance.

```text
marfa connectors state [OPTIONS] <COMMAND>
```

### marfa connectors state get

The state document, `{}` until one is written. Its own key only.

```text
marfa connectors state get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

### marfa connectors state put

Replace the state document with a JSON object. Its own key only.

```text
marfa connectors state put [OPTIONS] --process <PROCESS> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--process <PROCESS>` | The process writing, which must hold the registration. |
| `--problems <JSON>` | Current problems as a JSON object of messages. Omit to preserve them; `{}` clears them. |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |

### marfa connectors state delete

Remove the state document, current problems, every agreement and every purged link. The connector's own key, or `connectors.manage`.

```text
marfa connectors state delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

### marfa connectors kept

What the instance keeps for a source that no connector is registered for: a removed plugin's, or an installed one's whose connector has not run since a restore. Requires `connectors.manage`.

```text
marfa connectors kept [OPTIONS] <COMMAND>
```

### marfa connectors kept list

Each source that no connector is registered for and that keeps a state document, agreements or purged links, with how many. A plugin is named where it is installed and its connector has not registered yet, as after a restore: that connector needs them when it next runs.

```text
marfa connectors kept list [OPTIONS]
```

### marfa connectors kept clear

Delete the state document, agreements and purged links of a source. Shows what goes and asks first, or deletes at once with `--yes`; with `--json`, or without a terminal, and without `--yes`, nothing is deleted. The source's items stay. A backup made earlier still holds them, and restoring it can bring them back. A connector that registers for the source afterwards starts from nothing, and may send or bring in everything again, with older values after a restore: where `marfa connectors kept list` names a plugin, that plugin is installed, and its connector does so when it next runs. Where it names none, the items count as your own, unless another connector claims the source: a connector that you let sync your own items can then send, change and delete them. For a source with a registered connector, use `marfa connectors state delete`.

```text
marfa connectors kept clear [OPTIONS] <SOURCE>
```

| Argument | Description |
| --- | --- |
| `<SOURCE>` | The source, as `marfa connectors kept list` shows it. |

| Option | Description |
| --- | --- |
| `--yes` | Delete without asking. |

### marfa connectors agreements

A connector's records of what it and its vendor last agreed about items. Its own key only.

```text
marfa connectors agreements [OPTIONS] <COMMAND>
```

### marfa connectors agreements write

Set and clear agreements, from a JSON object with `set` and `clear`.

```text
marfa connectors agreements write [OPTIONS] --process <PROCESS> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--process <PROCESS>` | The process writing, which must hold the registration. |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |

### marfa connectors agreements lookup

The agreements of the items named, each once, in the order first named. `--json` carries each record.

```text
marfa connectors agreements lookup [OPTIONS] <ID> <ITEMS>...
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |
| `<ITEMS>...` | The item ids. |

### marfa connectors agreements list

The agreements, the one written longest ago first. `--json` carries each record.

```text
marfa connectors agreements list [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--waiting <WAITING>` | Only the ones waiting to be carried to the vendor, or only the others. One of `true`, `false`. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa connectors agreements purged

The links kept from the agreements of purged items, the one purged longest ago first. Clear one with `write`, naming its item in `clear`.

```text
marfa connectors agreements purged [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The connector id. |

| Option | Description |
| --- | --- |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

## operations

Every published operation and the command that reaches it.

### marfa operations

```text
marfa operations [OPTIONS]
```

## device

A working copy of a slice of one server, in the store --db names.

### marfa device

```text
marfa device [OPTIONS] <COMMAND>
```

Every `marfa device` command accepts these.

| Option | Description |
| --- | --- |
| `--db <PATH>` | The working copy's database file. Environment variable: `MARFA_DB`. |
| `--reader` | Open the store to read only: never claim the writer role, never write, and refuse a path where no store has been made. |

### marfa device hydrate

Replace the local copy with the declared types at one tier, or both.

A hydration that stopped before it finished carries on from the page it had reached when run again for the same slice. It starts again from the first page, and says why, when another instance answers, the key's reach, the slice or the catalog has changed since, the server's event log no longer holds the point it started from or ends before it, or the server refuses the page cursor it kept. It also starts again after an upgrade that left items to read again.

A copy whose cursor the server's event log no longer holds, or that an upgrade left with items to read again, is filled again in place for the same slice, server and key: it keeps answering, marked stale, and takes writes to the items it holds, new ones and restores, which wait to be sent, until the hydration finishes and removes the items the server no longer lists. Any other hydration empties the copy first. Until the copy is whole, a write to an edge is refused `hydration_incomplete`, since a page still to arrive could bring the server's edge in place of the one the write was made against.

```text
marfa device hydrate [OPTIONS] --type <TYPE> --tier <TIER>
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | A type identifier, repeatable, such as core.note, or `*` alone for every type but the hidden ones (`system.*` and `app.*`), hydrated in one pass without reading the catalog first. |
| `--tier <TIER>` | The tier to hold the slice at, or `all` for both. One of `library`, `feed`, `all`. |
| `--edge-type <TYPE>` | An edge type to hold whole: every edge of it the key reads, whichever ends the copy holds. Repeatable. |
| `--in-place-only` | Fill only a stale copy, and only in place. Where the instance, the key's reach or the slice has changed, the server was restored to an earlier point, or the copy is not waiting to be filled again, the hydration is refused copy_expired with the reason before it changes anything, and the copy, its queue and its files stay as they were. Where the server refuses the key or its reach, the stale copy still ends, keeping the queue: `device status` then shows its hydration as expired, where a refused fill leaves a stale copy stale. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device refill

Fill the copy again in place over the slice it holds, keeping its queue, its files and its pins.

Use it to read every item again on a copy that is current, where a `hydrate` would empty the copy first. It asks the server first, so a server that cannot be reached or refuses the key leaves a current copy as it was. From then on the copy keeps answering, marked stale, until a fill completes, or until the server refuses the key or its reach, which expires the copy. One that stopped before it finished is carried on by the next `refill`, or by a `hydrate` of the same slice.

It never empties the copy. Where it finds, before it begins, that the instance or the key's reach has changed, or the server was restored to an earlier point, it is refused copy_expired with the reason, and the copy stays as it was. A copy never hydrated, part way through its first hydration or expired is refused: hydrate it. It registers no declared type.

```text
marfa device refill [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device pin

Hold one item by id whatever the slice says of it, read now and kept current, even after it leaves the slice.

```text
marfa device pin [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device unpin

Stop holding an item by id; one the slice does not take goes.

```text
marfa device unpin [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device catch-up

Apply every event since the last hydrate or catch-up.

```text
marfa device catch-up [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device follow

Hold the event stream open and apply each event as it arrives, printing a line for each that changed the copy.

On a copy never hydrated, or whose hydration was interrupted, it waits for a hydration and asks the server nothing, as an app's follow does. This process holds the store until it ends, so no other can hydrate it meanwhile: hydrate first. An expired copy is refused.

When the server is reachable again after it was lost, it drains the queue once if writes wait, and prints `queue.drained` with what the drain did, or `queue.not_drained` with why it did not. When its fill leaves a held table whole or finds it past the cap, it prints `table.filled` with the item and the table.

```text
marfa device follow [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--for-seconds <SECONDS>` | Stop after this many seconds; without it, follow until interrupted. Either way it ends with its report. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device watch

Hold the store's watch open and print a line for each change, as a held stream of an app does: what `follow` prints, and, with `--reader`, a line for each save another process makes.

The watch is the one an app's listeners share, so a hydration or catch-up an app calls would take its stream and give it back. This process holds the store on a writer handle, so none can run meanwhile. A reader watches local saves without hydration or server contact. A writer on a never-hydrated or interrupted copy waits for hydration and prints a hint to hydrate first. When the watch fails, it prints `watch.failed` and ends with that error, since nothing in this process would start it again. Each time the server is reachable again after it was lost, or after a drain left a write undelivered, it drains the queue once where writes wait.

```text
marfa device watch [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--for-seconds <SECONDS>` | Stop after this many seconds; without it, watch until interrupted. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device changes

Print a line each time another process saves to the store. Opens it to read, with or without `--reader`, so watching never takes the writer's place.

```text
marfa device changes [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--for-seconds <SECONDS>` | Stop after this many seconds; without it, watch until interrupted. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device changed

The items, edges and tables that changed in the copy since a cursor this command printed, and the cursor to pass next.

Without `--since`, with a cursor from another store, from beyond what the copy recorded, from before a change to the types or from before a removed edge the copy no longer records, or where more than `--most` items, edges or tables changed, it names none and answers `everything: true`: read the whole copy again. An item is named where its own content, tags, edges, pin or a queued write to it changed; one whose body links read differently only because another item changed is not. A table is named where its state or rows changed. Refused `hydration_incomplete` while a hydration is part way or the copy is stale. Take the cursor before reading what it covers, and keep the earlier cursor until that read succeeds.

```text
marfa device changed [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--since <CURSOR>` | A cursor an earlier run printed. |
| `--most <MOST>` | The most items, and the most edges, to name before answering `everything` instead. Default: `1000`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items

Read items from the local copy.

```text
marfa device items [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items list

List items, newest first unless sorted otherwise.

Without `--view`, while a hydration fills the copy or after one was interrupted, the list holds the items that have arrived and says it is partial. Once the copy is stale, and until a hydration has filled it again, the list holds the items the copy holds and says it is stale. Each is said on standard error, and under --json as `completeness`, `partial`, `stale` or `complete`, beside `data`, which holds the items, and `next_cursor`. With `--view`, a copy that is not whole is refused.

```text
marfa device items list [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | A type identifier, with its subtypes; repeat it for more, up to ten. To list a hidden item (`system.*` or `app.*`), name its type or a hidden ancestor exactly. Listing the bin alone also includes hidden items. |
| `--state <STATE>` | A state to answer; repeat it for more. `any` is every state, and is given alone. Unset answers the active state. One of `active`, `archived`, `trashed`, `revoked`, `any`. |
| `--tier <TIER>` | Only items at this tier. One of `library`, `feed`. |
| `--tag <TAG>` | Items must carry every tag given. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--filter <EXPR>` | An expression in the server's listing grammar, answered as the server answers `filter`; a `backref` condition is refused unless the copy holds its edge type whole. |
| `--time-zone <ZONE>` | An IANA time zone for dates relative to today in the filter or the view's filter, such as `today-7`; otherwise use the device's zone. |
| `--beneath <ID>` | Only this item and what it reaches along `parent-of` edges. |
| `--source <SOURCE>` | Only the items stamped with this source. |
| `--updated-after <TIME>` | Inclusive lower bound on the time the item was last changed, RFC 3339. Orders the list by that time, then id, oldest first; another `--sort` or `--direction` is refused with it. |
| `--updated-before <TIME>` | Exclusive upper bound on the time the item was last changed, RFC 3339. |
| `--sort <SORT>` | The field to order by: `created-at` (the default), `updated-at`, `occurred-at`, `last-activity-at` or `properties.<name>`. A property orders numbers and booleans first, then text, and items without it last; ties go by id. |
| `--direction <DIRECTION>` | Descending (the default) or ascending. One of `asc`, `desc`. |
| `--limit <LIMIT>` | How many items at most. |
| `--offset <OFFSET>` | How many items to skip first. |
| `--view <ID>` | Only what this view selects, in the view's own sort; refused with a reason where the copy cannot answer the query whole. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items get

One item by id, with its properties and tags.

While a hydration fills the copy, an item that has not arrived is refused `hydration_incomplete` rather than reported as not held.

```text
marfa device items get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items bulk-get

Many items by id, read from one snapshot of the copy, each once and in the order named.

An id the copy does not hold is left out, and so is an item in the bin unless `--include-bin`. Under --json the answer is `data`, `next_cursor` and `completeness`, as `items list` answers; while a hydration fills the copy `completeness` is `partial`, since an item left out may be still to arrive.

```text
marfa device items bulk-get [OPTIONS] <IDS>...
```

| Argument | Description |
| --- | --- |
| `<IDS>...` | The item ids. |

| Option | Description |
| --- | --- |
| `--include-bin` | Answer items in the bin too. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items counts

Count, for each item, the active items an edge type links to it or the rows it holds in a table, as `marfa items counts` does.

Links are counted from the copy, and refused `not_answerable` where it does not hold the edge type whole or may lack an item the server counts that an edge reaches. Rows are counted from the copy for a table it holds whole and by the server for any other; `held` says which. A count the copy answers needs no server and no credential.

```text
marfa device items counts [OPTIONS] <--backref <EDGE_TYPE>|--edge <EDGE_TYPE>|--table <TABLE>> <ID>...
```

| Argument | Description |
| --- | --- |
| `<ID>...` | The item ids, at most 100. |

| Option | Description |
| --- | --- |
| `--backref <EDGE_TYPE>` | Count the items an edge of this type leaves each item for, such as `parent-of` for children. |
| `--edge <EDGE_TYPE>` | Count the items with an edge of this type to each item, such as `in-collection` for a collection's members. |
| `--table <TABLE>` | Count the rows each item holds in this table. |
| `--from-server` | Ask the copy's own server for every count, after the instance check a moved copy makes, and answer `held` false. An answer that is not the asked ids once each in order, a link count without its four status groups and a count of rows with any are refused `decoding`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items create

Write a new item into the local copy and queue it for the server.

```text
marfa device items create [OPTIONS] --type <TYPE> --properties <JSON>
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | The type the item is. |
| `--properties <JSON>` | The properties, as a JSON object. |
| `--tag <TAG>` | A tag, repeatable. Each is queued as a write of its own. |
| `--tier <TIER>` | The tier to write it at; the default is the tier of the held item its natural key names, else the slice's tier, or the library from a slice of both or before a first hydration. A create carrying `--source-id` goes with that tier only where a lookup answers that no item on the server holds its natural key, and otherwise with none, which keeps an item's tier as it stands. One of `library`, `feed`. |
| `--state <STATE>` | The state to create it in; the default is active. One of `active`, `archived`, `trashed`, `revoked`. |
| `--capture-latitude <DEGREES>` | Where it was captured: the latitude, in degrees. Needs `--capture-longitude`. |
| `--capture-longitude <DEGREES>` | Where it was captured: the longitude, in degrees. Needs `--capture-latitude`. |
| `--edges <JSON>` | Edges to make with it, as a JSON object of edge type to a list of the ids of the items they point to. Queued and sent as one write with the item: if the server refuses any, it makes none of them and the item stays in the queue as refused. Where `--source-id` names an item the server holds, each list replaces the item's edges of its type, but an edge that the working copy did not show when the item was queued stays. Of a type that lets an item hold one edge, such an edge makes the server refuse the item with `version_conflict`. |
| `--source <SOURCE>` | The source to stamp it with. |
| `--source-id <SOURCE_ID>` | The id this item has in the system it came from. |
| `--occurred-at <OCCURRED_AT>` | The item's own time, RFC 3339. Defaults to now. |
| `--id <ID>` | The id to mint it under. Omitted, the device mints one. |
| `--version <VERSION>` | The version this create is conditional on, where its natural key resolves an item the server already holds. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items update

Change an item in the local copy and queue the change.

```text
marfa device items update [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--properties <JSON>` | The properties to write, as a JSON object. Whole values. Required unless `--clear-property` is given. |
| `--clear-property <NAME>` | A property to remove from the item, leaving every other as it is. Repeat it to remove more than one. |
| `--version <VERSION>` | The version the edit was based on, as the item was read. Required: the device refuses an update that names no version, as the server does. An item reads at a negative version while text over it waits to become a conflicted copy. |
| `--source-id <KEY>` | The natural key to move the item to. The server refuses one another item already holds, so a rename does not take a name off a note. |
| `--as-read` | The version is one read before the version the copy holds now, and the server merges the edit against it rather than taking it as newer than what came in since. An edit made over text of this copy's that hid another writer's then goes to a conflicted copy. |
| `--exact` | The server refuses the edit with `version_conflict`, merging nothing, if the item has moved past the version since. An earlier version than the copy holds is refused before anything is queued, unless it is 0 with `--as-read` on an item this copy created and the server has yet to answer: it is queued on the version that create made, and the server refuses it if the item has moved since. |
| `--type <TYPE>` | The type to move the item to. The server holds its properties to the type it enters. |
| `--tier <TIER>` | The tier to move the item to. One of `library`, `feed`. |
| `--replace` | The properties are the item's whole properties: one they leave out is cleared rather than kept. Requires `--properties`. |
| `--occurred-at <TIME>` | The item's own time, RFC 3339. |
| `--clear-occurred-at` | Give the item no time of its own again, so its own time is its creation time. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items trash

Move an item to the bin locally and queue the trash.

```text
marfa device items trash [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items trash-named

Move one item to the bin locally and queue a trash of it alone: its children and parts stay where they are.

```text
marfa device items trash-named [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items purge

Destroy an item in the bin on the server now, and take it out of the local copy. Never queued: it needs the server, a key holding `items.purge` (or a plugin's connector key, for an item only its connector wrote) and write on the item's type, and an item the copy holds in the bin with no write to it waiting.

```text
marfa device items purge [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version the item was read at in the bin; without it the copy's own, and an item the copy does not hold is refused. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items bin

Read a page of the server's bin, newest binned first. Online only, and held nowhere in the copy.

```text
marfa device items bin [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--type <TYPE>` | A type identifier; its subtypes are included. |
| `--cursor <CURSOR>` | Where the page starts, as the last page's `next_cursor` named it. |
| `--limit <LIMIT>` | How many items at most, up to 100. Default: `50`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items restore

Take an item out of the bin and queue the restore: locally where the copy holds it and has not expired, and by id otherwise.

```text
marfa device items restore [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items transition

Move an item to another lifecycle state.

```text
marfa device items transition [OPTIONS] --state <STATE> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--state <STATE>` | The state to move it to. `revoked` is the server's alone. One of `active`, `archived`, `trashed`, `revoked`. |
| `--from <FROM>` | The state you read the item in. If the copy shows it in another state, nothing is queued and the answer is `state_conflict`. One of `active`, `archived`, `trashed`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items add

Add a file as an item of its own: its upload and a file item naming the bytes, two queued writes, and one for each tag.

```text
marfa device items add [OPTIONS] <FILE>
```

| Argument | Description |
| --- | --- |
| `<FILE>` | The file to add. |

| Option | Description |
| --- | --- |
| `--mime-type <MIME_TYPE>` | The MIME type; the default comes from the file's extension. |
| `--title <TITLE>` | The file item's title; the default is the file's name. |
| `--type <TYPE>` | The file item's type; the default comes from the MIME type. |
| `--tag <TAG>` | A tag, repeatable. Each is queued as a write of its own. |
| `--tier <TIER>` | The tier to write the file item at. One of `library`, `feed`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items attach

Attach a file to an item: its upload, a file item naming the bytes, and an `attached-to` edge, three queued writes.

Answers the text that embeds the file in the item's body, `![[title]]`, where the file's title names it alone among the item's attachments. Under --json the answer is one object: `upload`, `item` and `edge`, each a queued write, and `embed`, the text or null.

```text
marfa device items attach [OPTIONS] <ID> <FILE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item to attach the file to. |
| `<FILE>` | The file to attach. |

| Option | Description |
| --- | --- |
| `--mime-type <MIME_TYPE>` | The MIME type; the default comes from the file's extension. |
| `--title <TITLE>` | The file item's title; the default is the file's name. |
| `--type <TYPE>` | The file item's type; the default comes from the MIME type. |
| `--tier <TIER>` | The tier to write the file item at. One of `library`, `feed`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items links

The links and embeds of files in an item's body, read from the local copy: each with the item it names, or why it names none yet.

```text
marfa device items links [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items bulk-links

The links and embeds of files in the bodies of many items, read against one catalog, by item id: what `items links` answers for each. An item the copy does not hold, one in the bin and one whose properties cannot be read are left out.

```text
marfa device items bulk-links [OPTIONS] <IDS>...
```

| Argument | Description |
| --- | --- |
| `<IDS>...` | The item ids. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items link-parts

The `[[links]]` in a text, in order and repeats included, each with its name, heading or row (`#^row`) and alias and where each sits in the text, counted in UTF-16 code units. A link in code or a comment, an embed, and a `[[` followed by a line break or another `[[` before its `]]` are not links. Reads no copy.

```text
marfa device items link-parts [OPTIONS] [TEXT]
```

| Argument | Description |
| --- | --- |
| `[TEXT]` | The text. |

| Option | Description |
| --- | --- |
| `--file <PATH>` | Read the text from a file, or `-` for stdin. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items link-candidates

What each link could name, read from the local copy: every item outside the bin whose id, title or file path its name answers to, without regard to case or Unicode form, and whether it is `bound`, `ambiguous` or `unresolved`. An item the copy does not hold is not listed.

```text
marfa device items link-candidates [OPTIONS] <TARGETS>...
```

| Argument | Description |
| --- | --- |
| `<TARGETS>...` | The text between each link's brackets, such as `Plan#Goals\|the plan`. |

| Option | Description |
| --- | --- |
| `--item <ID>` | Answer each as a link in this item's body would bind, by the edges the item already has. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items embed

The text that embeds a file item in an item's body, which reads back as the item's `references` edge to the file.

```text
marfa device items embed [OPTIONS] <ID> <FILE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item whose body the embed goes in. |
| `<FILE>` | The file item to embed. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device items thumbnail

The thumbnail an item carries, read from the local copy with no request: its MIME type and size, and its bytes written to `--out`.

```text
marfa device items thumbnail [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |

| Option | Description |
| --- | --- |
| `--out <FILE>` | Where to write the image's bytes. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device folders

Folders' settings: read from the copy, written through the folder operations.

```text
marfa device folders [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device folders create

Create a folder's settings through the folder operations, at once and never queued; settings no folder follows are refused before they are sent.

```text
marfa device folders create [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the settings as a JSON object; `-` reads stdin. |
| `--body <JSON>` | The settings as a JSON object, inline. |
| `--title <TITLE>` | The folder's name. |
| `--query <JSON>` | Which items the folder holds, as a JSON object: `types`, `tier`, `state`, `filter` and `beneath`, an item ID or the path of one of the folder's own files, which the first sync replaces with its item's ID. |
| `--defaults <JSON>` | What a new file takes where it leaves a blank, as a JSON object: `type`, `tier`, `properties`, `tags` and `edges`. |
| `--include <PATTERN>` | A gitignore pattern for the paths the folder takes, repeatable; a dot-led path only where a pattern names it, and never a secret. |
| `--ignore <PATTERN>` | A gitignore pattern for the paths the folder leaves alone, repeatable; it wins over an include pattern. |
| `--first-placement <TYPE=DIR>` | Where a new item of a type made elsewhere first appears, as TYPE=DIR relative to the folder's root, repeatable. |
| `--removal-threshold <JSON>` | When a removal pauses, as a JSON object: past both `files` and `fraction`, or past `ceiling` alone. |
| `--full-pass-interval-seconds <SECONDS>` | Seconds between the watch's passes that read every file in the folder, from 60 to 86400; unset is 600. |
| `--addition-threshold <JSON>` | When new files pause, as a JSON object: `files` and `fraction`. |
| `--outside-query <MODE>` | What the folder does with a new file that its query would not hold: `send` makes it an item and keeps it flagged unmatched, `hold` leaves it on disk, not sent and with no item, until it matches or this is `send`. A file that already has an item is not affected; unset is `send`. One of `send`, `hold`. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device folders update

Change a folder's settings through the folder operations, at once, each named one replaced whole. Omitted settings stay. Every accepted change removes stored properties the current folder type does not declare.

```text
marfa device folders update [OPTIONS] --version <VERSION> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The folder's `system.folder` id. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version the change was based on. |
| `--file <PATH>` | A file holding the settings as a JSON object; `-` reads stdin. |
| `--body <JSON>` | The settings as a JSON object, inline. |
| `--title <TITLE>` | The folder's name. |
| `--query <JSON>` | Which items the folder holds, as a JSON object: `types`, `tier`, `state`, `filter` and `beneath`, an item ID or the path of one of the folder's own files, which the first sync replaces with its item's ID. |
| `--defaults <JSON>` | What a new file takes where it leaves a blank, as a JSON object: `type`, `tier`, `properties`, `tags` and `edges`. |
| `--include <PATTERN>` | A gitignore pattern for the paths the folder takes, repeatable; a dot-led path only where a pattern names it, and never a secret. |
| `--ignore <PATTERN>` | A gitignore pattern for the paths the folder leaves alone, repeatable; it wins over an include pattern. |
| `--first-placement <TYPE=DIR>` | Where a new item of a type made elsewhere first appears, as TYPE=DIR relative to the folder's root, repeatable. |
| `--removal-threshold <JSON>` | When a removal pauses, as a JSON object: past both `files` and `fraction`, or past `ceiling` alone. |
| `--full-pass-interval-seconds <SECONDS>` | Seconds between the watch's passes that read every file in the folder, from 60 to 86400; unset is 600. |
| `--addition-threshold <JSON>` | When new files pause, as a JSON object: `files` and `fraction`. |
| `--outside-query <MODE>` | What the folder does with a new file that its query would not hold: `send` makes it an item and keeps it flagged unmatched, `hold` leaves it on disk, not sent and with no item, until it matches or this is `send`. A file that already has an item is not affected; unset is `send`. One of `send`, `hold`. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device folders revoke

Retire a folder's settings through the folder operations, at once. A revoked folder does not change.

```text
marfa device folders revoke [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The folder's `system.folder` id. |

| Option | Description |
| --- | --- |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device folders get

A folder's settings as the copy holds them.

```text
marfa device folders get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The folder's `system.folder` id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device views

Views and their groups, read from the local copy.

```text
marfa device views [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device views list

List the views held in the copy.

```text
marfa device views list [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device views get

Read a view's settings from the copy.

```text
marfa device views get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The view's `system.view` id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device views groups

List a view's groups and the item count of each.

```text
marfa device views groups [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The view's `system.view` id. |

| Option | Description |
| --- | --- |
| `--time-zone <ZONE>` | An IANA time zone for date buckets and for dates relative to today in the view's filter; otherwise use the device's zone. A whole day, such as an all-day event, is on its date in the item's own time zone. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device tables

The tables the copy holds: which an app holds, and how each fills.

```text
marfa device tables [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device tables hold

Hold a table of each item the copy holds whose type TYPE names, as a slice names a type, and fill it now: whole up to 100,000 rows and 64 MiB, and read from the server past that.

```text
marfa device tables hold [OPTIONS] <TYPE> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<TYPE>` | The type, as a slice names one: an id, `<root>.*`, or `*`. |
| `<TABLE>` | The table's name. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device tables forget

Stop holding a table, removing the rows the copy holds of it.

```text
marfa device tables forget [OPTIONS] <TYPE> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<TYPE>` | The type, as it was held. |
| `<TABLE>` | The table's name. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device tables held

The tables held, and how far each item's table has filled.

```text
marfa device tables held [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device tables fill

Fill each table held that is not whole.

```text
marfa device tables fill [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device rows

A table's rows, read from the copy where it holds the table whole and from the server otherwise; `held` says which.

```text
marfa device rows [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device rows list

One page of a table's rows, as `marfa rows list` answers it.

```text
marfa device rows list [OPTIONS] <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--filter <FILTER>` | Only the rows this expression matches, in the server's filter grammar, where `values.<column>` names a column, and `id` and `updated_at` are the row's own. |
| `--sort <FIELD>` | What to order by: `id`, `updated_at` or `values.<column>`. The default is the table's own order, or `id` for a table that names none. |
| `--direction <DIRECTION>` | `asc` or `desc`; the server's default is `asc`. One of `asc`, `desc`. |
| `--columns <COLUMNS>` | Only these columns of each row, as a comma-separated list such as `amount,memo`. A row's `id`, `updated_at` and `version` always come back, and `--filter` and `--sort` may still name any column. |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device rows write

Queue a batch of `put`, `patch` and `delete` operations for a table, all of them or none, as `marfa rows write` takes it. Where the copy holds the table whole, its rows show the batch at once.

```text
marfa device rows write [OPTIONS] <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the JSON body; `-` reads stdin. |
| `--body <JSON>` | The JSON body inline. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device rows undo

Queue an undo of a batch, as `marfa rows undo` sends it. The rows it puts back reach the copy with its `rows.changed`.

```text
marfa device rows undo [OPTIONS] <ID> <TABLE> <BATCH>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |
| `<BATCH>` | The batch id, as a write's answer names it. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device rows get

One row of a table.

```text
marfa device rows get [OPTIONS] <ID> <TABLE> <ROW>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |
| `<ROW>` | The row id. |

| Option | Description |
| --- | --- |
| `--columns <COLUMNS>` | Only these columns, as `marfa rows get` takes them. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device rows totals

How many rows a filter selects, and the total of each column that names `adds_up`.

```text
marfa device rows totals [OPTIONS] <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--filter <FILTER>` | Only the rows this expression matches, in the server's filter grammar, where `values.<column>` names a column. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device rows groups

Totals by group, as `marfa rows groups` answers them. Where the read names no time zone, a datetime falls on a date in the device's zone.

```text
marfa device rows groups [OPTIONS] --group <FIELD> <ID> <TABLE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TABLE>` | The table name. |

| Option | Description |
| --- | --- |
| `--group <FIELD>` | A column to group by, as `values.<column>`, or `values.<column>:<bucket>` to group a date or datetime column by `day`, `week`, `month` or `year`. Weeks start on Monday. Give it once or twice. |
| `--filter <FILTER>` | Only the rows this expression matches, in the server's filter grammar, where `values.<column>` names a column. |
| `--time-zone <ZONE>` | The IANA time zone in which a datetime falls on a date, such as `Europe/Paris`. This computer's own zone if not given, not UTC, so a script that needs the same groups everywhere names one, such as `--time-zone UTC`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device search

Full-text search over the local copy, best match first.

Without `--view`, while a hydration fills the copy or after one was interrupted, the search covers the items that have arrived and says it is partial. Once the copy is stale, and until a hydration has filled it again, the search covers the items the copy holds and says it is stale. Each is said on standard error, and under --json as `completeness`, `partial`, `stale` or `complete`, beside `data`, which holds the hits, and `next_cursor`. With `--view`, a copy that is not whole is refused.

```text
marfa device search [OPTIONS] <QUERY>
```

| Argument | Description |
| --- | --- |
| `<QUERY>` | Words to look for, matched as the server matches them: all must match, the last as a prefix, and a query in double quotes is a phrase. |

| Option | Description |
| --- | --- |
| `--state <STATE>` | A state to answer; repeat it for more. `any` is every state, and is given alone. Unset answers the active state. One of `active`, `archived`, `trashed`, `revoked`, `any`. |
| `--type <TYPE>` | A type identifier, with its subtypes; repeat it for more, up to ten. To find a hidden item (`system.*` or `app.*`), name its type or a hidden ancestor exactly. |
| `--tier <TIER>` | Only hits at this tier. One of `library`, `feed`. |
| `--tag <TAG>` | Hits must carry every tag given. |
| `--source <SOURCE>` | Only hits stamped with this source. |
| `--occurred-after <TIME>` | Exclusive lower bound on the item's own time, RFC 3339. |
| `--occurred-before <TIME>` | Exclusive upper bound on the item's own time, RFC 3339. |
| `--updated-after <TIME>` | Inclusive lower bound on the time the item was last changed, RFC 3339. Hits stay in the order of their rank. |
| `--updated-before <TIME>` | Exclusive upper bound on the time the item was last changed, RFC 3339. |
| `--filter <EXPR>` | An expression in the server's listing grammar, answered as the server answers `filter`; a `backref` condition is refused unless the copy holds its edge type whole. |
| `--time-zone <ZONE>` | An IANA time zone for dates relative to today in the filter or the view's filter, such as `today-7`; otherwise use the device's zone. |
| `--beneath <ID>` | Only this item and what it reaches along `parent-of` edges. |
| `--limit <LIMIT>` | How many hits at most. Default: `20`. |
| `--view <ID>` | Only what this view's query selects; refused with a reason where the copy cannot answer the query whole. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device queue

Every queued write, the body it carries and what became of it.

```text
marfa device queue [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device drain

Send what the queue holds and record what came back.

One pass. Before its first row write for a table the copy holds whole, it applies every event the server's stream holds, so a clash with another writer's change is told; writes queued ahead go first. Where the stream cannot be read, or 5 seconds pass first, it sends the write and judges it by what the copy has applied, as it judges every later row write in the pass. A write that met a network rather than an answer is left where it was, uncounted, for the next drain. A write that has met one in three drains in a row, no two more than 15 minutes apart and the first at least five minutes ago, is tested: the drain sends the write that does not depend on it and was sent least recently, one never sent first. If the server answers that write, the drain sends the tested write once more, and if that meets one again it is set aside as failing_alone and the drain carries on. If the write sent to test it meets one too, cannot be sent, or the tested write is answered, nothing is set aside. A device that drains less often than every 15 minutes never sets a write aside.

```text
marfa device drain [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device forget

Clear the writes the server has answered.

A queue nobody empties makes every later write slower. Blocked and dead writes stay, because a caller may still release them, and so does a refused write that carried content, until it is discarded.

With `--id`, only the writes named are cleared, under the same rules, and every other answered write stays. An id that names no write, or one not answered, is ignored.

```text
marfa device forget [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--id <ID>` | A write to clear, by its queue id. Repeatable. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device discard

Take a refused write out of the queue, with the content it carried.

The one way a refused create, edit, metadata, extension or edge write leaves the queue. A write still waiting on it keeps it, but for a create refused onto an item its natural key names that no read has found: discarded, that create takes its item out of the copy, and the writes waiting on it are refused unsent, each kept with its content. A row write goes with every write sent in its batch.

In a synced directory, a discard also lets go of what the file holds and the server refused: the next pull writes the item over the file, or removes the file where its item has left the folder.

```text
marfa device discard [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The refused write to discard. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device release

Send a blocked, dead or unsent refused write again.

A write blocked `awaiting_dependency` is settled once the write it waits behind is answered or withdrawn, never by this command. A released write goes under the idempotency key it holds: a row write goes again with every write sent in its batch, as they went, under the batch's key, and an undo under its own. One blocked `key_spent`, `conflict_unresolved` or `ancestor_unavailable` goes under a fresh key instead. A write blocked `server_restored` was never sent: the copy queued it to put back what the server lost when it was restored to an earlier point. A write blocked `record_unread` whose copy is now built from another instance than the one it was made for, or that was made for one the device cannot tell, is held `instance_changed` instead, and goes only when released again.

```text
marfa device release [OPTIONS] [ID]
```

| Argument | Description |
| --- | --- |
| `[ID]` | The queued write to release. |

| Option | Description |
| --- | --- |
| `--reason <REASON>` | Release the named write only if it is blocked for this reason. Omit the ID to release every write blocked for this reason. One of `credential_refused`, `key_spent`, `ancestor_unavailable`, `conflict_unresolved`, `failing_alone`, `instance_changed`, `record_unread`, `server_restored`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device withdraw

Take a write that is `dead`, or blocked `key_spent`, `ancestor_unavailable`, `conflict_unresolved`, `failing_alone`, `instance_changed`, `record_unread` or `server_restored`, out of the queue without sending it, and put the copy back to what the server holds.

A write released from `server_restored` that waits behind another, blocked `awaiting_dependency`, can still be withdrawn until it is sent.

A release sends a write again on the version it already names, but a delete or an edit of an edge, released by its ID, on the version its refusal showed. Any other write blocked `conflict_unresolved` is refused the same way each time, and one blocked `ancestor_unavailable` too, unless the credential it is sent with has come to read the snapshot it names. A write blocked `key_spent` goes again only under a fresh key. A `dead` write has failed five times in a way that counts. The writes held for the withdrawn write are refused unsent; the writes queued behind it that do not wait for it go as they stand. A row write goes with every write sent in its batch.

Prints the id of every write withdrawn. With `--json` it answers the list of those ids, which is empty where nothing was withdrawn.

```text
marfa device withdraw [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The queued write to withdraw. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device status

What the local copy holds and where it came from.

While a hydration fills the copy, the report also gives the items its listings have brought, `items_listed` under --json, and the items the server counted for the slice when the hydration started, where it counted them, `items_expected`. Set the first against the second to show how far it has come; the item count also holds pinned items and writes still waiting.

The hydration is `never`, `in_progress`, `complete`, `stale` or `expired`. A stale copy is one the server's event log no longer reaches, or one an upgrade left with items to read again: it answers reads marked stale and takes writes, but not to edges, until a hydration has filled it again in place, and stays stale while that hydration runs. An expired copy refuses reads and writes until a hydration, which empties it first.

`synced_at` is when the copy last finished a pull from the server without error, from this device's clock: a hydration or catch-up that completed, or a follow at the head of the event log, which records it at most every 30 seconds. A pull that fails or ends part way leaves it as it was, and a hydration that empties the copy removes it, while one that fills a stale copy in place keeps it until that hydration completes.

```text
marfa device status [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device check

Read every page of the store, check each index against its rows, and refuse one SQLite cannot read store_damaged, naming it and how many writes its queue holds that the server has not taken, or that its queue cannot be read whole.

It reads the whole file, so it takes longer the larger the store. It changes nothing, and is refused reading_handle while another process holds the store's writer role.

```text
marfa device check [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device set-aside

Set aside a store SQLite cannot read, and make a new one in its place that carries every write its queue lets be read.

The damaged store and its logs move to `PATH.damaged-N` beside it (beside the file a symbolic link at `PATH` leads to), for the first N no file holds, and are never deleted. Each write carried keeps its id and idempotency key, its body, its base version, its verdict and the instance it was made for, and the new store keeps the server and instance the old one was built from and the bytes kept beside the store. The answer counts the writes carried that the server has not taken and the writes it could not read, names each of those by id where it can, and says whether the whole queue was found. Where it could not read every write, every record of how one is sent, or every record of the bytes an earlier set-aside keeps, every byte kept beside the store as it was set aside stays until the store set aside is removed or moved from where the set-aside put it.

The new store holds no copy: hydrate it, and then drain, to send what it carries; a drain before then sends nothing. A hydration from another instance than the one a carried write was made for holds it blocked instance_changed until released, and a carried write whose record of how it is sent does not read is held blocked record_unread until released. A store that opens as it is, or a folder's store, is refused invalid. A set-aside that stopped part way is finished by running it again, and until then the store is refused store_damaged.

```text
marfa device set-aside [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device unsent

List each write the store holds that the server has not taken, with its kind, item and body, whatever build made the store.

For a store refused wrong_schema, whose writes only the build that made it can send. It changes nothing, and is refused reading_handle while another process holds the store's writer role.

```text
marfa device unsent [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device types

The item types the copy holds, read from it alone, the ones an app declares for it, and the server's.

```text
marfa device types [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device types list

Every one the copy holds, by id.

```text
marfa device types list [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device types served

Every one the server holds, read from it now, so a slice can be chosen before a first hydration. The copy is left as it is.

```text
marfa device types served [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device types get

One by id; a type inherits the fields of the types above it.

```text
marfa device types get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The id, such as `core.note`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device types declare

Declare the types this app saves, so a copy with no server checks what it queues against them and a hydration registers the ones the instance lacks, where the key may.

An app declares only the types under `app.`, its own hidden machinery; Marfa's own types need no declaring, and a visible type comes from a plugin. The call is the app's whole set, so it replaces every earlier declaration, and a set that names a type outside `app.`, or one id twice, is refused `invalid`.

```text
marfa device types declare [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--definitions <JSON>` | A type definition, or an array of them, as JSON. |
| `--file <PATH>` | A file holding the same. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device types declared

The declarations this copy holds, with the empty `fields` and the `version` a registration needs filled in.

```text
marfa device types declared [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edge-types

The edge types the copy holds, read from it alone, and the server's.

```text
marfa device edge-types [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edge-types list

Every one the copy holds, by id.

```text
marfa device edge-types list [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edge-types served

Every one the server holds, read from it now, so a slice can be chosen before a first hydration. The copy is left as it is.

```text
marfa device edge-types served [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edge-types get

One by id; a type inherits the fields of the types above it.

```text
marfa device edge-types get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The id, such as `core.note` or `parent-of`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges

Edges between items, each its own write.

```text
marfa device edges [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges get

One edge by id.

```text
marfa device edges get [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The edge id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges bulk-get

Many edges by id, each once and in the order named; an id the copy does not hold is left out.

```text
marfa device edges bulk-get [OPTIONS] <IDS>...
```

| Argument | Description |
| --- | --- |
| `<IDS>...` | The edge ids. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges list

The edges the copy holds from one item.

```text
marfa device edges list [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item the edges start from. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges to

The edges the copy holds to one item.

```text
marfa device edges to [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item the edges point at. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges create

Link two items, and queue the edge.

```text
marfa device edges create [OPTIONS] --from-id <ID> --to-id <ID> --type <TYPE>
```

| Option | Description |
| --- | --- |
| `--from-id <ID>` | The item the edge points from. |
| `--to-id <ID>` | The item the edge points to. |
| `--type <TYPE>` | The edge type. |
| `--properties <JSON>` | The edge's properties, as a JSON object. Default: `{}`. |
| `--id <ID>` | The id to mint it under. Omitted, the device mints one. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges check

Say whether `edges create` would refuse an edge now, from what the copy holds, and queue nothing. The server still judges an edge the copy finds nothing against.

```text
marfa device edges check [OPTIONS] --from-id <ID> --to-id <ID> --type <TYPE>
```

| Option | Description |
| --- | --- |
| `--from-id <ID>` | The item the edge points from. |
| `--to-id <ID>` | The item the edge points to. |
| `--type <TYPE>` | The edge type. |
| `--properties <JSON>` | The edge's properties, as a JSON object. Default: `{}`. |
| `--id <ID>` | The id it would be minted under. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges check-move

Say whether `edges update` would refuse moving one end of an edge now, from what the copy holds, and queue nothing. A move onto the end the edge holds already changes nothing. The server still judges a move the copy finds nothing against.

```text
marfa device edges check-move [OPTIONS] <--from-id <ID>|--to-id <ID>> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The edge id. |

| Option | Description |
| --- | --- |
| `--from-id <ID>` | Move the edge's from end to this item. |
| `--to-id <ID>` | Move the edge's to end to this item. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges update

Change an edge's properties, or move one of its ends. An edit that names no property and no new end queues no write.

```text
marfa device edges update [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The edge id. |

| Option | Description |
| --- | --- |
| `--properties <JSON>` | The properties to write, as a JSON object. Whole values. Default: `{}`. |
| `--version <VERSION>` | The version the edit was based on. Required, as on an item. |
| `--from-id <ID>` | Move the edge's from end to this item, where each to end holds one edge of its type. |
| `--to-id <ID>` | Move the edge's to end to this item, where each from end holds one edge of its type. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device edges delete

Drop an edge locally and queue the delete.

```text
marfa device edges delete [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The edge id. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device tags

Tags on an item, each its own write.

```text
marfa device tags [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device tags add

Put one tag on an item.

```text
marfa device tags add [OPTIONS] <ID> <TAG>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TAG>` | The tag. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device tags remove

Take one tag off an item.

```text
marfa device tags remove [OPTIONS] <ID> <TAG>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<TAG>` | The tag. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device tags replace

Write the item's tags whole, dropping any not named; none at all clears them.

```text
marfa device tags replace [OPTIONS] <ID> [TAGS]...
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `[TAGS]...` | The tags the item is to carry. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device extensions

An item's extension namespaces, each its own write.

```text
marfa device extensions [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device extensions write

Write one extension namespace.

```text
marfa device extensions write [OPTIONS] <ID> <NAMESPACE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<NAMESPACE>` | The extension namespace. |

| Option | Description |
| --- | --- |
| `--body <JSON>` | The namespace's contents, as a JSON object. Default: `{}`. |
| `--read-revision <REVISION>` | The namespace's `revision` as a read answered it, so the write is refused if the namespace changed since. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device extensions delete

Remove one extension namespace.

```text
marfa device extensions delete [OPTIONS] <ID> <NAMESPACE>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The item id. |
| `<NAMESPACE>` | The extension namespace. |

| Option | Description |
| --- | --- |
| `--read-revision <REVISION>` | The namespace's `revision` as a read answered it, so the delete is refused if the namespace changed since. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device blobs

Blobs' bytes: uploaded as queued writes, fetched when asked for and kept within a budget.

```text
marfa device blobs [OPTIONS] <COMMAND>
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device blobs put

Hold a file's bytes beside the store and queue their upload.

```text
marfa device blobs put [OPTIONS] <FILE>
```

| Argument | Description |
| --- | --- |
| `<FILE>` | The file to upload. |

| Option | Description |
| --- | --- |
| `--mime-type <MIME_TYPE>` | The MIME type to send them under; the default comes from the file's extension. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device blobs get

Print where a blob's bytes are held, fetching them first where the store does not hold them yet.

```text
marfa device blobs get [OPTIONS] <HASH>
```

| Argument | Description |
| --- | --- |
| `<HASH>` | The blob's hash, `sha256:<hex>`. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device blobs budget

Show or change how many bytes of fetched files the store keeps.

```text
marfa device blobs budget [OPTIONS] [VALUE]
```

| Argument | Description |
| --- | --- |
| `[VALUE]` | A byte count, `keep-all` to keep every file fetched, or `default` for the larger of 2 GiB and a tenth of the volume, held to what leaves a twentieth of the volume free and never below 256 MiB. Omit it to show the budget in force. Setting one also removes files to fit it, and reports the bytes removed. |

| Option | Description |
| --- | --- |
| `--trim` | Remove files larger than the budget, then the files read longest ago, until the budget holds, and report the bytes removed. |

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

### marfa device blobs fetch-kept

Fetch the files attached to items the store holds that it does not hold yet, smallest first, resuming any fetch that stopped part way.

Attached files stay on the device outside the budget while the item they are attached to is held, and so does the part of one a fetch left, which this resumes. Run it after `device hydrate` and after each `device catch-up`. It waits out a server that asks for a wait of a minute or less, and stops at the first file the disk has no room for, once the server cannot be reached, or once it asks for a longer wait. A file that fails otherwise is passed over. It reports the attached files not held and why. Ctrl-C stops it between two files or during a wait.

```text
marfa device blobs fetch-kept [OPTIONS]
```

Also accepts the options of `marfa device`: `--db <PATH>` and `--reader`.

## folders

Folders on this machine, a directory that holds a slice as files, and their settings on the server.

### marfa folders

```text
marfa folders [OPTIONS] <COMMAND>
```

### marfa folders add

Make a directory follow a folder, the `system.folder` that `folders create` makes. Needs read on `system.folder`. Warns on standard error, once, and goes on, if the directory is in iCloud Drive, a cloud service's synced location or a network file system, or if git tracks it.

```text
marfa folders add [OPTIONS] --folder <ID_OR_TITLE> <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. It is made if it is not there. |

| Option | Description |
| --- | --- |
| `--folder <ID_OR_TITLE>` | The folder to follow, by its `system.folder` ID, or by its title where exactly one folder the credential can read has that title. A value that is an ID is taken as one. |
| `--yes` | Confirm the first sync without asking, for scripts. Without it, the add says what the first sync will do and waits for a go-ahead. |

### marfa folders list

List the directories on this machine that follow a folder, as its registry holds them. The registry is the file MARFA_FOLDER_REGISTRY names, where it names one. With --json, each entry has `dir`, `folder`, `paused` (whether its sync is paused with `folders pause`), and where the registry records them, `store` and `root`. `root` is an opaque value that identifies the directory as it was opened: compare it for equality and do not parse it.

```text
marfa folders list [OPTIONS]
```

### marfa folders inventory

List the active folders in Marfa, each with its title and ID, to a credential that reads `system.folder`.

```text
marfa folders inventory [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--limit <LIMIT>` | How many at most. |
| `--cursor <CURSOR>` | The cursor the previous page answered with. |
| `--all` | Read every page, one after another, and print them as one answer. `--limit` is then the size of each page. |

### marfa folders directories

List a folder's immediate directories and their file counts.

Start at the top level or pass a listed path to `--under`. Each directory has a count of files directly inside it and a count that includes its subdirectories. The result also counts files at the requested level and in the whole folder. A key needs read access to `system.folder` and `in-folder`. Counts include only files the caller can read. A placement whose stored path no write would accept is left out of every count and reported as `unreadable_placements`.

With `--json`, the result has `folder_id`, `under`, `direct_files`, `total_files`, `unreadable_placements` and `directories`. Each directory has `path`, `direct_files`, `all_files` and `has_directories`.

```text
marfa folders directories [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The folder's `system.folder` ID. |

| Option | Description |
| --- | --- |
| `--under <PATH>` | A directory path from the folder's root, such as `notes/2026`. Use up to 1024 characters. A leading slash, backslash, NUL or `..` component is invalid. |

### marfa folders remove

Make a directory stop following its folder: its own state under `.marfa` goes, and its files stay as plain files. Empty administrative directories remain. Refused while writes wait, or while a change is left that no file here shows, which `folders conflicts` lists, except for a first sync still waiting to be confirmed, which this cancels, and except where another Marfa instance answers at the folder's server, which none of them can reach: the command then names each file holding a change the folder could not send, and how to send the changes there. Follows no symbolic link, and takes a path through one only where it is the path `folders list` shows. Where that path is gone, passes through a link, or holds state the registry does not show to be the directory's own, the directory is only taken off the list and nothing is deleted.

Each other folder here waits for the directory until its next full sync ends, then holds every file that is missing. Run the command again for a folder that it says may still wait, or for a directory removed earlier.

```text
marfa folders remove [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

### marfa folders status

Say where every file in the directory stands, from its own store, asking the server nothing, and whether the watch of the directory runs another build of marfa.

```text
marfa folders status [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

### marfa folders health

Read the server's latest reports from every sign-in and local copy. Receipt ages describe reports; they do not establish current reachability.

```text
marfa folders health [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The folder's `system.folder` id. |

### marfa folders withdraw

Withdraw one copy's status report from a folder, such as that of a copy removed from a machine while its server could not be reached. The folder's health and the instance's attention then leave it out. A key or app withdraws its own report of the copy; one that writes `system.folder`, or `--socket`, withdraws every sign-in's report of it. The answer's `remaining` counts the reports of the copy that other standing sign-ins still hold. Withdraw only a copy that is gone: a copy that a watch follows reports again at its next full pass, but a paused copy reports again only once it is resumed, a copy whose first sync waits only at its next `folders push`, and a copy stopped because its server was restored never does.

```text
marfa folders withdraw [OPTIONS] <ID> <COPY>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The folder's `system.folder` id. |
| `<COPY>` | The copy's `folder_store_id`, as `folders health` shows it. |

### marfa folders pause

Pause a directory's sync until `folders resume`. A watch, of one directory or of every one, skips a paused directory, and `folders push` and `folders pull` refuse it. The pause is kept in the directory's own state on this computer, so it lasts through a restart of the watch and of the computer, and nothing in the directory or in its saved state changes. A watch that holds the directory lets it go to this command. Pausing a directory that is paused changes nothing and says so.

```text
marfa folders pause [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

### marfa folders resume

Let a paused directory's sync go on. A watch picks the directory up again, and the next sync sends what changed in it and pulls what changed on the server, as a watch that starts again does; conflicts are handled as they are then. Resuming a directory that is not paused changes nothing and says so.

```text
marfa folders resume [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

### marfa folders confirm

Let a directory's first sync go, or what it holds back: a paused large removal, whose deletes are queued and whose files that items left elsewhere are taken away, or new files held for being more than the addition threshold lets in at once, which are queued as new items.

Without `--removals` or `--additions`, it answers whichever waits. Where both wait, it says what each would do and asks first. While the first sync waits, it lets only that go.

```text
marfa folders confirm [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

| Option | Description |
| --- | --- |
| `--removals` | Answer only the paused removal. Held new files stay held. |
| `--additions` | Answer only the held new files. A paused removal stays paused. |
| `--digest <DIGEST>` | The digest `folders status --json` gave in `to_confirm` for the removal or the new files, which are then all it answers. If the files that wait have changed since, nothing is confirmed. |
| `--yes` | Confirm both without asking, for scripts. Without it, a confirm where a removal and new files both wait asks at a terminal, and is refused with `--json` or anywhere else. |

### marfa folders restore

Cancel a paused large removal: files gone from the disk are written back, and items that left elsewhere are restored. Reads the directory first, so a file that is already back stays as it is. A file that moved to another folder on this machine, which has yet to take it, stays there. While part of the directory cannot be read, a missing file may be there, so it stays paused.

```text
marfa folders restore [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

### marfa folders hydrate

Pull what its folder's query needs into the directory's working copy. Where the server limits requests, waits and carries on as `folders push` does.

```text
marfa folders hydrate [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

### marfa folders scan

Read the directory and queue what has changed. Sends nothing.

```text
marfa folders scan [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

### marfa folders pull

Catch up with the server, then write what its folder's query matches out as files. Sends nothing. Where the server cannot be reached, writes the copy as the last catch-up left it, says why and exits 3; with no server named, writes that copy and says so. Refused where the server was found restored. Where the server limits requests, waits and carries on as `folders push` does.

```text
marfa folders pull [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

| Option | Description |
| --- | --- |
| `--no-catch-up` | Write the files this computer already holds, without asking the server what changed since: to lay files out quickly, or when the server is slow. Changes made elsewhere since the last catch-up are not in them. A server, where one is named, still supplies bytes the copy does not hold. |

### marfa folders push

Scan, drain, catch up, pull, and send the placements the pull queued: everything a directory does, once. Exits 3 where a write is left unsent or the catch-up failed, and 5 where the server refused the credential.

Where the server limits requests, says so on standard error, waits for as long as the server asks, to at most 300 seconds, and carries on until everything is done, with one report at the end. While it waits, another command or a watch can take the directory. After three tries in a row that get nothing through, it gives up, says what is left and exits 3.

```text
marfa folders push [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

| Option | Description |
| --- | --- |
| `--send-only` | Send what the directory holds and go no further: scan and drain, catch up with nothing and pull nothing, so no item's file is written into the directory or removed from it. A copy never hydrated hydrates first, which writes only the directory's store. A later push without this pulls what the server holds. Refused while the first sync waits to be confirmed. |
| `--confirm-additions` | Send every new file this push finds, however many, in place of holding a drop of more than the folder's `addition_threshold` for `folders confirm --additions`. For a script that no one is at; the decision is the script's. |

### marfa folders unmatched

List the files the directory keeps whose items its folder's query does not match, as the last pull left them, and with `--remove` take them away. A file goes only after a confirmation at a terminal or `--yes`, and only while its bytes are the ones the directory wrote (for a file made from a new file, the ones it last read) and no edit of it waits to be sent; any other is kept and said. The item stays in Marfa as it was, and the folder's placement of it ends, sent at the next push. Also lists, with why, the new files a directory whose folder's `outside_query` is `hold` holds because its query would not hold them; they have no item and are never taken away. Takes away no `held`, `outside` or `unreached` file. With `--remove`, a watch holding the directory lets it go while this runs, and this is refused if the process holding the directory does not let it go within 10 seconds. Use `--remove` to keep the item when removing its file. Deleting the file by hand can send the item to the bin.

```text
marfa folders unmatched [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

| Option | Description |
| --- | --- |
| `--remove` | Take the files away, after a confirmation. |
| `--yes` | Confirm the removal without asking, for scripts. Without it, a removal asks at a terminal, and is refused with `--json` or anywhere else. |

### marfa folders kept

List the files the directory keeps under a reserved name because a program might still write to them, and with `--discard` delete them. When a pull replaces or removes a file that a program holds open for writing, or one where Marfa cannot tell, it sets the old file aside under a name starting `.marfa-kept-`. Marfa deletes it once no program holds it, or, where it cannot tell, once it has been unchanged for 7 days. A file a program wrote to goes back to its path, and the next push sends what the program wrote; `--discard` puts such a file back too, in place of deleting it. One whose record Marfa could not read is deleted only while it holds the bytes Marfa set aside, and is listed still where it holds anything else. A discard that stopped part way leaves a record of the file it set aside, listed until Marfa proves that file gone from the directory it used; where it cannot, or cannot read the record, the list counts the file apart and says why, `--discard` leaves it, and `--forget` clears the record once Marfa can see that nothing is at its path. A file whose record names a place outside the directory is listed with no date, and Marfa, `--discard` and `--forget` leave it and its record as they are. The list also holds the text that `folders conflicts --use-item` kept, which only `--discard` deletes. With `--discard` or `--forget`, a watch holding the directory lets it go while this runs, and this is refused if the process holding the directory does not let it go within 10 seconds.

```text
marfa folders kept [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

| Option | Description |
| --- | --- |
| `--discard` | Delete the files, after a confirmation, whatever programs hold them. |
| `--forget <PATH>...` | Clear the records of stopped discards at these listed paths, after a confirmation. A path where a file still is keeps its record. No file is deleted. |
| `--yes` | Confirm without asking, for scripts. Without it, `--discard` and `--forget` ask at a terminal, and are refused with `--json` or anywhere else. |

### marfa folders held

List the files whose deletion the directory holds because Marfa cannot tell whether each was deleted, and settle them.

A file may have moved into another folder on this computer. Or its place cannot be read: it or a directory on its path became a symbolic link, or the volume it was on is not mounted there. Those files are listed by directory, sync again once they are back, and are let go if another folder on this computer has them. Once the volume is back, a file that is not on it counts as deleted, as anywhere in the folder. After a link, a file stays held until it is back or you settle it. No scan or pull deletes a held file's item or writes the file again.

With `--trash`, the delete of each named file's item is queued, checked against the version Marfa last read, and sent at the next push, after a confirmation at a terminal or `--yes`. The item goes to the bin on every device, and a file that is back later becomes a new item. A file that one other folder Marfa can read now holds keeps its item.

With `--keep`, each named file's item stays in Marfa as it is. A file whose place cannot be read keeps its place in the folder, here and on your other devices, and syncs here again once it is back. Until then, only this list names it, as kept. For any other file, the folder's binding and placement of it end, on every device; while the folder's query holds the item, a later pull writes the file again. With `--write-back` as well, the file is written again at once, unless another item's file is at its path or a symbolic link leads its path out of the folder.

A path where a file is now stays held and is left alone. A watch holding the directory lets it go while this runs.

```text
marfa folders held [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

| Option | Description |
| --- | --- |
| `--trash <PATH>...` | Trash the items of these held files, by their paths in the directory. A subdirectory means every held file beneath it, and `.` every held file. |
| `--keep <PATH>...` | Keep the items of these held files, by their paths in the directory. A subdirectory means every held file beneath it, and `.` every held file. |
| `--write-back` | Write each kept file again at once where the folder's query holds its item. A file whose path another item's file took stays held. |
| `--yes` | Confirm the trash without asking, for scripts. Without it, a trash asks at a terminal, and is refused with `--json` or anywhere else. |

### marfa folders conflicts

List what a directory holds back, and settle it: files in conflict, refused files and changes left without a file.

A file is in conflict when its item changed somewhere else too and Marfa can't keep both texts, as where the item's type requires its link. The item keeps the other text and the file keeps yours, and no change of the file is sent over the other text, until you choose.

With `--use-item`, each named file takes its item's text, as the server holds it now. Marfa first keeps the file's own text under a name that starts with `.marfa-kept-`. `folders kept` lists it, and it stays until you delete it with `folders kept --discard`.

Both options also take the path of a file in no conflict whose latest save was refused, as `folders status` shows it. `--use-file` sends it again as it is, once its item is out of the bin, unless Marfa refused it on this computer: then correct the file, or use `--use-item`.

The list also names each change that the server didn't take and that no file here shows, as when its file was deleted, moved to another folder or became another item. `--use-item` with its item's ID takes the change out of the directory and keeps a copy, which `folders kept` lists. `folders remove` refuses while one is left. Marfa can't send such a change again, since it could put an old draft over the item.

With `--use-file`, each named file's text replaces its item's. Only what you changed is sent. Where Marfa can't tell which version you edited, it sends everything the file shows. If the item changed after you listed the file, your text replaces that change too, and the item's versions keep it.

No other file changes. The command says why a file isn't settled, and exits 3 if one isn't or if a later push still has to finish one. A watch holding the directory lets it go while this runs.

```text
marfa folders conflicts [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory. |

| Option | Description |
| --- | --- |
| `--use-item <PATH>...` | Write its item's text to each of these files, by their paths in the directory, or take out a change left without a file, by its item's ID. A subdirectory means every file in conflict beneath it, and `.` every one and every change left. |
| `--use-file <PATH>...` | Send the text of each of these files to its item, by their paths in the directory. A subdirectory means every file in conflict beneath it, and `.` every one. |

### marfa folders forget

Forget a directory that other folders on this computer remember.

Confirm only when the directory is gone for good. If its volume is offline, mount it so Marfa can look for moved files. A held file whose hold also waits on other directories stays held, waiting on those. Forgetting the last directory a hold waits on lets the next sync decide the file again, which can send its item to the bin. The command leaves the folder registry unchanged. While the registry lists the directory, it changes nothing and exits 3: `folders remove` it first.

It matches the path as spelled, made absolute, without following symbolic links: name it as `folders held` or `folders status` shows it. A trailing slash makes no difference. It reports such paths that differ only in case.

It refuses a path where anything but an empty directory stands, such as a directory that holds files or cannot be read, since that may still be the folder. Files a computer leaves by itself, such as `.DS_Store`, do not count. Unmount the volume, or remove what is there or make it readable, first.

Without `--yes`, the command shows the affected folders and held files. It asks for confirmation at a terminal. With `--json` or outside a terminal, pass `--yes` to confirm.

A watch can hand a folder over while the command runs. If a folder cannot be read or claimed, is no longer listed at its path, or its store has changed or moved since the preview, or the registry listed the directory at the preview or lists it by then, or something stands there by then, the command names the folder in `not_changed` and exits 3. It releases only the held files the preview showed it would.

With `--json`, the result has `dir`, `listed` (whether the registry lists the directory, read again as the folders are changed), `folders` (each with `dir`, `folder` and `held`, each held file with `path`, `item`, `missing_since`, `reason` and `still_waits_on`, the other directories that keep it held, empty where the forget releases it), `not_read`, `alike` (directories remembered, or waited on by a held file, that differ only in case), `declined`, `forgotten` (each with `dir`, `folder`, `released`, `still_held`, each with `path` and `still_waits_on`, and `not_released`, held files shown as staying held that wait on nothing else by now, which stay held for another `folders forget` or `folders held`) and `not_changed`.

```text
marfa folders forget [OPTIONS] <DIR>
```

| Argument | Description |
| --- | --- |
| `<DIR>` | The directory the folders remember. |

| Option | Description |
| --- | --- |
| `--yes` | Forget it without asking, for scripts. |

### marfa folders create

Create a folder's settings on the server, as a `system.folder`. Needs write on `system.folder`.

```text
marfa folders create [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--file <PATH>` | A file holding the settings as a JSON object; `-` reads stdin. |
| `--body <JSON>` | The settings as a JSON object, inline. |
| `--title <TITLE>` | The folder's name. |
| `--query <JSON>` | Which items the folder holds, as a JSON object: `types`, `tier`, `state`, `filter` and `beneath`, an item ID or the path of one of the folder's own files, which the first sync replaces with its item's ID. |
| `--defaults <JSON>` | What a new file takes where it leaves a blank, as a JSON object: `type`, `tier`, `properties`, `tags` and `edges`. |
| `--include <PATTERN>` | A gitignore pattern for the paths the folder takes, repeatable; a dot-led path only where a pattern names it, and never a secret. |
| `--ignore <PATTERN>` | A gitignore pattern for the paths the folder leaves alone, repeatable; it wins over an include pattern. |
| `--first-placement <TYPE=DIR>` | Where a new item of a type made elsewhere first appears, as TYPE=DIR relative to the folder's root, repeatable. |
| `--removal-threshold <JSON>` | When a removal pauses, as a JSON object: past both `files` and `fraction`, or past `ceiling` alone. |
| `--full-pass-interval-seconds <SECONDS>` | Seconds between the watch's passes that read every file in the folder, from 60 to 86400; unset is 600. |
| `--addition-threshold <JSON>` | When new files pause, as a JSON object: `files` and `fraction`. |
| `--outside-query <MODE>` | What the folder does with a new file that its query would not hold: `send` makes it an item and keeps it flagged unmatched, `hold` leaves it on disk, not sent and with no item, until it matches or this is `send`. A file that already has an item is not affected; unset is `send`. One of `send`, `hold`. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa folders update

Change a folder's settings on the server, each named one replaced whole. Omitted settings stay. Every accepted change removes stored properties the current folder type does not declare, including with --file or --body.

```text
marfa folders update [OPTIONS] --version <VERSION> <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The folder's `system.folder` id. |

| Option | Description |
| --- | --- |
| `--version <VERSION>` | The version the change was based on. |
| `--file <PATH>` | A file holding the settings as a JSON object; `-` reads stdin. |
| `--body <JSON>` | The settings as a JSON object, inline. |
| `--title <TITLE>` | The folder's name. |
| `--query <JSON>` | Which items the folder holds, as a JSON object: `types`, `tier`, `state`, `filter` and `beneath`, an item ID or the path of one of the folder's own files, which the first sync replaces with its item's ID. |
| `--defaults <JSON>` | What a new file takes where it leaves a blank, as a JSON object: `type`, `tier`, `properties`, `tags` and `edges`. |
| `--include <PATTERN>` | A gitignore pattern for the paths the folder takes, repeatable; a dot-led path only where a pattern names it, and never a secret. |
| `--ignore <PATTERN>` | A gitignore pattern for the paths the folder leaves alone, repeatable; it wins over an include pattern. |
| `--first-placement <TYPE=DIR>` | Where a new item of a type made elsewhere first appears, as TYPE=DIR relative to the folder's root, repeatable. |
| `--removal-threshold <JSON>` | When a removal pauses, as a JSON object: past both `files` and `fraction`, or past `ceiling` alone. |
| `--full-pass-interval-seconds <SECONDS>` | Seconds between the watch's passes that read every file in the folder, from 60 to 86400; unset is 600. |
| `--addition-threshold <JSON>` | When new files pause, as a JSON object: `files` and `fraction`. |
| `--outside-query <MODE>` | What the folder does with a new file that its query would not hold: `send` makes it an item and keeps it flagged unmatched, `hold` leaves it on disk, not sent and with no item, until it matches or this is `send`. A file that already has an item is not affected; unset is `send`. One of `send`, `hold`. |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa folders revoke

Retire a folder's settings on the server. A revoked folder does not change.

```text
marfa folders revoke [OPTIONS] <ID>
```

| Argument | Description |
| --- | --- |
| `<ID>` | The folder's `system.folder` id. |

| Option | Description |
| --- | --- |
| `--idempotency-key <KEY>` | Sent as `Idempotency-Key`, so a repeat is answered from the record rather than written twice. |

### marfa folders watch

Watch a directory and keep it in step, or every directory on this machine. Warns on standard error, once per directory, and goes on, if a directory is in iCloud Drive, a cloud service's synced location or a network file system. `SIGTERM` stops it as Ctrl-C does, and it then exits 0, so a service manager that stopped it does not start it again. A command that works a directory the watch holds, such as `folders confirm`, asks for it: the watch lets it go at the end of the step of its pass under way, and takes it back once the command ends.

```text
marfa folders watch [OPTIONS] [DIR]
```

| Argument | Description |
| --- | --- |
| `[DIR]` | The directory to watch, recursively. Without one, the command watches every directory the folder registry lists, in one process. Each directory uses the server its copy came from, and each line names its directory. A directory added or removed while the watch runs joins or leaves it. A directory that can't be watched is reported once and tried again. A directory whose sign-in ended is reported once as `signed_out` and is not tried again with that sign-in; it is watched once `marfa login` or `marfa keys keep` keeps a new credential, and the other directories go on. A watch of one directory ends with exit status 5 when its sign-in ends. Either way the watch keeps a record of its directories in `folder-watch.json` beside the registry, for other programs on the machine to read. |

| Option | Description |
| --- | --- |
| `--for-seconds <SECONDS>` | Stop after this long. Unset, it runs until interrupted. |
| `--log <FILE>` | Write what the watch prints, and its errors, to this file in place of the terminal. A file of 1 MiB or more is moved to the same name with `.1` added, replacing the one there, when the watch starts and as it runs. `folders autostart` runs the watch with it. When Ctrl-C or `SIGTERM` stops the watch, the last line written names the signal and the time, and the process that sent it where the system reports one. |
| `--key-file <FILE>` | A file that holds `MARFA_API_URL` and `MARFA_API_KEY` lines, which only you can read (mode 600), for a watch that runs with nobody signed in to unlock the keychain. The watch uses it for the directories that name that server and reads the keychain for none, so a directory of another server is reported as having no credential. Keep the file outside every directory. `folders autostart on --key-file` runs the watch with it. |
| `--exit-on-new-build` | End with exit status 3 once a new build of marfa is installed at the path the watch was started by, after the passes under way finish, so that a service manager starts the new build. A link moved to another build counts, as does a file replaced in place. `folders autostart` runs the watch with it. Without it, the watch says once that a new build is installed and goes on. Either way, a path that leads to no file, or to one that does not say its version, is said once, and the watch goes on. |

### marfa folders autostart

Sync every directory from login, in your own account: a launchd agent on macOS or a systemd user unit on Linux runs `folders watch` with no directory. Supported on macOS and Linux.

```text
marfa folders autostart [OPTIONS] <COMMAND>
```

### marfa folders autostart on

Sync every folder from login, and start now: writes a launchd agent on macOS or a systemd user unit on Linux, in your own account, that runs `folders watch` with no directory by this binary's path. It holds no credential and no server: each folder uses the server its copy came from and the credential the keychain keeps for it. Run again, it changes nothing unless the agent would differ, as one written by an earlier build does, or the copy of `marfa` that launchd starts is missing or broken. The watch runs at a lower CPU priority, and on Linux at a lower I/O priority too, so it gives way to foreground work but keeps working when every core is busy. Once a new build is installed at the binary's path, as an upgrade does, the watch ends after the passes under way finish and the service manager starts the new build.

The watch writes to its log, `folder-watch.log` beside the folder registry. An error it makes before it opens the log goes, on macOS, to `folder-watch.launchd.log` beside it, which the agent names for the watch's output, and on Linux to the user journal (`journalctl --user -u marfa-folder-watch.service`).

The watch reports as a command run from this shell does: the telemetry settings set here (`OTEL_SDK_DISABLED` and the `OTEL_*` settings that `marfa` reads) are written to `folder-watch.env` beside the folder registry, a file only you can read, and the agent names that file and holds none of them. Run again, it makes the file match the settings set then, and removes it where none is. It says which settings it carried, by name.

With `--key-file` the agent runs the watch with that file in place of the keychain, for a machine where nobody signs in to unlock it. The agent holds the file's path and never what is in it.

When macOS may be asking about the watch's access to a folder, or refuses it, the command says so and how to allow it. At a terminal it waits up to two minutes for the folder to open, and Control-C ends the wait.

```text
marfa folders autostart on [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--key-file <FILE>` | A file that holds `MARFA_API_URL` and `MARFA_API_KEY` lines, which only you can read (mode 600) and which lies outside every folder. The agent uses it for the folders that name that server and reads the keychain for none. A key limited to the types the folder carries is the intended use. Without this option the agent uses the keychain. |

### marfa folders autostart off

Stop syncing folders from login: stops the watch and removes the agent. Run again, it changes nothing.

```text
marfa folders autostart off [OPTIONS]
```

### marfa folders autostart status

Say whether folders sync from login: whether the agent is installed and running, whether it differs from what `on` would write now, the binary it runs, where it logs (on macOS, also the file the installed agent names for what the watch prints before it opens its log, or that it names none), and what the watch's record says of each folder. Asks no server and needs no credential.

```text
marfa folders autostart status [OPTIONS]
```

## docs

Read Marfa's public docs: search them, list their pages, or print one.

### marfa docs

Reads the docs site at https://docs.marfa.so, or at the address in MARFA_DOCS_URL. It needs no server, store or key, and sends no credential.

A page is its path on the site. `build/files`, `/build/files`, `build/files.md` and `https://docs.marfa.so/build/files` name the same page. `search`, `topics` and `help` are commands, so a page with one of those names takes a leading slash, such as `/search`.

`--url` and `--key` name a Marfa server, so this command refuses them.

```text
marfa docs [OPTIONS] [PAGE]
marfa docs <COMMAND>
```

| Argument | Description |
| --- | --- |
| `[PAGE]` | The page to print, as Markdown: its path on the docs site, or its address. |

| Option | Description |
| --- | --- |
| `--section <HEADING>` | Print only the section under this heading, with the sections inside it: the heading's text, or its anchor such as `use-another-keychain-file`. An unknown heading is refused with the page's headings listed. |

Examples:

```text
marfa docs search "restore an archive" --limit 5
marfa docs topics
marfa docs build/files
marfa docs reference/cli --section "Use another keychain file"
```

### marfa docs search

Search the docs, best match first: each page's title, address and a snippet.

```text
marfa docs search [OPTIONS] <QUERY>
```

| Argument | Description |
| --- | --- |
| `<QUERY>` | What to look for. |

| Option | Description |
| --- | --- |
| `--limit <N>` | How many pages at most, 1 to 50. Unset takes the site's own default. |

### marfa docs topics

Every docs page: its title, address and description.

```text
marfa docs topics [OPTIONS]
```

## server

A server on this machine, run natively or in Docker: install it, upgrade it, see how it is and take it down.

### marfa server

```text
marfa server [OPTIONS] <COMMAND>
```

### marfa server install

Set up a server on this machine and print the link that claims it.

The server runs as a service of this machine, without Docker: a launchd agent on a Mac, and a systemd service on Linux (in your own account, or as the `marfa` account when root runs this). Use `--docker` to run the release's image in Docker instead.

It writes two settings files into `--dir`, makes the server's two secrets once and keeps them in `marfa.env`, which only you can read, starts the service, and prints the one-time setup link. It never prints a secret. Running it again changes only what is not already as asked, and never a secret or the runtime.

It asks how the server is reached, because that decides which caller address the server believes and the address people sign in at. Every question has a flag, and `--yes` or a non-terminal answers none: the flag or the default is used.

```text
marfa server install [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--dir <PATH>` | The folder the install lives in. The default is `marfa-server` in your home directory, and `/var/lib/marfa-server` for root on Linux. |
| `--name <NAME>` | What this install is called: the service, the container and the data volume are named from it. The default is `marfa`. |
| `--docker` | Run the server in Docker, from the release's image, in place of as a service of this machine. Needs Docker with Compose. An install keeps its runtime: to change it, export the data and restore it into a new install. |
| `--release <VERSION>` | The release of the image to run, such as `0.0.22`, for `--docker`. The default is this binary's own version, and for a server already installed, the release it is on: another release is refused, and `marfa server upgrade` moves the install. A native server runs the release installed beside this `marfa`. |
| `--access <ACCESS>` | How the server is reached. Asked when not given. `local`: only this machine, at `http://localhost`. `tailscale`: your tailnet, through Tailscale Serve, at this machine's `ts.net` name. `cloudflare`: a Cloudflare Tunnel on this machine, at your own address. `proxy`: another proxy on this machine, such as Caddy or nginx, at your own address. One of `local`, `tailscale`, `cloudflare`, `proxy`. |
| `--address <URL>` | The address devices sign in at, such as `https://marfa.example.com`. Needed for `cloudflare` and `proxy`; `tailscale` reads it from Tailscale. The server holds it, and a link to set up the server is at it. A run that gives neither this nor a different `--access` leaves an address the server already holds, and says so; `--access local` clears it. |
| `--port <PORT>` | The port on this machine's loopback address. The default is 8600, or the next free port. |
| `--https-port <PORT>` | The port Tailscale serves on, for `--access tailscale`. The default is 443. |
| `--external-settings` | The server's settings file, `marfa.env` in `--dir`, is written by something else, such as a secrets manager. This command then never makes or changes it: it checks that it holds the secrets and the proxy setting this install needs, and says what is missing. It reads a quoted value the way Docker Compose reads it. |
| `--autostart` | Start the server when you log in (on a Mac) or when the machine starts (on Linux). The default; a Docker install on Linux relies on Docker starting at boot. |
| `--no-autostart` | Do not start the server at login or at boot. `marfa server start` starts it. |
| `--wait-seconds <SECONDS>` | How long to wait for the server to answer, in seconds. The wait begins again whenever the server's log shows its database upgrade further on, which it does about every 10 seconds, so give more than that. Default: `120`. |
| `-y, --yes` | Ask nothing: use the flags and the defaults. |

### marfa server upgrade

Move the server to another release, newer or older.

A native server moves to the release of the `marfa-server` installed beside this `marfa`. A Docker install moves to the release you name with `--release`, or to this binary's own. This is the only command that changes the release an install is on: `install`, `start` and `restart` keep it there. A native install is on the release that last served its database, and a Docker install on the image `.env` names.

A release opens the database of any earlier release from 0.0.86 on, except one that 0.0.88 wrote, and upgrades it in place. When the database holds rows, the release first keeps a copy beside it as `marfa.db.before-upgrade`. An earlier release does not open a database a later release upgraded, so to go back, restore that copy. This command first asks the release it moves to, newer or older, whether it opens the install's database and settings, and changes nothing when it does not. When the programs the service runs were already replaced, it puts back the programs that last ran on the install, which its service keeps, and otherwise the error says how to put that release back. A release that could not be asked is started. When a native release then refuses the database, its service puts back the programs that last ran on the install and starts them, and a Docker install starts its earlier release again. The way to move is then to export, make a new install of the other release and restore the archive there.

To go back to an earlier release, install it the way you installed marfa and run this command with its `marfa`, or with `--release` for Docker.

`marfa update start` has the server update itself to a release it found, with the same checks. This command moves an install to a release you have installed yourself.

```text
marfa server upgrade [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--dir <PATH>` | The folder the install lives in. The default is `marfa-server` in your home directory, and `/var/lib/marfa-server` for root on Linux. |
| `--release <VERSION>` | The release to move to, newer or older, for a Docker install. The default is this binary's own version. A native server moves to the release installed beside this `marfa`. |
| `--wait-seconds <SECONDS>` | How long to wait for the server to answer, in seconds. The wait begins again whenever the server's log shows its database upgrade further on, which it does about every 10 seconds, so give more than that. Default: `120`. |

### marfa server status

Whether the server runs, its release and address, and whether it is claimed.

It says what the server's `/health` answers: healthy, or degraded or down with the components at fault, such as a disk with too little room. It says "not answering" only when the server gave no answer. It also says when the server keeps no backups, and how to set one. When the server is not answering, it shows the end of its log.

It exits 0 whenever it can say how the server is, a stopped, degraded or silent server included: `--json` has `running`, `answering`, `healthy`, `health` and `backups` for a script to read. It exits non-zero only when the command itself fails, such as for a folder with no install.

```text
marfa server status [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--dir <PATH>` | The folder the install lives in. The default is `marfa-server` in your home directory, and `/var/lib/marfa-server` for root on Linux. |

### marfa server start

Start the server, if it is not running.

A native install stays on the release that last served its database. A `marfa` of another release is refused, and so is a start after the programs the service runs were replaced in place, as Homebrew and the install script do, while an earlier release ran or after it stopped. `marfa server upgrade` moves the install. A `marfa` of the same release at another path is named there while the program the service runs is still in place; once that program is gone, `marfa server upgrade` names the new one.

On a Mac with a Docker install, this starts Docker's engine first if it is down: it is what the login agent runs.

```text
marfa server start [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--dir <PATH>` | The folder the install lives in. The default is `marfa-server` in your home directory, and `/var/lib/marfa-server` for root on Linux. |
| `--wait-seconds <SECONDS>` | How long to wait for Docker's engine and then the server, in seconds. The wait begins again whenever the server's log shows its database upgrade further on, which it does about every 10 seconds, so give more than that. Default: `120`. |

### marfa server stop

Stop the server, keeping the service, its data and its settings.

It returns once the server has ended. A server that goes on running after that wait is an error that names its process ID.

```text
marfa server stop [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--dir <PATH>` | The folder the install lives in. The default is `marfa-server` in your home directory, and `/var/lib/marfa-server` for root on Linux. |

### marfa server restart

Stop the server and start it again, so that it reads `marfa.env` anew.

It does what `stop` and then `start` do, and prints what each prints. It exits as `start` does, so a server that did not come back healthy is an error here too. A `marfa` that `start` refuses is refused before the server is stopped.

```text
marfa server restart [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--dir <PATH>` | The folder the install lives in. The default is `marfa-server` in your home directory, and `/var/lib/marfa-server` for root on Linux. |
| `--wait-seconds <SECONDS>` | How long to wait for Docker's engine and then the server, in seconds. The wait begins again whenever the server's log shows its database upgrade further on, which it does about every 10 seconds, so give more than that. Default: `120`. |

### marfa server run

Run the server in the foreground. This is what the service runs.

It starts the `marfa-server` of the same release as this `marfa`, with the settings in `--dir` (the data below it, and the port from `.env`); without `--dir` it uses the settings in its own environment, as the container does. It passes a stop on to the server and ends with its status. On a Mac it keeps the server's output in `~/Library/Logs/Marfa`.

With `--dir`, once the server has named its release beside the database, it keeps each program of the release that ran beside it as `.<program>.ran.<name>`, where `<name>` is the install's name, except where Homebrew installed them or the folder cannot be written. When a later release refuses the database, it puts those programs back and exits with status 75, so the service starts them, when they are of the release that last ran on the database, that release is not its own, no self-update is under way and they open the database. Otherwise a server that refuses its database is not started again: this command says so and waits until it is stopped.

After a self-update, this command tries the new `marfa-server` before the new `marfa` takes its place. It counts each start of the new release that ends before the release settles, and does not count one that a stop ended. After two such starts, or when the new release refuses its database, it puts the old release back when that release can still open the database, and otherwise keeps the new one. `marfa update status` shows what happened.

```text
marfa server run [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--dir <PATH>` | The folder the install lives in. The default is `marfa-server` in your home directory, and `/var/lib/marfa-server` for root on Linux. |
| `--check` | Check that this `marfa` can run the install, with the `marfa-server` beside it, and end without starting the server. A self-update runs this with the new release's `marfa` before it swaps the programs. |

### marfa server uninstall

Remove the service, keeping its data and settings.

The data, the settings and the secrets stay, so `install` brings the same server back. `--delete-data` removes the data folder (or the Docker volume) and `marfa.env` too.

When the folder is gone, or holds no install, it removes only the service that the folder's server left behind. At a terminal it asks first. If the folder is on a disk that isn't connected, connect it instead.

```text
marfa server uninstall [OPTIONS]
```

| Option | Description |
| --- | --- |
| `--dir <PATH>` | The folder the install lives in. The default is `marfa-server` in your home directory, and `/var/lib/marfa-server` for root on Linux. |
| `--name <NAME>` | What the install is called. Needed only when its folder is gone, or holds no install, and it was installed with `--name`. The default is `marfa`. |
| `--delete-data` | Also delete the data and the settings. This cannot be undone. |
| `-y, --yes` | Ask nothing, even before `--delete-data`. |
