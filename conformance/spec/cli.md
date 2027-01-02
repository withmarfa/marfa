# The command line

The CLI is the `marfa` program. This chapter holds what only it does. A folder command's rules sit in the `folder-` chapters with the folder behavior they belong to.

## Profiles

A profile is a section of `profiles.toml`, a file a person writes by hand, that names a server and where its key comes from. It is not the owner's profile (`GLOSSARY.md`).

### `cli/profile-file-place`

The CLI MUST read profiles from `Library/Application Support/Marfa/profiles.toml` under `HOME` on macOS, and elsewhere from `marfa/profiles.toml` under `XDG_CONFIG_HOME`, or under `HOME/.config` where `XDG_CONFIG_HOME` is not set.

**Tests:** `cli/profiles.test.ts › takes the server and key from --profile, reading none of the variables`.

### `cli/profile-flag-first`

When `--profile NAME` is given, the CLI MUST take the server and the key from that profile and read none of `MARFA_API_URL`, `MARFA_API_KEY` and `MARFA_PROFILE`.

**Reason:** a profile named on the command line is the most specific choice, and a variable exported for another server must neither redirect it nor lend it a key.

**Tests:** `cli/profiles.test.ts › takes the server and key from --profile, reading none of the variables`.

### `cli/profile-flag-alone`

If `--profile` is given with `--url` or `--key`, then the CLI MUST exit 2 with `usage` and send no request.

**Tests:** `cli/profiles.test.ts › refuses --profile beside --url or --key`.

### `cli/profile-env-below-flags`

When `--url` or `--key` is given, the CLI MUST NOT read `MARFA_PROFILE`.

**Tests:** `cli/profiles.test.ts › reads no MARFA_PROFILE beside --url or --key`.

### `cli/profile-env-alone`

If `MARFA_PROFILE` is set beside a `MARFA_API_URL` or `MARFA_API_KEY` that is not empty, and none of `--profile`, `--url` and `--key` is given, then the CLI MUST exit 2 with `usage` and send no request.

**Reason:** any reading of the two together either sends one server's key to the other or picks a server the person did not mean.

**Tests:** `cli/profiles.test.ts › refuses MARFA_PROFILE beside MARFA_API_URL or MARFA_API_KEY, sending nothing`.

### `cli/profile-key-own-server`

The CLI MUST NOT send a profile's key to any server but the one the profile names.

**Tests:** `cli/profiles.test.ts › takes the server and key from --profile, reading none of the variables`, `› refuses MARFA_PROFILE beside MARFA_API_URL or MARFA_API_KEY, sending nothing`.

### `cli/profile-no-other-key`

While a profile names the server, the CLI MUST NOT send that server any key but the profile's.

**Tests:** `cli/profiles.test.ts › sends a profile's server no key but the profile's`.

### `cli/profile-key-command-key`

When a profile's key command exits 0 having printed one line, the CLI MUST send that line, without the white space around it, as the profile's key.

**Tests:** `cli/profiles.test.ts › takes the server and key from --profile, reading none of the variables`.

### `cli/profile-key-command-argv`

When the CLI runs a profile's key command, the CLI MUST run the program and arguments the profile lists, without a shell.

**Reason:** a shell would read quotes, variables and separators in the arguments, so a value meant literally would run as a command.

**Tests:** `cli/profiles.test.ts › runs the key command once in a run, as an argument list without a shell, with no standard input`.

### `cli/profile-key-command-stdin`

When the CLI runs a profile's key command, the CLI MUST give it no standard input.

**Reason:** the CLI's standard input can carry a body or a key meant for the command the person ran.

**Tests:** `cli/profiles.test.ts › runs the key command once in a run, as an argument list without a shell, with no standard input`.

### `cli/profile-key-command-once`

The CLI MUST run a profile's key command at most once in a run.

**Reason:** a key command can ask the person to approve it, and a run sends many requests.

**Tests:** `cli/profiles.test.ts › runs the key command once in a run, as an argument list without a shell, with no standard input`.

### `cli/profile-key-command-failed`

If a profile's key command cannot be started, exits other than 0, is ended by a signal, stops or starts a program that stops, as reading from or writing to the terminal makes it, prints nothing, prints more than one line, prints more than 16 KiB or prints text that is not UTF-8, then the CLI MUST exit 5 with `key_command` and send no request that carries a key.

**Reason:** the key command runs in a process group of its own, so a terminal that it, or a program it starts, reads or writes stops that process with `SIGTTIN` or `SIGTTOU`, and no one is there to continue it. A shell running a pipeline waits on a stopped program for ever.

**Tests:** `cli/profiles.test.ts › refuses a key command that fails with key_command and exit 5, sending nothing and showing none of its output`.

### `cli/profile-key-command-names`

If the CLI refuses a profile's key command, then the CLI MUST name the profile and the program in the message.

**Tests:** `cli/profiles.test.ts › refuses a key command that fails with key_command and exit 5, sending nothing and showing none of its output`.

### `cli/profile-key-command-quiet`

If the CLI refuses a profile's key command, then the CLI MUST NOT print anything the command printed on its standard output.

**Reason:** what a failing key command printed may be the key, or part of it.

**Tests:** `cli/profiles.test.ts › refuses a key command that fails with key_command and exit 5, sending nothing and showing none of its output`.

### `cli/profile-file-writable`

If the profile file, or the folder that holds it, can be written by anyone but its owner, through its group or other mode bits or, on macOS, through an allow entry of its access control list, then the CLI MUST exit 2 with `usage` and print nothing the file holds.

**Reason:** whoever can change the file can name a key command, which the CLI runs as the person.

**Tests:** `cli/profiles.test.ts › refuses a profile file or folder others can write, or a field it does not know, never showing what the file holds`.

### `cli/profile-unknown-field`

If a profile in the file holds a field the CLI does not know, then the CLI MUST exit 2 with `usage` and print no value from the file.

**Reason:** a misspelled `key_command` would otherwise leave the profile taking its key from the keychain unseen.

**Tests:** `cli/profiles.test.ts › refuses a profile file or folder others can write, or a field it does not know, never showing what the file holds`.

### `cli/command-write-line`

When a command is about to send a server, with a key or without one, or the private socket that `--socket` names, the first request in its run that can change data, the CLI MUST first print `marfa: writing to <origin>` on standard error as one plain line, with `unix:<path>` as the origin of the socket, followed by ` (profile <name>)` where a profile named that server.

**Reason:** a person or an agent with a test server and a real one sees which one a write goes to before it is made.

**Tests:** `cli/profiles.test.ts › names the server and profile on stderr before the first write, under --json too, and nothing for a read`.

### `cli/command-read-no-line`

When a command sends a server only requests that change no data, including a read sent as `POST` and each step of signing in (registering the client, asking for a device code, asking for a token, refreshing it and revoking it), the CLI MUST NOT print `marfa: writing to`.

**Reason:** signing in changes no data the server holds, so the line would warn of a write that is not made.

**Tests:** `cli/profiles.test.ts › names the server and profile on stderr before the first write, under --json too, and nothing for a read`, `cli/login.test.ts › signs in with a device code approved in a browser session, and the token reaches the data plane`.

### `cli/command-json-refusal-last`

While `--json` is given, if a command is refused, then the CLI MUST print the refusal as one JSON object on the last line of standard error, after any plain line such as a warning or the line of `cli/command-write-line`.

**Tests:** `cli/profiles.test.ts › names the server and profile on stderr before the first write, under --json too, and nothing for a read`.

### `cli/command-json-refusal-members`

While `--json` is given, if a command is refused, then the CLI MUST give the refusal object an `exit` member and an `error` member holding `code`, `message`, `server`, `local` and `retry_after_seconds`.

**Tests:** `cli/exits.test.ts › leaves by 1 when the server refuses, carrying the server's answer`, `› names no server in a refusal the working copy made itself, and the code it gave it`.

### `cli/command-json-server-answered`

If a server answered the request a command is refused for, then the CLI MUST give the refusal's `server` member the answer's `status`, `code` and `details` as the server sent them, whatever code the CLI names the refusal by.

**Reason:** a script reads `server` to learn what the server said, such as the `401` behind a `copy_expired` or an `unauthorized` that ended a watch, and the member holds only what a server sent.

**Tests:** `cli/exits.test.ts › leaves by 1 when the server refuses, carrying the server's answer`, `› reports a server's refusal to a device command in server, with no local code`, `› carries the server's own 401 beside the copy_expired a refused key ends a hydration with`, `device/refusal-answers.test.ts › names the answer behind a copy a hydration expired, with the details the server sent`.

### `cli/command-json-server-null`

If a command is refused without a server having answered the request, then the CLI MUST set the refusal's `server` member to `null`.

**Reason:** a refusal the working copy makes itself says nothing of the server, and a script that read a status from it would conclude the server was asked.

**Tests:** `cli/exits.test.ts › names no server in a refusal the working copy made itself, and the code it gave it`.

### `cli/command-json-local-code`

If the working copy names a refusal by a code that no server sent for it, then the CLI MUST give the refusal's `local` member that `code` and its `details`.

**Reason:** the code says why the copy refused, such as `not_held` for an item outside it, or `credential_refused` for a watch that stopped after the server refused its key, and has no place in `server`, which holds only a server's words.

**Tests:** `cli/exits.test.ts › names no server in a refusal the working copy made itself, and the code it gave it`.

### `cli/command-json-local-null`

If a refusal carries no code of the working copy's own beyond the code a server sent, then the CLI MUST set the refusal's `local` member to `null`.

**Tests:** `cli/exits.test.ts › reports a server's refusal to a device command in server, with no local code`.

### `cli/profile-socket-refused`

If `--profile`, or a `MARFA_PROFILE` that is not empty, is given with `--socket`, then the CLI MUST exit 2 with `usage`.

**Tests:** `cli/profiles.test.ts › refuses --profile and MARFA_PROFILE beside --socket, and --profile on server commands`.

### `cli/profile-server-command-refused`

If a `marfa server` command is given `--profile`, then the CLI MUST exit 2 with `usage`.

**Reason:** the command runs Docker on this machine and contacts no Marfa server, so a person who gave a profile would believe it was used.

**Tests:** `cli/profiles.test.ts › refuses --profile and MARFA_PROFILE beside --socket, and --profile on server commands`.

### `cli/profile-keychain-commands`

Where a profile has a key command, if `login` without `--print-token`, `logout`, `keys keep` or `keys forget` is given that profile, then the CLI MUST exit 2 with `usage`.

**Reason:** the profile never reads the keychain, so the command would change nothing the profile uses.

**Tests:** `cli/profiles.test.ts › refuses keychain commands for a profile whose key comes from a key command`.

### `cli/whoami-profile`

When `whoami` runs with a profile, the CLI MUST report the profile's name as `profile`.

**Tests:** `cli/profiles.test.ts › takes the server and key from --profile, reading none of the variables`.

### `cli/whoami-key-command`

When `whoami` runs with a profile that has a key command, the CLI MUST report `key_command` as the credential's `from`.

**Tests:** `cli/profiles.test.ts › takes the server and key from --profile, reading none of the variables`.

## The current server

The CLI keeps a current server for a command that names no server with `--profile`, `--url`, `MARFA_API_URL` or a key.

### `cli/command-current-server-set`

When `login` keeps a sign-in or `keys keep` keeps a key, the CLI MUST make the server it was kept for the current server.

**Tests:** `device/credential-locks.test.ts › makes a server current when login keeps its sign-in and when keys keep keeps its key`.

### `cli/command-current-server-only-set`

The CLI MUST NOT make a server the current server unless `login` keeps a sign-in for it or `keys keep` keeps a key for it.

**Reason:** a sign-in is renewed without the person asking, as by a folder watch that runs for days, and a renewal that moved the current server would send their next command to a server they did not choose.

**Tests:** `device/credential-locks.test.ts › leaves the current server as it was when it renews a sign-in for another, and sets none where none was`.

## The server the CLI talks to

The CLI is built for one contract version, the version of the document it was generated from, and every answer names the contract it speaks in `X-Marfa-Contract` (`instance/contract-header`).

### `cli/command-contract-mismatch`

If an answer to a command other than `status` and `whoami` names a contract other than the one the CLI was built for, then the CLI MUST refuse it `contract_mismatch` with exit 1.

**Reason:** a body shaped for another contract may be shaped and sized in ways the CLI cannot read. `status` and `whoami` exist to say which contract a server speaks, so they report it and exit 0 (`cli/status-other-contract`, `cli/whoami-other-contract`).

**Tests:** `device/contract.test.ts › refuses an answer on another contract rather than reading it`, `› refuses contract_mismatch from every command but status and whoami`, `› refuses an event stream on another contract, and reads one on its own`, `› reads every door on its own contract, so the refusal above is the contract's`, `› names an invocation for every command in the table, and nothing else`, `› drives every command the binary has, or says why not`, `device/contract.test.ts › refuses a content response on another contract from a bound folder push`, `› holds item summaries to the contract through its private socket`, `› holds both app narrowing responses to the contract through its private socket`, `› holds every owner passkey command to the contract through its private socket`, `› holds every backup command to the contract through its private socket`, `› holds profile update to the contract through its private socket`, `› holds profile update to the contract through its ordinary credential`, `› holds the profile avatar upload to the contract through its ordinary credential`, `› holds the profile avatar upload to the contract through its private socket`, `› holds every bin command to the contract through its private socket`, `› holds folder inventory to the contract through its private socket`, `› holds attention to the contract through its private socket`, `› holds the clock confirmation to the contract through its private socket`.

### `cli/command-mismatch-prints-nothing`

When the CLI refuses an answer for its contract, the CLI MUST print nothing of the answer.

**Tests:** `device/contract.test.ts › refuses an answer on another contract rather than reading it`, `› refuses contract_mismatch from every command but status and whoami`, `› holds item summaries to the contract through its private socket`, `› holds every owner passkey command to the contract through its private socket`, `› holds every backup command to the contract through its private socket`, `› holds profile update to the contract through its private socket`, `› holds profile update to the contract through its ordinary credential`, `› holds the profile avatar upload to the contract through its ordinary credential`, `› holds the profile avatar upload to the contract through its private socket`, `› holds every bin command to the contract through its private socket`, `› holds folder inventory to the contract through its private socket`, `› holds attention to the contract through its private socket`, `› holds the clock confirmation to the contract through its private socket`.

### `cli/command-unnamed-success`

If a success names no contract, then the CLI MUST refuse it `contract_mismatch` with exit 1.

**Tests:** `device/contract.test.ts › refuses a success that names no contract`, `› holds item summaries to the contract through its private socket`, `› holds every owner passkey command to the contract through its private socket`, `› holds every backup command to the contract through its private socket`, `› holds profile update to the contract through its private socket`, `› holds profile update to the contract through its ordinary credential`, `› holds the profile avatar upload to the contract through its ordinary credential`, `› holds the profile avatar upload to the contract through its private socket`, `› holds every bin command to the contract through its private socket`, `› holds folder inventory to the contract through its private socket`, `› holds attention to the contract through its private socket`, `› holds the clock confirmation to the contract through its private socket`.

### `cli/command-contract-twice`

If an answer names its contract on two header lines that differ, then the CLI MUST refuse it `contract_mismatch`.

**Tests:** `device/contract.test.ts › refuses an answer that names its contract twice, differently`.

### `cli/command-contract-repeated`

When an answer names the CLI's own contract on two header lines, the CLI MUST read it as an answer on that contract.

**Tests:** `device/contract.test.ts › refuses an answer that names its contract twice, differently`.

### `cli/command-write-sent`

If the answer to a write the CLI sent names another contract and is not the server's own `412 contract_mismatch`, then the CLI MUST say in its refusal that the write was sent and may have taken effect.

**Reason:** the contract is named by the answer, so the server acted on the write before the CLI could read that it speaks another contract.

**Tests:** `device/contract.test.ts › says a write it refused for its contract was sent and may have taken effect`, `› holds both app narrowing responses to the contract through its private socket`.

### `cli/command-write-declined`

If the answer to a write the CLI sent is the server's own `412 contract_mismatch`, then the CLI MUST say in its refusal that the server refused the write before it acted.

**Reason:** the server judges the contract before it acts on a request, so a write it refused for its contract changed nothing.

**Tests:** `device/contract.test.ts › says a write the server refused 412 contract_mismatch was refused before it acted, not that it may have taken effect`.

### `cli/command-write-declined-not-sent`

If the answer to a write the CLI sent is the server's own `412 contract_mismatch`, then the CLI MUST NOT say in its refusal that the write may have taken effect.

**Tests:** `device/contract.test.ts › says a write the server refused 412 contract_mismatch was refused before it acted, not that it may have taken effect`.

### `cli/command-unnamed-refusal`

If a refusal names no contract, then the CLI MUST report it `unnamed_answer` with exit 3, naming its status.

**Reason:** the server names its contract on every answer to a request it reads, so a refusal naming none is from something in front of it, such as a proxy, or from a server with no room for the connection.

**Tests:** `device/contract.test.ts › hands on a refusal that names no contract, as a proxy's would`.

### `cli/command-unreachable-origin`

If the CLI cannot reach the server it was sent to, then the CLI MUST report it `network` with exit 3, in a message that names the server by its scheme, host and port alone.

**Reason:** a person with several servers needs to know which one did not answer, and a gateway's path or a credential in the address must not reach a terminal or a log.

**Tests:** `cli/exits.test.ts › leaves by 3 when the server cannot be reached`.

### `cli/command-unreachable-code-once`

If the CLI reports `network`, then the CLI MUST NOT begin the message with the word `network`.

**Reason:** a surface that prints the code beside the message would show it twice.

**Tests:** `cli/exits.test.ts › leaves by 3 when the server cannot be reached`.

### `cli/command-unreachable-hint`

If a connection to a server on this machine is refused, then the CLI MUST ask a person whether the server is running and name `marfa server status`.

**Reason:** a refused connection means nothing listens at the address, and a person who sees only that nothing answered cannot tell a stopped server from a wrong address. Another failure, such as a timeout, does not say that the server is stopped.

**Tests:** `cli/exits.test.ts › asks a person whether the server is running when nothing listens on this machine, and says so only to a person`.

### `cli/command-unreachable-hint-not-in-json`

If a connection to a server is refused and `--json` is set, then the CLI MUST NOT add advice to the envelope's message.

**Reason:** a script reads the envelope's code and message, and advice for a person would change what it matches.

**Tests:** `cli/exits.test.ts › asks a person whether the server is running when nothing listens on this machine, and says so only to a person`.

### `cli/command-person-refusal`

If the server refuses a command `403 app_sign_in_required`, then the CLI MUST tell a person that a person can do it from an app they signed in to, or on the private local command.

**Reason:** the server names the refusals no key can mend, so the CLI decides by the code and not by the words of the message.

**Tests:** `cli/owner-commands.test.ts › holds a sign-in address change until its flag confirms it, and tells a key a person is the way`.

### `cli/command-local-only-refusal-details`

If the server refuses a command with `details`, then the CLI MUST carry `details` unchanged in the `--json` envelope's `server` member.

**Reason:** a script decides what to do from the server's own detail, not from the CLI's advice.

**Tests:** `cli/owner-commands.test.ts › holds a sign-in address change until its flag confirms it, and tells a key a person is the way`.

### `cli/command-address-change-flag`

If a person runs `config set`, `config unset`, `config update` or `config replace` with `--confirm-address-change`, then the CLI MUST send `confirm_sign_in_address_change` set to `true` with the body.

**Reason:** the server holds a sign-in address change until it is confirmed, and a person confirms it by naming the flag after reading what the change does.

**Tests:** `cli/owner-commands.test.ts › holds a sign-in address change until its flag confirms it, and tells a key a person is the way`, `› holds an unset of the sign-in address until its flag confirms it`.

### `cli/command-address-change-hint`

If the server refuses `config set`, `config unset`, `config update` or `config replace` `409 sign_in_address_change_unconfirmed`, then the CLI MUST tell a person to run the command again with `--confirm-address-change`.

**Reason:** the server names a body field, which a person at a terminal has no way to send by itself.

**Tests:** `cli/owner-commands.test.ts › holds a sign-in address change until its flag confirms it, and tells a key a person is the way`, `› holds an unset of the sign-in address until its flag confirms it`.

### `cli/command-address-check-hint`

If the server refuses a command `409 sign_in_address_check_failed`, then the CLI MUST tell a person that `config update` or `config replace` skips the check with `--skip-sign-in-address-check`.

**Reason:** `config set` and `config unset` reach the same check and have no flag to skip it.

**Tests:** `cli/owner-commands.test.ts › holds a sign-in address change until its flag confirms it, and tells a key a person is the way`.

### `cli/command-address-check-hint-unlink`

If the server refuses `cloud unlink` `409 sign_in_address_check_failed`, then the CLI MUST tell a person to run `marfa cloud unlink` again once the address has moved.

**Reason:** moving the address with `config update` or `config replace` leaves the link in place.

**Tests:** `cli/cloud.test.ts › says to unlink again when the address to put back does not answer`.

### `cli/command-address-check-flag`

If a person runs `config update` or `config replace` with `--skip-sign-in-address-check`, then the CLI MUST send `skip_sign_in_address_check` set to `true` with the body.

**Reason:** a host that answers only once the sign-in address has moved fails the server's check (`instance/sign-in-address-check-refused`), and the private local command may skip it (`instance/sign-in-address-check-skip`).

**Tests:** `cli/owner-commands.test.ts › holds a sign-in address change until its flag confirms it, and tells a key a person is the way`.

### `cli/command-upload-refusal-reported`

If the server refuses an upload before it reads the file, then the CLI MUST report the refusal's status, code and message.

**Reason:** a server that refuses early closes the connection while the CLI is still sending, and a CLI that holds the file back until the server's go-ahead, for up to two seconds, reads the answer the server gave, which is the only thing that tells a person why the upload failed.

**Tests:** `cli/attach.test.ts › reports the server's refusal of an upload it made before reading the file, not a broken connection`, `cli/archive-blobs.test.ts › reports the refusal of a large archive the server refuses before or while it arrives`.

### `cli/upload-address`

When `marfa blobs upload` is given an argument that starts with `http://` or `https://`, in any case, the CLI MUST send it as the `url` of `POST /blobs/fetch` and print the answer as it prints an upload's.

**Tests:** `cli/upload-address.test.ts › has the server fetch a web address, and prints the answer an upload prints`.

### `cli/upload-address-file`

When `marfa blobs upload` is given an argument that starts with `./`, the CLI MUST upload the file at that path, whatever follows.

**Reason:** a file whose name starts like a web address stays within reach.

**Tests:** `cli/upload-address.test.ts › uploads a file whose name starts like a web address when its path starts with ./`.

### `cli/upload-address-mime-type`

If `marfa blobs upload` is given `--mime-type` with a web address, then the CLI MUST exit 2 with `usage` and send no request.

**Reason:** the host says what its file is (`blobs/fetch-type`), so the flag would be ignored.

**Tests:** `cli/upload-address.test.ts › refuses --mime-type beside a web address with usage, and sends nothing`.

### `cli/upload-address-refused`

If the server answers `409 file_not_fetched` to `marfa blobs upload`, then the CLI MUST exit 1 with the server's code and `details.reason`.

**Tests:** `cli/upload-address.test.ts › reports the reason a file was not fetched`.

### `cli/upload-address-wait`

While the server has not answered `POST /blobs/fetch` and the connection holds, the CLI MUST wait for the answer.

**Reason:** an owner may allow a fetch up to an hour (`blobs/fetch-settings`), so a fixed time limit would report as failed a file the server goes on to store.

**Tests:** `cli/upload-address.test.ts › waits past its usual answer budget for a host the server is still waiting on`.

### `cli/command-upload-refusal-not-network`

If the server refuses an upload before it reads the file, then the CLI MUST NOT report a network failure.

**Reason:** the server answered, and a network failure would send a person to the connection instead of the refusal.

**Tests:** `cli/attach.test.ts › reports the server's refusal of an upload it made before reading the file, not a broken connection`.

### `cli/command-server-status-says-health`

If the server of an install answers `/health` as degraded or down, then the CLI MUST say so in `marfa server status`, with the components at fault.

**Reason:** a server that answers has not gone silent, and "not answering" is for a server that gave no answer.

**Tests:** `cli/server-status.test.ts › says a server that answers degraded is degraded, and leaves by 0`, `› says a server that answers down is down, not silent, and leaves by 0`.

### `cli/command-server-status-exits-zero`

If the server of an install answers `/health` as degraded or down, then the CLI MUST leave `marfa server status` by 0.

**Reason:** a script reads `running`, `answering` and `health` in the `--json` report, and a non-zero exit would fail the scripts that pipe `status` to learn how the server is.

**Tests:** `cli/server-status.test.ts › says a server that answers degraded is degraded, and leaves by 0`, `› says a server that answers down is down, not silent, and leaves by 0`.

### `cli/command-server-status-says-no-backups`

If the server of an install answers `/health` with `backups.status` `off` and `backups.reason` `no_backup_destination`, then the CLI MUST say in `marfa server status` that no backups are kept.

**Reason:** an install made with no destination keeps no backup, and the person who made it has no other sign.

**Tests:** `cli/server-status.test.ts › says no backups are kept, and how to set one, when the server has no destination`.

### `cli/command-server-status-backup-setting`

If the server of an install answers `/health` with `backups.reason` `no_backup_destination`, then the CLI MUST name in `marfa server status` `marfa login --url <address> --fresh-sign-in`, `marfa config set backup_path <folder> --url <address>` and `object_store_bucket`.

**Reason:** a person needs to know which setting to set and how to set it, from any machine signed in to the server. A change of destination takes a recent sign-in (`keys-and-oauth/step-up-recent`).

**Tests:** `cli/server-status.test.ts › says no backups are kept, and how to set one, when the server has no destination`.

### `cli/command-server-status-failing-backups`

If the server of an install answers `/health` with `backups.status` `failing`, then the CLI MUST name `marfa attention --url <address>` in `marfa server status`.

**Reason:** the attention list says why, and any app or key with `instance.read` reads it.

**Tests:** `cli/server-status.test.ts › points failing backups at marfa attention, with no private socket`.

### `cli/command-server-status-backup-address`

When `marfa server status` names a command with `--url <address>` for backups, the CLI MUST give as `<address>` the address the status shows: the stored sign-in address, or the install's local address where none is stored.

**Reason:** with no `--url` a command goes to the server of `MARFA_API_URL` or of the last sign-in kept, so on a new machine it fails and on another it changes the wrong server.

**Tests:** `cli/server-status.test.ts › says no backups are kept, and how to set one, when the server has no destination`, `› names the stored sign-in address in the backup commands`.

### `cli/command-server-status-says-backups-off`

If the server of an install answers `/health` with `backups.reason` `turned_off`, then the CLI MUST say in `marfa server status` that scheduled backups are turned off.

**Tests:** `cli/server-status.test.ts › says scheduled backups are turned off, apart from having no destination`.

### `cli/command-server-status-off-not-none`

If the server of an install answers `/health` with `backups.reason` `turned_off`, then the CLI MUST NOT say in `marfa server status` that no backups are kept.

**Reason:** an interval of 0 is a choice about the schedule, and a destination is set.

**Tests:** `cli/server-status.test.ts › says scheduled backups are turned off, apart from having no destination`.

### `cli/command-server-status-quiet-backups`

If the server of an install answers `/health` with `backups.status` `ok`, then the CLI MUST NOT mention backups in the text of `marfa server status`.

**Tests:** `cli/server-status.test.ts › says nothing of backups that run`.

### `cli/command-server-status-json-backups`

When the server of an install answers `/health` with a `backups` object, the CLI MUST give `marfa server status --json` a `backups` member with its `status`, its `reason` and the `say` the text shows, or `null` when the text says nothing.

**Reason:** a script reads the report, and the words are the same for it as for a person.

**Tests:** `cli/server-status.test.ts › says no backups are kept, and how to set one, when the server has no destination`, `› says nothing of backups that run`.

### `cli/command-redirect`

If an answer to the CLI is a `3xx`, then the CLI MUST refuse it `redirect` with exit 1, naming the status and the destination, without following it.

**Tests:** `device/contract.test.ts › refuses a redirect without following it`.

### `cli/command-no-root-first`

When the CLI sends a call other than a mint, `status` or `whoami`, the CLI MUST send that call alone, with no read of the server's root before it.

**Tests:** `device/contract.test.ts › reads an answer on its own contract, sending only the call`, `› holds item summaries to the contract through its private socket`, `› holds every owner passkey command to the contract through its private socket`, `› holds every backup command to the contract through its private socket`, `› holds profile update to the contract through its private socket`, `› holds profile update to the contract through its ordinary credential`, `› holds the profile avatar upload to the contract through its ordinary credential`, `› holds the profile avatar upload to the contract through its private socket`, `› holds every bin command to the contract through its private socket`, `› holds folder inventory to the contract through its private socket`, `› holds attention to the contract through its private socket`, `› holds the clock confirmation to the contract through its private socket`.

### `cli/command-mint-root-first`

When the CLI sends a write whose answer is the only copy of what it mints, `keys create`, `webhooks create` or `webhooks replace-secret`, the CLI MUST first read the server's root.

**Reason:** a mint refused for its contract has already minted a key or a secret nobody can read.

**Tests:** `device/contract.test.ts › sends no mint to a server whose root names another contract, or none`.

### `cli/command-mint-not-sent`

If the server's root names another contract, or none, then the CLI MUST NOT send a mint.

**Tests:** `device/contract.test.ts › sends no mint to a server whose root names another contract, or none`.

### `cli/command-root-header`

The CLI MUST take the contract the server speaks from the `X-Marfa-Contract` header of the root's answer, whatever the root's body says.

**Tests:** `device/contract.test.ts › takes the served contract from the answer's header, whatever the root's body says`, `› sends no mint to a server whose root names another contract, or none`.

### `cli/status-other-contract`

When `status` reads a server on another contract, the CLI MUST report the contract the server speaks beside the one it was built for, and exit 0.

**Tests:** `device/contract.test.ts › still says which server this is, and that its contract is another`, `› says in words that the server speaks another contract`, `› takes the served contract from the answer's header, whatever the root's body says`.

### `cli/status-other-contract-no-counts`

When `status` reads a server on another contract, the CLI MUST NOT ask it for the item counts.

**Tests:** `device/contract.test.ts › still says which server this is, and that its contract is another`.

### `cli/whoami-other-contract`

When `whoami` reads a server on another contract, the CLI MUST report the contract the server speaks beside the one it was built for, and exit 0.

**Tests:** `device/contract.test.ts › takes the served contract from the answer's header, whatever the root's body says`.

### `cli/whoami-person`

When `whoami` runs with an access token on a server on its own contract, the CLI MUST report the server's answer to `GET /profile` as the credential's `person`.

**Tests:** `cli/login.test.ts › signs in with a device code approved in a browser session, and the token reaches the data plane`.

### `cli/whoami-ended-token`

If the server answers `whoami`'s `GET /profile` with `401`, then the CLI MUST exit 5 and print nothing on standard output.

**Reason:** A token that has ended names no one, and a script that checks who it is signed in as must not read a success.

**Tests:** `cli/login.test.ts › signs in with a device code approved in a browser session, and the token reaches the data plane`.

### `cli/whoami-key`

When `whoami` runs with a credential that is not an access token on a server on its own contract, the CLI MUST report the server's answer to `GET /keys/current` as the credential's `key`.

**Tests:** `cli/exits.test.ts › leaves whoami by 5 when the server refuses the key, and names a key it accepts`, `device/contract.test.ts › takes the served contract from the answer's header, whatever the root's body says`.

### `cli/whoami-ended-key`

If the server answers `whoami`'s `GET /keys/current` with `401`, then the CLI MUST exit 5 and print nothing on standard output.

**Reason:** A key that was revoked, or never minted, reaches nothing, and a script that checks its credential must not read a success.

**Tests:** `cli/exits.test.ts › leaves whoami by 5 when the server refuses the key, and names a key it accepts`.

### `cli/status-counts-not-permitted`

If the server refuses `status` the item counts `403 type_not_permitted`, then the CLI MUST still describe the server, say the counts need a working key and exit 0.

**Reason:** a credential whose type permissions reach no type is refused the counts (`keys-and-oauth/permissions-no-content`).

**Tests:** `device/contract.test.ts › describes the server to a key that reaches no type, and says the counts need a working key`.

### `cli/status-counts-refused`

If the server refuses `status` the item counts for any other reason, then the CLI MUST fail with that refusal.

**Tests:** `device/contract.test.ts › hands on any other refusal of the counts`.

### `cli/macos-access-backup-path`

If the server answers `GET /health` after `config set backup_path` saved a folder with `backups.folder_access` as `asking` or `refused`, then the CLI MUST print the answer's `backups.store_error` on standard error.

**Reason:** the server runs in the background and may be on another machine, so the person who names the folder learns at once what to allow, and on which Mac.

**Tests:** `cli/macos-access.test.ts › says so at once, saves the setting and ends with 0 where there is no terminal`.

### `cli/macos-access-server-commands`

If the server of a native install answers `GET /health` after `server install`, `start`, `restart` or `upgrade` started it with `backups.folder_access` as `asking` or `refused`, then the CLI MUST print the answer's `backups.store_error` on standard error.

**Tests:** `cli/macos-access.test.ts › is said by server install, start, restart and upgrade, which end with 0`.

### `cli/macos-access-exit`

When a command prints what macOS keeps from the server or the folder watch after its own work is done, the CLI MUST exit 0.

**Reason:** the setting is saved and the program runs; only the folder still waits.

**Tests:** `cli/macos-access.test.ts › says so at once, saves the setting and ends with 0 where there is no terminal`, `› waits at a terminal and says how the wait ended, or that macOS may still be asking when the time or a person ends it`, `› is said by server install, start, restart and upgrade, which end with 0`.

### `cli/macos-access-wait`

Where standard input and standard error are a terminal and `--json` is not given, while macOS may be asking about a folder that a command has just set up, the CLI MUST look again until the folder opens or is refused, something else keeps Marfa from it, two minutes pass or the person presses Control-C.

**Tests:** `cli/macos-access.test.ts › waits at a terminal and says how the wait ended, or that macOS may still be asking when the time or a person ends it`.

### `cli/macos-access-wait-ended`

When the CLI ends its wait for a folder that macOS may be asking about, the CLI MUST say on standard error whether Marfa now uses the folder, macOS refuses it, something else keeps Marfa from it or macOS may still be asking.

**Tests:** `cli/macos-access.test.ts › waits at a terminal and says how the wait ended, or that macOS may still be asking when the time or a person ends it`.

### `cli/macos-access-no-terminal`

Where standard input or standard error is not a terminal, while macOS may be asking about a folder that a command has just set up, the CLI MUST exit without waiting for the folder to open.

**Reason:** a script would wait for a question nobody at the terminal can answer.

**Tests:** `cli/macos-access.test.ts › says so at once, saves the setting and ends with 0 where there is no terminal`, `› is said by server install, start, restart and upgrade, which end with 0`.

### `cli/attention-settings-commands`

When `attention` runs without `--json` and an entry lists `settings`, the CLI MUST print under the entry the `marfa config set` command for each setting, in the order listed.

**Reason:** the description names no command (`instance/attention-plain-words`), and an owner at a terminal acts with one.

**Tests:** `cli/attention.test.ts › tells the owner in plain words that no backups are kept, and how to set one`.

### `cli/attention-this-machine`

When `attention` runs, the CLI MUST report in `this_machine` each folder that a current entry in the machine's record of folder watches lists with the `reason` `macos_asking` or `macos_refused`, with its `dir`, `reason`, `title` and `description`.

**Reason:** the server does not know that macOS keeps a folder on one machine from the watch there.

**Tests:** `cli/macos-access.test.ts › names the folders macOS keeps from the watch that runs here, apart from what the server answered`.

### `cli/attention-this-machine-apart`

The CLI MUST print the entries the server answered `attention` with in `data` unchanged, and its own only in `this_machine`.

**Tests:** `cli/macos-access.test.ts › names the folders macOS keeps from the watch that runs here, apart from what the server answered`, `cli/attention.test.ts › shares attention with the private socket and a key holding instance.read, keeps known concerns, and refuses every other credential`.

### `cli/operations-offline`

The CLI MUST print its table of operations without sending a request.

**Tests:** `device/contract.test.ts › sends nothing to print the table`.

### `cli/claim-stdin`

When `setup claim --stdin` runs, the CLI MUST read the username, password and setup code, and the email and name where given, from a JSON object on standard input.

**Reason:** passwords and setup codes must not be left in shell history or process arguments.

**Tests:** `device/contract.test.ts › claims the owner with setup proof and password read from structured stdin`.

### `cli/profile-clear-email`

When `profile update --clear-email` runs, the CLI MUST send `PATCH /profile` with `email` set to `null`.

**Tests:** `cli/profile.test.ts › changes the owner through the private socket and through a credential`.

### `cli/profile-email-or-clear`

If `profile update` is given both `--email` and `--clear-email`, then the CLI MUST refuse with exit code 2 and send no request.

**Reason:** An address to set and an order to remove it contradict each other.

**Tests:** `cli/profile.test.ts › changes the owner through the private socket and through a credential`.

### `cli/claim-invalid-stdin`

If `setup claim --stdin` reads blank or malformed JSON, then the CLI MUST refuse it `invalid`.

**Tests:** `device/contract.test.ts › claims the owner with setup proof and password read from structured stdin`.

### `cli/claim-invalid-not-sent`

If `setup claim --stdin` reads blank or malformed JSON, then the CLI MUST NOT send a claim.

**Tests:** `device/contract.test.ts › claims the owner with setup proof and password read from structured stdin`.

### `cli/claim-refused-proof-exit`

If the server answers `setup claim` `401 setup_proof_invalid`, then the CLI MUST exit `1`, with the server's code in the error's `server.code`.

**Reason:** a wrong, spent or replaced setup code is a refusal that asking for a new code fixes, so the exit `5` for a missing or ended credential (`sign in again`) would send a person or an agent to the wrong remedy.

**Tests:** `device/contract.test.ts › exits 1, not 5, when the server refuses the setup code`.

### `cli/setup-socket-found`

When `setup status`, `setup code` or `setup open` runs without `--socket` and the CLI finds one Marfa on this machine that runs outside Docker, in the default folder of `marfa server install`, in the folder a service of this machine runs `marfa server` for or at `/data/control/marfa.sock`, the CLI MUST send the request through that Marfa's private socket.

**Reason:** the setup page shows these commands to a person who cannot find the setup code, and who knows no socket. The container image keeps its socket at `/data/control/marfa.sock`, so the commands work the same inside a container.

**Tests:** `cli/setup-socket.test.ts › asks the one Marfa on this machine for its status, a new code and a link, with no socket named`.

### `cli/setup-socket-several`

If `setup status`, `setup code` or `setup open` runs without `--socket` and the CLI finds more than one Marfa on this machine (`cli/setup-socket-found`), then the CLI MUST exit 2 with `usage`, naming the command for each and sending no request.

**Reason:** a new setup code ends the last one, so a guess could end the code of another Marfa.

**Tests:** `cli/setup-socket.test.ts › names each Marfa on this machine where there are two, and asks neither`.

### `cli/setup-socket-none`

If `setup status`, `setup code` or `setup open` runs without `--socket` and the CLI finds no Marfa on this machine (`cli/setup-socket-found`), then the CLI MUST exit 2 with `usage`, saying where the socket is in an install's folder and in a container.

**Tests:** `cli/setup-socket.test.ts › says what to pass where no Marfa is on this machine`.

### `cli/setup-socket-container`

If `setup status`, `setup code` or `setup open` runs without `--socket` and the one Marfa the CLI finds on this machine (`cli/setup-socket-found`) is an install in Docker, then the CLI MUST exit 2 with `usage`, naming the `docker exec` command that runs it inside the container.

**Reason:** the container's socket is not reached from the machine that runs it.

**Tests:** `cli/setup-socket.test.ts › gives the command to run inside the container of an install in Docker`.

### `cli/setup-socket-stopped`

If no server answers on the private socket that `setup status`, `setup code` or `setup open` found, then the CLI MUST exit 3, saying that the Marfa isn't running.

**Reason:** a stopped server can leave its socket's file behind, and a person told that no Marfa was found would look for the wrong thing.

**Tests:** `cli/setup-socket.test.ts › says that a Marfa whose socket no server answers on isn't running`.

### `cli/setup-socket-other-server`

If `setup status`, `setup code` or `setup open` runs without `--socket` and with `--url`, `--key`, `--profile`, or a `MARFA_API_URL`, `MARFA_API_KEY` or `MARFA_PROFILE` that is not empty, then the CLI MUST exit 2 with `usage` and send no request.

**Reason:** each names a server, which may not be the one on this machine.

**Tests:** `cli/setup-socket.test.ts › asks no Marfa here when the command names a server another way`.

### `cli/recover-socket-named`

If `owner recover` runs without `--socket`, then the CLI MUST exit 2 with `usage`, naming the command for each Marfa on this machine and sending no request.

**Reason:** recovering replaces the owner's password and ends every browser session, so the person says which Marfa.

**Tests:** `cli/setup-socket.test.ts › recovers no password without a socket, and gives the command that names it`.

### `cli/local-socket-exclusive`

When `--socket PATH` is supplied, the CLI MUST reject ordinary URL or credential selection.

**Tests:** `device/contract.test.ts › refuses ambiguous or unavailable sockets without falling back to HTTP`.

### `cli/local-socket-no-fallback`

If the selected private socket cannot be reached safely, then the CLI MUST fail without falling back to HTTP or stored credentials.

**Tests:** `device/contract.test.ts › refuses ambiguous or unavailable sockets without falling back to HTTP`.

### `cli/local-socket-streamed`

When a command given `--socket PATH` streams its answer, the CLI MUST send that request through the socket and to no other address.

**Reason:** a streamed answer is read on its own connection, which has to reach the private socket as every other request does.

**Tests:** `cli/instance.test.ts › downloads a blob through the private socket, byte for byte`, `device/contract.test.ts › explains a 401 through --socket as an operation that needs a key, with the credential exit`.

### `cli/local-socket-needs-key`

If the server answers `401` to a request that a command other than `owner password` sent through `--socket PATH`, then the CLI MUST fail with exit `5`, saying the operation needs a key, which `--socket` does not carry.

**Reason:** direct local authority carries no key, so the `401` is not an expired or wrong key, and the usual advice to sign in again would mislead.

**Tests:** `device/contract.test.ts › explains a 401 through --socket as an operation that needs a key, with the credential exit`, `cli/instance.test.ts › explains a 401 through the private socket as an operation that needs a key, for streamed and plain commands`.

### `cli/local-socket-names-key-needs`

If the server answers `401` to a request that a command other than `owner password` sent through `--socket PATH`, then the CLI MUST say that item properties, edges, tags, search, counts, events and exports need a key, and that `items summaries`, `items bin`, `items trash`, `items restore` and `items purge` of one item, the `blobs` commands, and `items bulk-action job` and `items bulk-action cancel` work through `--socket` without one.

**Reason:** a person who ran a command that needs a key through the socket needs to know which commands the socket reaches before choosing a key, as `items/local-authority-content` and `search-and-filters/owner-read-boundary` set.

**Tests:** `device/contract.test.ts › explains a 401 through --socket as an operation that needs a key, with the credential exit`, `cli/instance.test.ts › explains a 401 through the private socket as an operation that needs a key, for streamed and plain commands`.

### `cli/command-refusal-same-exit`

If the server answers a command's request with a `4xx` other than `401`, `408`, `425` or `429`, and `cli/update-check-running` does not name the refusal, then the CLI MUST exit 1 with the code that status names, whether the command sends the request itself or through the device core.

**Reason:** exit 3 tells a script to retry, and a refusal such as a stale version is one no retry changes.

**Tests:** `cli/refusals.test.ts › ends a stale-version refusal the same way from a command that goes through the device core as from a direct one`.

### `cli/keys-create-socket-names-access`

If `keys create` is given `--socket PATH` and no permission, no map entry, no claim, `--no-permissions` and `--all-access`, then the CLI MUST exit 2 with `usage`, naming each of those flags, and send no request.

**Reason:** a mint that names nothing takes the caller's set, and the private socket's authority has no limit, so it would hold every permission and map without anyone having said so.

**Tests:** `cli/owner-commands.test.ts › refuses a mint through the private socket that names no access, and mints every permission and map for --all-access`.

### `cli/keys-create-all-access`

When `keys create` is given `--all-access`, the CLI MUST send every one of the fourteen permissions a key can be given, `*` at `write` in each of the five maps, and `app.*` at `write` beside it in the type map.

**Reason:** the `*` of an app's sign-in reaches no app's own data (`keys-and-oauth/content-excludes-app`), so a key made from a `marfa login` sign-in with `*` alone would lack that data without saying so. With `app.*` named, the key reaches it, and a sign-in the owner did not approve for it is refused the key (`keys-and-oauth/mint-ceiling-words`). A key made through a sign-in reaches other apps' data only while the sign-in does (`keys-and-oauth/app-key-other-app-data`). A claim says which source the key writes as, not what it may reach, so a `--claim` given with `--all-access` is sent as usual.

**Tests:** `cli/owner-commands.test.ts › refuses a mint through the private socket that names no access, and mints every permission and map for --all-access`, `cli/app-data.test.ts › makes a key with --all-access from marfa login that reads and writes another app's item, and refuses it to a sign-in approved for all but every app's own data`.

### `cli/keys-create-all-access-alone`

If `keys create` is given `--all-access` with a permission, a map entry, or `--no-permissions`, then the CLI MUST exit 2 with `usage` and send no request.

**Tests:** `cli/owner-commands.test.ts › refuses a mint through the private socket that names no access, and mints every permission and map for --all-access`.

### `cli/webhook-replace-secret-request`

When `webhooks replace-secret <id>` runs, the CLI MUST send one `POST /webhooks/{id}/secret` whose body holds the `--secret` value as `secret` where one is given and is empty otherwise, the identifier encoded as a path segment of its own.

**Tests:** `device/contract.test.ts › replaces a webhook's secret with an encoded id, naming a secret only when given one`.

### `cli/redeliver-request`

When `webhooks redeliver <id> <delivery_id>` runs, the CLI MUST send one `POST /webhooks/{id}/deliveries/{delivery_id}/redeliver` using its selected credential or private socket and no body, each identifier encoded as a path segment of its own.

**Reason:** the server decides from its current authority and retained deliveries whether to send again (`events/redeliver-current`).

**Tests:** `device/contract.test.ts › posts redelivery with encoded ids and no body`, `› sends webhook reads and retries through the private socket`.

### `cli/credential-lock-unsafe`

If the file the CLI keeps as a server's credential lock can be read or written by another user, then the CLI MUST refuse `invalid`, naming the credential lock, before it sends anything.

**Tests:** `device/credential-locks.test.ts › refuses an unsafe credential lock across environment overrides before contacting the server`, `› refuses to keep a key under an unsafe credential lock, keeping nothing and sending nothing`, `› refuses a sign-in under an unsafe credential lock before asking for a code`.

### `cli/credential-lock-taken`

While another process changes the credential kept for a server, as a refresh, `logout` or `keys forget` does, the CLI MUST keep no credential for that server through `login` or `keys keep` until that change ends.

**Reason:** a credential written beside a refresh in another process would be overwritten by the refreshed one, or brought back after a logout.

**Tests:** `device/credential-locks.test.ts › keeps a key only once another process has finished changing the kept credential`, `› keeps a sign-in's token only once another process has finished changing the kept credential`.

### `cli/credential-refresh-signal`

If a `SIGINT`, `SIGTERM` or `SIGHUP` that would end the CLI arrives after the CLI sent a kept sign-in's refresh token and before it kept what the server answers, then the CLI MUST keep the new tokens before it ends by that signal.

**Reason:** the server spends the refresh token when it answers, so a CLI that ended there would leave a spent token, and the next command that sent it would end the sign-in (`keys-and-oauth/refresh-replay-chain`).

**Tests:** `cli/renewal-signals.test.ts › keeps the renewed sign-in before it ends by SIGINT, SIGTERM or SIGHUP, so the next command works and no refresh token is replayed`.

### `cli/credential-refresh-signal-said`

When the CLI first holds a signal back under `cli/credential-refresh-signal`, the CLI MUST print one line on standard error, with `--json` too, that says it is saving the sign-in, that this can take up to 90 seconds, and that a second signal ends it at once and may mean running `marfa login`.

**Reason:** a command that waits in silence looks stuck, and a person who then asks it to stop again can lose the sign-in the wait protects.

**Tests:** `cli/renewal-signals.test.ts › says why it waits once a signal is held for a renewal, and nothing without one`.

### `cli/credential-refresh-second-signal`

While the CLI holds a signal back under `cli/credential-refresh-signal`, if another `SIGINT`, `SIGTERM` or `SIGHUP` arrives a tenth of a second or more after the first, then the CLI MUST end at once by the later signal.

**Reason:** a person is not held to a server that is slow to answer. A terminal, a shell or a program that starts the CLI can deliver one request to stop twice within moments, which is not a second request.

**Tests:** `cli/renewal-signals.test.ts › ends at once on a second signal while the server has not answered the renewal`.

### `cli/credential-refresh-cut`

If the refresh of a kept sign-in fails, then the CLI MUST say that the sign-in may have ended and name `marfa login` when it had begun to send the refresh and got back no answer, a success it cannot read or a `5xx` that is not in Marfa's error form, and only then.

**Reason:** once the refresh was sent, the server may have spent the refresh token without the CLI reading the new one, as when a proxy loses the server's answer. A connection that was never made spent nothing, and a refusal of the server's own says what became of the refresh.

**Tests:** `cli/renewal-signals.test.ts › says the sign-in may have ended and names marfa login when a renewal that was sent brings back no answer, one it cannot read or a gateway's 5xx, and not when no connection was made`.

### `cli/credential-refresh-then-logout`

If `logout` runs while another process refreshes the kept sign-in for the same server, then the CLI MUST revoke the refresh token that the refresh keeps.

**Reason:** a revocation of the token the refresh replaced would leave the rotated one standing.

**Tests:** `device/credential-locks.test.ts › revokes the token a refresh under way keeps, when a sign-out waits on it`.

### `cli/credential-logout-then-refresh`

If a refresh of a kept sign-in starts while `logout` for the same server runs in another process, then the CLI MUST NOT refresh or keep again the sign-in that `logout` forgets.

**Reason:** a refresh that read the credential before the logout ended would bring back a sign-in the person ended.

**Tests:** `device/credential-locks.test.ts › brings back no sign-in a sign-out under way forgets, when a refresh waits on it`.

### `cli/command-logout-forgets`

When `logout` signs out of a kept sign-in, the CLI MUST forget the kept token, whether or not the server takes its revocation.

**Tests:** `device/credential-locks.test.ts › reports a sign-out the server did not revoke as revoked: false, and forgets the token either way`.

### `cli/command-logout-not-revoked`

If `logout` signs out of a sign-in that kept no revocation endpoint, or whose revocation the server refuses or cannot be reached for, then the CLI MUST report `revoked: false`.

**Reason:** a sign-out that claimed a revocation it never had would leave a person believing a token is dead while it stands until it expires.

**Tests:** `device/credential-locks.test.ts › reports a sign-out the server did not revoke as revoked: false, and forgets the token either way`.

### `cli/command-logout-off`

While the keychain is off, when `logout` is given a sign-in token with `--key`, or with a `MARFA_API_KEY` that `cli/command-key-own-server` does not refuse, and the client id it was issued to with `--client-id`, the CLI MUST ask the revocation endpoint that the discovery document of the server `--url` or `MARFA_API_URL` names gives, and no other server, to revoke the token for that client, with the token's type.

**Reason:** a token printed by `login --print-token` is kept nowhere, so a sign-out that only forgot it would end nothing. The revocation door needs the client the token was issued to.

**Tests:** `device/credential-locks.test.ts › revokes the token it is handed when the keychain is off, and says so only when the server then refuses it`.

### `cli/command-logout-off-profile`

While the keychain is off, if a profile is chosen for `logout`, then the CLI MUST exit 2 with `usage` and send no request.

**Reason:** a profile's credential is its own, so a token handed to `logout` cannot be for it.

**Tests:** `cli/profiles.test.ts › refuses logout with a profile chosen while the keychain is off, sending nothing`.

### `cli/command-logout-off-still-works`

While the keychain is off, if the server still accepts an access token after `logout` asked for its revocation, then the CLI MUST exit 1.

**Reason:** the revocation door answers the same for a token it did not end, as when the client id is another client's, so its answer proves nothing.

**Tests:** `device/credential-locks.test.ts › revokes the token it is handed when the keychain is off, and says so only when the server then refuses it`.

### `cli/command-logout-off-confirmed`

While the keychain is off, when the server refuses an access token after `logout` asked for its revocation, the CLI MUST report `accepted: false`.

**Reason:** a refusal is the only proof the token no longer works, and it does not show this revocation ended it, as a token that had expired is refused alike; a refresh token has no such check.

**Tests:** `device/credential-locks.test.ts › revokes the token it is handed when the keychain is off, and says so only when the server then refuses it`.

### `cli/command-keys-forget-offline`

When `keys forget` runs, the CLI MUST forget the credential kept for the server without sending a request.

**Reason:** a credential is often forgotten for a server that is gone.

**Tests:** `device/credential-locks.test.ts › forgets a kept key without sending anything`.

### `cli/command-keys-keep-checks-current-key`

When `keys keep` is given a key, the CLI MUST check the key with `GET /keys/current` and no other request before it keeps the key.

**Reason:** every key may read itself, whatever permissions and types it holds (`keys-and-oauth/current-key`). A check through an item route would refuse a key that holds only permissions, which works from `MARFA_API_KEY` all the same (`keys-and-oauth/permissions-no-content`).

**Tests:** `device/credential-locks.test.ts › keeps a key that reaches no type, checking it with the key's own read and nothing else`.

### `cli/command-keys-keep-keeps-key-without-type`

When the server answers `GET /keys/current` to a key that reaches no type, the CLI MUST keep the key for the server.

**Tests:** `device/credential-locks.test.ts › keeps a key that reaches no type, checking it with the key's own read and nothing else`.

### `cli/command-keys-keep-refuses-spent-key`

If the server answers the check of `keys keep` `401 unauthorized`, as it does for a key that is revoked, expired or unknown, then the CLI MUST keep nothing and exit 5.

**Tests:** `device/credential-locks.test.ts › keeps nothing of $name, refusing it with exit $exit`.

### `cli/command-keys-keep-refuses-access-token`

If the server answers the check of `keys keep` `403 forbidden`, as it does for an app's access token (`keys-and-oauth/current-key-app`), then the CLI MUST keep nothing and refuse it `invalid` with exit 1, saying the credential is not a key.

**Reason:** an access token ends within the hour, and `login` keeps a sign-in that renews it.

**Tests:** `device/credential-locks.test.ts › keeps nothing of $name, refusing it with exit $exit`.

### `cli/command-keys-keep-refuses-wrong-server`

If the answer to the check of `keys keep` names another contract than the CLI was built for or none, then the CLI MUST keep nothing and refuse it as it refuses any such answer (`cli/command-contract-mismatch`, `cli/command-unnamed-refusal`).

**Tests:** `device/credential-locks.test.ts › keeps no key for $name, refusing it with exit $exit`.

### `cli/command-keychain-unreadable`

If no server is named by `--url`, `MARFA_API_URL` or a key, and the keychain that holds the current server cannot be read, then the CLI MUST report it `no_keychain` with exit 4, keeping the keychain's own reason, except for a command that runs on held bytes alone.

**Reason:** `no_server` tells a person to name a server, which does not help when a server is kept but a locked, missing or unreadable keychain hides it. While the keychain is off, or holds no current server, nothing is kept and `no_server` with exit 2 is right. `folders pull`, `folders restore` and `device blobs get` need no server for the bytes they hold, and over SSH on a Mac, where there is no default keychain, refusing them would stop work that needs no credential, so they run on what the device holds.

**Tests:** `device/contract.test.ts › reports a keychain that cannot be read as itself, not as no server named`, `device/contract.test.ts › runs a command on held bytes alone when the keychain cannot be read`.

### `cli/command-events-refuses-cursor`

If the stream that `events` reads sends a `cursor_ahead` or `catchup_too_old` frame (`events/cursor-ahead`, `events/catchup-too-old`), then the CLI MUST end the command `invalid` with exit 1, saying the cursor is not one the server's log holds.

**Reason:** the server answers `200` and ends the stream with the frame, so the status of the answer says nothing of the refusal, and a script that reads only the exit status would take a refused cursor for a stream that ended well.

**Tests:** `device/contract.test.ts › refuses a cursor the stream ends with $name for, with exit 1 and the envelope on standard error`.

### `cli/command-events-prints-refusing-frame`

When the CLI ends `events` for a `cursor_ahead`, `catchup_too_old` or `stream_incomplete` frame, the CLI MUST print the frame it read on standard output before it ends.

**Tests:** `device/contract.test.ts › refuses a cursor the stream ends with $name for, with exit 1 and the envelope on standard error`, `device/contract.test.ts › ends the command on a stream_incomplete frame for $reason with exit $exit, printing the frame`.

### `cli/command-events-refuses-incomplete`

If the stream that `events` reads sends a `stream_incomplete` frame whose `reason` is not `credential_ended` (`events/incomplete-closes`), then the CLI MUST end the command `stream_incomplete` with exit 3.

**Reason:** the stream can no longer deliver what it opened with, and the answer's status says nothing of it. A script that reads only the exit status would take a stream that stopped early for one that ended well. Exit 3 tells it to follow again from the frame's `cursor`.

**Tests:** `device/contract.test.ts › ends the command on a stream_incomplete frame for $reason with exit $exit, printing the frame`.

### `cli/command-stream-credential-ended`

If the stream that a command reads sends a `stream_incomplete` frame whose `reason` is `credential_ended` (`events/credential-revoked`), then the CLI MUST end the command `unauthorized` with exit 5, whichever command reads the stream, except a catch-up or a hydration that renews a sign-in under `device/stream-credential-ended-renews`.

**Reason:** the key or token that held the stream has ended, so reading again with it will not work. Exit 5 says to get a new credential, where exit 3 would send a script to retry. One place decides it, so `events`, `hydrate` and `catch-up` agree.

**Tests:** `device/contract.test.ts › ends the command on a stream_incomplete frame for $reason with exit $exit, printing the frame`, `device/cli-outcomes.test.ts › ends $command on a stream_incomplete frame for credential_ended with exit 5`.

### `cli/command-events-frame-name-decides`

If a `cursor_ahead`, `catchup_too_old` or `stream_incomplete` frame that `events` reads carries no data, or data that is not JSON, then the CLI MUST end the command as it does for the frame with its data, with the details the data would have named reported as unknown.

**Reason:** the frame's name alone says the stream is over, so a frame the CLI cannot read must not read as a stream that ended well.

**Tests:** `device/contract.test.ts › ends the command on a $event frame whose data is $data as it does for the frame with its data`.

### `cli/command-events-cursor-fingerprint`

When `events` is run with `--cursor-fingerprint`, the CLI MUST send its value as `X-Marfa-Cursor-Fingerprint` beside the `Last-Event-ID` that `--cursor` names.

**Tests:** `device/contract.test.ts › sends the cursor's fingerprint with it, or none without one, and ends the command conflict with exit 1 on log_went_back, naming the restore`.

### `cli/command-events-fingerprint-none`

When `events` is run without `--cursor-fingerprint`, the CLI MUST send `X-Marfa-Cursor-Fingerprint: none`.

**Reason:** the markers then carry `cursor_fingerprint` (`events/fingerprint-marker`), which a later `--cursor-fingerprint` takes.

**Tests:** `device/contract.test.ts › sends the cursor's fingerprint with it, or none without one, and ends the command conflict with exit 1 on log_went_back, naming the restore`.

### `cli/command-events-fingerprint-alone`

If `events` is run with `--cursor-fingerprint` and no `--cursor`, then the CLI MUST refuse the command as a usage error with exit 2.

**Reason:** a fingerprint belongs to the cursor it was given with, and the server refuses one sent alone (`events/resume-fingerprint-malformed`).

**Tests:** `device/contract.test.ts › refuses --cursor-fingerprint without --cursor as a usage error`.

### `cli/command-events-log-went-back`

If the server answers `events` with `409 log_went_back` (`events/resume-fingerprint-other`, `events/resume-fingerprint-ahead`), then the CLI MUST end the command `conflict` with exit 1, saying that the server was put back to an earlier copy of its data and naming the cursor.

**Reason:** the cursor came from a log the server no longer holds, so a script reads the state again rather than retry it. The envelope keeps the server's own code, `log_went_back`.

**Tests:** `device/contract.test.ts › sends the cursor's fingerprint with it, or none without one, and ends the command conflict with exit 1 on log_went_back, naming the restore`.

### `cli/command-cleartext-warning`

If the CLI is about to send a key or a token to an `http` address whose host is not `localhost`, an address in `127.0.0.0/8` or `::1`, and neither `--allow-http` nor `MARFA_ALLOW_HTTP` states that it is intended, then the CLI MUST print a warning that names the address on standard error before it sends the credential.

**Reason:** a credential sent over plain `http` can be read by anyone on the path, and the owner may not have noticed the scheme of the address that was named.

**Tests:** `cli/cleartext.test.ts › warns before it sends a key to a plain http address on another host, and then sends it`, `› warns before a working copy sends a key to a plain http address on another host`.

### `cli/command-cleartext-sends`

When the CLI has printed the plain `http` warning, the CLI MUST go on to send the request.

**Reason:** an owner's private network may already be encrypted below the address, so the warning informs and does not refuse.

**Tests:** `cli/cleartext.test.ts › warns before it sends a key to a plain http address on another host, and then sends it`.

### `cli/command-cleartext-sign-in`

If `login` is given an `http` address whose host is not `localhost`, an address in `127.0.0.0/8` or `::1`, and neither `--allow-http` nor `MARFA_ALLOW_HTTP` states that it is intended, then the CLI MUST print a warning that names the address on standard error before it sends a request to it.

**Reason:** a sign-in sends a device code and receives tokens, and the person types a password on the address's sign-in page.

**Tests:** `cli/cleartext.test.ts › warns before a sign-in sends anything to a plain http address on another host`.

### `cli/login-code-ended`

If the server answers the poll of the device code that `login` waits on with `invalid_grant` or `expired_token`, then the CLI MUST end the sign-in with `device_code_ended` and exit 3, saying in its message that the code is no longer valid and to run `marfa login` again.

**Reason:** the server removes an unentered device code when 1000 newer ones are held (`keys-and-oauth/device-code-unentered-bound`), and answers one that ran out `expired_token`. A new `login` can succeed where the same code cannot, so the refusal is not one a retry fails to change (exit 1).

**Tests:** `cli/login.test.ts › ends a login whose device code the server removed with exit 3, saying to run marfa login again`, `› ends a login whose device code ran out with exit 3, saying to run marfa login again`.

### `cli/login-username-write`

When `login` asks a server whose discovery names `profile.username:write` for a device code, the CLI MUST ask for `profile.username:write`.

**Reason:** `profile:write` reaches the owner's username at read only (`instance-claim/profile-username-named`), so without it an owner signed in with the command line could change the username only on the private local command, and the command line does every owner task.

**Tests:** `cli/login.test.ts › signs in with a device code approved in a browser session, and the token reaches the data plane`.

### `cli/login-app-data`

When `login` without `--scope` asks a server whose discovery names `app.*:read` and `app.*:write` for a device code, the CLI MUST ask for both.

**Reason:** `*:read` and `*:write` reach no app's own data (`keys-and-oauth/content-excludes-app`), so without them an owner signed in with the command line could not list, read or export what apps keep, and the command line does every owner task.

**Tests:** `cli/login.test.ts › signs in with a device code approved in a browser session, and the token reaches the data plane`.

### `cli/login-fresh-sign-in`

When a person runs `login` with `--fresh-sign-in`, the CLI MUST send `max_age=0` with its device authorization request.

**Reason:** the approval page then asks the owner to sign in again (`keys-and-oauth/device-max-age-sign-in`), so the token meets an act that asks for a recent sign-in (`keys-and-oauth/step-up-recent`).

**Tests:** `cli/login.test.ts › asks the owner to sign in again under --fresh-sign-in before the code is approved`.

### `cli/command-cleartext-loopback`

Where the address of the server is `http` and its host is `localhost`, an address in `127.0.0.0/8` or `::1`, the CLI MUST NOT print the plain `http` warning.

**Reason:** a request to this machine does not cross a network.

**Tests:** `cli/cleartext.test.ts › prints no warning for a plain http address on this machine, which it reaches with the key`.

### `cli/command-cleartext-https`

Where the address of the server is `https`, the CLI MUST NOT print the plain `http` warning.

**Tests:** `cli/cleartext.test.ts › prints no warning for an https address, which it reaches`.

### `cli/command-loopback-no-proxy`

When a command sends a request to `localhost`, an address in `127.0.0.0/8` or `::1`, the CLI MUST send it directly, whatever proxy the environment names, and that holds for a request made by following a redirect as for the first one.

**Reason:** a proxy cannot reach this machine, and would be handed the request with its key, and one that cannot reach it makes the checks of `marfa server` report the wrong health. A redirect names a new destination, so the rule is applied to it again.

**Tests:** `cli/key-and-files.test.ts › never goes through a proxy the environment names, and one to another host does`, `› is sent through the proxy or not by where it goes, each time`, `cli/server-status.test.ts › asks the server on this machine directly, whatever proxy the environment names`.

### `cli/command-redirect-no-credentials`

If a command follows a redirect from the docs site or from a link to a blob that changes the scheme, the host or the port, then the CLI MUST send no `Authorization`, `Proxy-Authorization` or `Cookie` header and no header whose name starts with `X-Marfa-` on that request or on any later request of the command, whatever `MARFA_API_KEY` holds.

**Reason:** the headers that say who is asking belong to the origin the command began at. An address that redirect names is another party's, and a later redirect back to the first origin does not make it the first one again.

**Tests:** `cli/key-and-files.test.ts › is sent through the proxy or not by where it goes, each time`, `› leaves what names the caller behind when it goes to another host or port`.

### `cli/command-key-own-server`

If a command given no `--key` would send the key in `MARFA_API_KEY` to the server `--url` names, and `MARFA_API_URL` is unset, empty, not a server address or names another server, then the CLI MUST exit 2 with `usage` and send no request.

**Reason:** the two variables are exported as a pair for one server, and the key goes to no other. A key exported alone does not say which server it is for, and `--url` does not say so either.

**Tests:** `cli/key-and-files.test.ts › goes only to the server MARFA_API_URL names, and a --url for another server refuses`, `› sends logout's token only to the server MARFA_API_URL names, and refuses a --url for another server`, `› is refused beside a --url while MARFA_API_URL is unset, empty or no server address, for a command and for logout, and nothing is sent`.

### `cli/command-output-owner-only`

When a command writes to a file named by `--output`, the CLI MUST make the file readable and writable by its owner alone, whatever the umask.

**Reason:** an export or a download holds what the key could read, and a file made under the usual umask is open to other accounts on the machine.

**Tests:** `cli/key-and-files.test.ts › is readable by its owner alone whatever the umask, for an export and a download`.

### `cli/command-output-whole`

If a transfer to a file named by `--output` ends before the whole answer arrives, or a blob's bytes do not hash to the digest asked for, then the CLI MUST end with any earlier file at that path unchanged and no partial file beside it.

**Reason:** a person keeps the earlier file until a whole one replaces it.

**Tests:** `cli/key-and-files.test.ts › replaces the file at --output only when the download arrives whole and matches its digest`.

### `cli/command-text-printable`

When a command prints text a server holds, without `--json`, the CLI MUST print each control character and bidirectional formatting character in it as an escape sequence, a newline, a tab and an escape that starts a colour included, and add its own line breaks, columns and colour only around that text, and print two names that differ in any character as two different names.

**Reason:** a title, a name or a message is text on the line it was printed on, and must not move the cursor, erase a line, retitle the window, reorder what follows it, start a row of its own or colour what follows it, and an object holding both of two names that differ only by such a character must not show one value for them.

**Tests:** `cli/key-and-files.test.ts › prints no control or bidirectional character from a title, and --json is unchanged`, `› print no control or bidirectional character from a view's title`, `› stays on its own line, in its own column and uncoloured, in a list, the overview and a device's views`, `› says a key's label on the line of that key, however the label is written`, `› shows each as its own entry, with no control character on the terminal`.

### `cli/command-cleartext-allow-flag`

Where `--allow-http` is given, the CLI MUST NOT print the plain `http` warning.

**Tests:** `cli/cleartext.test.ts › prints no warning where --allow-http states it is intended, and sends the key`.

### `cli/command-cleartext-allow-env`

Where `MARFA_ALLOW_HTTP` is set to `1`, `true`, `yes` or `on`, the CLI MUST NOT print the plain `http` warning.

**Tests:** `cli/cleartext.test.ts › prints no warning where MARFA_ALLOW_HTTP states it is intended, and warns where it does not`.

### `cli/command-get-any-state`

When `marfa items get` runs, the CLI MUST send `state=any`.

**Reason:** a person reading an item by its id is asking for that item, the bin included.

**Tests:** `cli/items.test.ts › takes a note through archive, the bin, restore, and the purge`.

### `cli/command-get-shows-state`

When `marfa items get` prints an item whose state is not `active` without `--json`, the CLI MUST print its state in brackets, such as `[trashed]`.

**Tests:** `cli/items.test.ts › takes a note through archive, the bin, restore, and the purge`.

### `cli/command-link-web`

When `marfa items link` runs without `--app`, without `--json` and without `--open`, the CLI MUST print the `web_url` of the item the server answers, as the server gave it, alone on one line of standard output.

**Reason:** the address is the sign-in address the server holds, which is not always the address the CLI reaches the API at, so the CLI never builds it.

**Tests:** `cli/item-link.test.ts › prints the web_url of an item alone on one line, from the sign-in address and not the API address`.

### `cli/command-link-app`

When `marfa items link` runs with `--app` and without `--json` and without `--open`, the CLI MUST print the `app_url` of the item the server answers, in place of its `web_url`, alone on one line of standard output.

**Tests:** `cli/item-link.test.ts › prints the app_url with --app`.

### `cli/command-link-json`

When `marfa items link` runs with `--json` and without `--open`, the CLI MUST print one JSON object holding the `web_url` and the `app_url` of the item the server answers.

**Tests:** `cli/item-link.test.ts › prints both links as one JSON object under --json`.

### `cli/command-link-any-state`

When `marfa items link` is given a lowercase UUIDv7, the CLI MUST read the item with `state=any`.

**Reason:** a person who holds an item's id asks for its link whatever its state.

**Tests:** `cli/item-link.test.ts › reads the item with state=any`.

### `cli/command-link-deleted`

When `marfa items link` prints or opens the link of an item the server answers from the bin, the CLI MUST say on standard error that the item is in Recently Deleted.

**Reason:** the link of an item in the bin opens it where it waits, and the line names that place.

**Tests:** `cli/item-link.test.ts › prints the link of an item in the bin and says on standard error that it is in Recently Deleted`.

### `cli/command-link-bad-id`

If `marfa items link` is given an id that is not a lowercase UUIDv7, then the CLI MUST refuse it `invalid` and send no request.

**Tests:** `cli/item-link.test.ts › refuses an id that is not a lowercase UUIDv7 before it sends a request`.

### `cli/command-link-old-server`

If the server answers the item without the link `marfa items link` prints, then the CLI MUST refuse with a message that the server gives no item links and needs a newer release, and print nothing on standard output.

**Reason:** a server that does not give a link cannot be told its own sign-in address by the CLI, so a link made from the address the CLI reached it at could point at a page that is not Marfa's.

**Tests:** `cli/item-link.test.ts › says a server that answers an item with no link needs a newer release, and prints nothing`.

### `cli/command-link-open`

When `marfa items link` runs with `--open` and the system's opener takes the link, the CLI MUST hand the opener the `web_url`, or the `app_url` where `--app` is given, and print nothing on standard output.

**Tests:** `cli/item-link.test.ts › hands the web_url, or the app_url with --app, to the system's opener and prints nothing`.

### `cli/command-link-open-failed`

If the system's opener is absent or does not take the link of `marfa items link --open`, then the CLI MUST print on standard output what it would print without `--open`, the `web_url` or with `--app` the `app_url` alone on one line, or with `--json` one JSON object holding the `web_url` and the `app_url`, say on standard error that it could not open the link, and exit with a code other than `0`.

**Tests:** `cli/item-link.test.ts › prints the link and exits non-zero where no opener takes it`.

### `cli/command-row-path`

If the server refuses the one operation that `marfa rows put` or `marfa rows patch` sends, then the CLI MUST name the refused field by its path within the row, such as `values.amount` in the message and `/values/amount` in each `details.errors` path.

**Reason:** the person wrote one row, not a batch, so `operations.0` names nothing they sent. `marfa rows write` sends a batch and keeps the server's paths.

**Tests:** `cli/tables.test.ts › names the column of a refused put or patch, where a batch names the operation too`.

### `cli/command-row-no-operation`

If the server refuses the one operation that `marfa rows put` or `marfa rows patch` sends, then the CLI MUST leave `details.operation` out of the refusal it prints.

**Tests:** `cli/tables.test.ts › names the column of a refused put or patch, where a batch names the operation too`.

### `cli/command-row-keyed`

When `marfa rows write`, `put`, `patch`, `delete` or `undo` is given `--idempotency-key`, the CLI MUST send the value as `Idempotency-Key` on the one request the command makes.

**Reason:** a person or a script that sends a `patch`, a `delete` or an undo again after an answer it lost needs the server to answer the first one (`tables/rows-keyed-once`), and the command makes no key of its own because it cannot know the write is a retry.

**Tests:** `cli/tables.test.ts › sends the key of a row write, so a repeat is answered from the record and writes once`.

### `cli/command-row-unkeyed`

When `marfa rows write`, `put`, `patch`, `delete` or `undo` is not given `--idempotency-key`, the CLI MUST NOT send an `Idempotency-Key`.

**Tests:** `cli/tables.test.ts › sends the key of a row write, so a repeat is answered from the record and writes once`.

## Where a store is made

### `cli/command-makes-store`

When `hydrate` or `status` names a path where no store has been made, the CLI MUST make a store there.

**Reason:** the state report is how a caller learns that a hydration is owed before the first one.

**Tests:** `device/working-copy.test.ts › makes a store only to hydrate or to report its state, and refuses a path with none to every other command`.

### `cli/command-no-store`

If a `device` command other than `hydrate` and `status` names a path where no store has been made, then the CLI MUST refuse it `no_store` and leave the path as it found it.

**Reason:** a read answered from a store made for a mistyped path is an empty copy that reads as a real one, and a write queued there is a queue nothing will drain.

**Tests:** `device/working-copy.test.ts › makes a store only to hydrate or to report its state, and refuses a path with none to every other command`.

## A store opened to read

### `cli/command-reader-no-store`

If a command opens a store to read at a path where no store has been made, then the CLI MUST refuse it `no_store` with exit 2.

**Tests:** `device/cli-outcomes.test.ts › reports an absent reading store: %j`, `device/working-copy.test.ts › opens a store to read without claiming the writer role, and is told when it saves`.

### `cli/command-reader-not-a-store`

If a command opens a store to read at a path that holds a file that is not a store, then the CLI MUST NOT refuse it `no_store`.

**Tests:** `device/cli-outcomes.test.ts › reports an absent reading store: %j`.

### `cli/command-writer-lock-unwritable`

If a command opens a store to write and its writer lock file cannot be written, then the CLI MUST exit 4.

**Tests:** `device/working-copy.test.ts › refuses to open for writing a store whose lock file cannot be written, and still reads it`.

## A store that cannot be read

### `cli/store-damaged-names`

When the CLI refuses a store `store_damaged`, the CLI MUST name the store's path.

**Reason:** damage met part way through a read does not know which file it is in. The CLI names the store it was given, and an app asks the binding to check the store, which names it.

**Tests:** `device/damaged-store.test.ts › refuses a damaged store store_damaged, naming it and the writes its queue holds, and leaves it as it was`.

### `cli/store-damaged-says`

When the CLI refuses a store `store_damaged`, the CLI MUST say how many writes its queue holds that the server has not taken, waiting, blocked, refused or dead, or that its queue cannot be read whole.

**Tests:** `device/damaged-store.test.ts › refuses a damaged store store_damaged, naming it and the writes its queue holds, and leaves it as it was`, `› says a damaged store's queue cannot be read whole where its rows do not read`.

## Reads from a copy

### `cli/edge-get-unheld`

If a read of one edge by id names an edge its copy does not hold, then the CLI MUST refuse it `not_found` with `not_held` as the envelope's `local` code.

**Tests:** `device/batch-reads.test.ts › answers one edge, many in the order named, and refuses one not held`.

### `cli/view-cli-selection`

When a caller narrows `device items list` or `device search` by a saved view, the CLI MUST accept `--view` and refuse `--folder` as an unknown option.

**Tests:** `device/views.test.ts › accepts --view and refuses the removed --folder option`.

## Writes that wait for other writes

### `cli/command-queued-holds`

When the CLI queues a write that depends on others and prints it as text, the CLI MUST print how many writes it depends on after `waiting on`.

**Tests:** `device/queue.test.ts › says in words which writes hold a queued write`, `› says in words what the writes of an attached or added file wait on, counting writes queued before them`.

### `cli/command-queued-after`

When the CLI queues a write that follows another and prints it as text, the CLI MUST print the write it follows after `after`.

**Tests:** `device/queue.test.ts › says in words which writes hold a queued write`.

### `cli/command-queue-waiting`

When the CLI prints the queue as text and exactly one of the writes a write depends on has no verdict, is `blocked`, or is a create refused onto an item its natural key names that no read has found yet, the CLI MUST name that write after `waiting on`.

**Tests:** `device/queue.test.ts › says in words which writes hold a queued write`, `› holds a write made to a refused create's item until a read finds the item its natural key names`, `› says in words what the writes of an attached or added file wait on, counting writes queued before them`.

### `cli/command-queue-not-waiting`

When the CLI prints the queue as text and every write a write depends on is answered `accepted`, `merged`, `conflicted` or `refused`, is `dead`, or is no longer in the queue, and none is a create refused onto an item that no read has found yet, the CLI MUST NOT print `waiting on` for it.

**Reason:** a dependency with such a verdict, or one withdrawn or discarded, no longer holds the write, though `depends_on` still names it.

**Tests:** `device/queue.test.ts › says in words which writes hold a queued write`, `› discards a refused create no read can land, refusing unsent the writes waiting on it`.

### `cli/command-queue-unlanded`

When the CLI prints the queue as text, the CLI MUST print on the line of each create refused onto an item its natural key names that no read has found yet `its natural key names <id>, which no read has found; discard it to refuse the writes waiting on it`, with that item's id for `<id>`.

**Reason:** nothing but a read that finds the item or a discard (`queue-and-verdicts/discard-unlanded-takes-out`) takes such a create, or the writes waiting on it, out of the queue.

**Tests:** `device/queue.test.ts › discards a refused create no read can land, refusing unsent the writes waiting on it`.

### `cli/command-queue-after`

When the CLI prints the queue as text, the CLI MUST name after `after` the write each write follows.

**Tests:** `device/queue.test.ts › says in words which writes hold a queued write`.

## Discarding a refused write

### `cli/discard-synced-directory`

When the CLI answers as text that it discarded a write from a synced directory's store, the CLI MUST say that the next pull writes the item over the file, or removes the file where its item has left the folder.

**Reason:** the discard lets go of what the person typed in the file (`folder-files/refusal-discarded`), and the file still shows it until that pull.

**Tests:** `device/folders-identity.test.ts › lets go of a refused %s once its write is discarded, and writes the item over the file`.

### `cli/discard-other-store`

When the CLI answers as text that it discarded a write from a store that is not a synced directory's, the CLI MUST NOT name a pull or a file.

**Tests:** `device/queue.test.ts › keeps a refused write's body through a clearing, until it is discarded by id`.

## The CLI's drain

What the CLI prints and exits with for a drain.

### `cli/command-drain-report`

When a drain ends with a report and the CLI prints JSON, the CLI MUST print the whole report on standard output and nothing on standard error but the warning of `cli/command-cleartext-warning` and the line of `cli/command-write-line`.

**Tests:** `device/cli-outcomes.test.ts › keeps the complete $label drain report with exit $exit`, `› preserves answered writes before an interrupted later write`.

### `cli/command-exit-stopped`

When a drain stops because a refused credential parked the queue, the CLI MUST exit 5.

**Tests:** `device/cli-outcomes.test.ts › keeps the complete $label drain report with exit $exit`.

### `cli/command-exit-undelivered`

When a drain that a refused credential did not stop reports `unavailable` or a write `undelivered`, the CLI MUST exit 3.

**Tests:** `device/cli-outcomes.test.ts › keeps the complete $label drain report with exit $exit`, `› preserves answered writes before an interrupted later write`, `› exits 3 for a pass the server could not finish that left nothing undelivered`, `› exits 3 for a write left undelivered by a pass the server finished`.

### `cli/command-exit-done`

When a drain reports neither `stopped`, nor `unavailable`, nor a write `undelivered`, the CLI MUST exit 0, whatever verdicts the drain reached.

**Tests:** `device/cli-outcomes.test.ts › reports completed refusals separately and keeps exit zero`.

### `cli/command-refused-count`

When a drain refuses writes and the CLI prints its report as text, the CLI MUST print how many it refused as `refused <n> write(s)`.

**Tests:** `device/cli-outcomes.test.ts › reports completed refusals separately and keeps exit zero`.

## A renewal a drain meets

### `cli/command-renewal-error`

When a failed renewal ends a drain, the CLI MUST print the failure as its error on standard error and nothing on standard output.

**Tests:** `device/cli-outcomes.test.ts › ends the drain on a renewal that ends locally, keeping the answers before it and the write it met`.

### `cli/command-renewal-signed-out`

When a drain ends because renewing the credential finds the person signed out, the CLI MUST report `signed_out` with `server` null and exit 5.

**Reason:** the error says the sign-in on this machine has ended, which is not a server's answer to the write.

**Tests:** `device/cli-outcomes.test.ts › ends the drain on a renewal that ends locally, keeping the answers before it and the write it met`.

## Held open

### `cli/command-follow-interrupted`

When `follow` is interrupted, the CLI MUST end it with its report, as when its time is up.

**Tests:** `device/catch-up.test.ts › prints its report when interrupted, as it does when its time is up`.

### `cli/command-follow-reader-gone`

When the reader of `follow`'s output has gone, the CLI MUST end the follow.

**Tests:** `device/catch-up.test.ts › ends a follow whose reader has gone, rather than going on untold`.

## Watched

### `cli/command-watch-failed`

If a watch fails, then the CLI MUST end `watch` with the error that failed it.

**Reason:** no hydration or catch-up in the command's own process would start the watch again.

**Tests:** `device/watch.test.ts › tells the server is reachable when the stream ends on the server's own answer, then that it failed`.

### `cli/reader-watch-no-hydration-hint`

While a store is opened to read, when a caller runs `device watch` before a first hydration, the CLI MUST omit the hint to hydrate first.

**Reason:** a reader watches local saves without holding the writer handle or asking the server, so hydration is not needed.

**Tests:** `device/reader-watch-live.test.ts › tells a never-hydrated reader about a concurrent save without a hydration warning or server contact`.

## Stopping a long call

### `cli/command-stopped-exit`

When a hydration, a catch-up or a drain that the CLI stopped on Ctrl-C ends `canceled`, the CLI MUST exit with status 3.

**Tests:** `device/stop.test.ts › ends it between pages, leaving a copy marked partial and a queue that is as it was`, `› ends it while it waits on a stream, keeping the cursor it had`, `› ends it without waiting on the write in flight, which the next drain sends again under its key`.

### `cli/command-second-ctrl-c`

When the CLI receives a second Ctrl-C before the call has stopped, the CLI MUST end the process at once with status 130.

**Tests:** `device/stop.test.ts › ends the process on a second Ctrl-C, where a first one waits for the call to notice`.

### `cli/command-changes-interrupted`

When `marfa device changes` is interrupted after it reports that it is watching, the CLI MUST end it with status 130.

**Reason:** a helper that is told to stop is not one whose time ran out, which ends with status 0, and a caller tells the two apart by the status.

**Tests:** `device/working-copy.test.ts › ends a changes helper with status 130 when interrupted, where one whose time is up ends with 0`.

## Adding a file that Marfa already holds

`items add` and `items attach` hash a regular file, ask `POST /items/blobs` whether an item already holds those bytes, and then upload the path. `--if-duplicate` says what to do when that lookup returns a match: `ask`, the default, `add` or `skip`. A match is by the file's SHA-256 hash alone, among the items the key can read, so the same bytes under another name match and a file of the same name with other bytes does not. The lookup returns at most 20 matching items for a hash and says whether there are more, so the CLI names the items the lookup returned and says when it returned only some. A file that is not a regular file, such as a pipe, is uploaded without that lookup, as is a path that names a descriptor or a device, such as `/dev/stdin`. A file that changes between the check and the upload is still added.

### `cli/add-file-duplicate-check`

When a person runs `items add` or `items attach` with a regular file and `--if-duplicate` is not `add`, if the file's path does not name a descriptor or a device, then the CLI MUST ask `POST /items/blobs` for the SHA-256 hash of the bytes it read before it uploads that file.

**Reason:** The CLI can report a match before uploading the file or creating another item. A file that is not a regular file, and a path that names a descriptor or a device, is `cli/add-file-duplicate-stream`.

**Tests:** `cli/duplicate-file.test.ts › adds a file no item holds without a word, after asking which items hold its hash`, `cli/duplicate-file.test.ts › adds nothing under --if-duplicate skip and reports the item that holds the file, and adds a file no item holds`.

### `cli/add-file-duplicate-none-adds`

When the lookup returns no match, the CLI MUST add the file.

**Tests:** `cli/duplicate-file.test.ts › adds a file no item holds without a word, after asking which items hold its hash`, `cli/duplicate-file.test.ts › adds nothing under --if-duplicate skip and reports the item that holds the file, and adds a file no item holds`, `cli/duplicate-file.test.ts › adds a file that changes while it is checked, and still adds one whose new bytes are already held`.

### `cli/add-file-duplicate-none-silent`

When the lookup returns no match and the upload answers the hash the CLI asked about, the CLI MUST write nothing about the check to standard error.

**Reason:** A lookup that fails is a different case, and the CLI says so (`cli/add-file-duplicate-lookup-says`). A file that changes after the lookup is `cli/add-file-duplicate-changed`.

**Tests:** `cli/duplicate-file.test.ts › adds a file no item holds without a word, after asking which items hold its hash`.

### `cli/add-file-duplicate-ask-names`

While standard input and standard error of the CLI are terminals and `--json` is not given, where `--if-duplicate` is `ask`, when a person runs `items add` or `items attach` with a file and the lookup returns a match, the CLI MUST name the title, type and id of each item it returned.

**Tests:** `cli/duplicate-file.test.ts › asks at a terminal, names each match and adds the file on yes`.

### `cli/add-file-duplicate-ask-terminal`

While standard input and standard error of the CLI are terminals and `--json` is not given, where `--if-duplicate` is `ask`, when a person runs `items add` or `items attach` with a file and the lookup returns a match, the CLI MUST ask `Add it anyway? [y/N]` before it uploads the file.

**Tests:** `cli/duplicate-file.test.ts › asks at a terminal, names each match and adds the file on yes`.

### `cli/add-file-duplicate-ask-yes`

When a person answers `y` or `yes` to `Add it anyway? [y/N]` and the upload answers the hash the CLI asked about, the CLI MUST add the file.

**Reason:** Yes applies to the bytes that were checked. A file that changes before the upload is still added (`cli/add-file-duplicate-changed`).

**Tests:** `cli/duplicate-file.test.ts › asks at a terminal, names each match and adds the file on yes`.

### `cli/add-file-duplicate-ask-declined`

When a person answers `Add it anyway? [y/N]` with anything but `y` or `yes` before the CLI uploads the file, the CLI MUST upload nothing.

**Reason:** The decision uses the hash of the bytes that were read, so a path replaced during the lookup uploads nothing.

**Tests:** `cli/duplicate-file.test.ts › adds nothing at a terminal on anything but yes, and reports the item that holds the file`.

### `cli/add-file-duplicate-no-terminal`

While standard input or standard error of the CLI is not a terminal, or `--json` is given, where `--if-duplicate` is `ask`, when a person runs `items add` or `items attach` with a file and the lookup returns a match, the CLI MUST add the file without asking.

**Reason:** A script or an agent cannot answer, and a command that waited for it would hang.

**Tests:** `cli/duplicate-file.test.ts › adds a file an item holds where no terminal can be asked, names the match on standard error and carries it under duplicates`.

### `cli/add-file-duplicate-no-terminal-says`

While standard input or standard error of the CLI is not a terminal, or `--json` is given, where `--if-duplicate` is `ask`, when the CLI adds a file and the upload answers the hash a lookup matched, the CLI MUST write one line to standard error that names each item that lookup returned.

**Reason:** A person who reads the log afterward can see the file was already there.

**Tests:** `cli/duplicate-file.test.ts › adds a file an item holds where no terminal can be asked, names the match on standard error and carries it under duplicates`.

### `cli/add-file-duplicate-json-matches`

Where `--json` is given, when the CLI adds or skips a file, the CLI MUST set `duplicates` to the items a lookup returned and whether there are more exactly when that lookup matched the bytes it added or skipped.

**Tests:** `cli/duplicate-file.test.ts › adds a file an item holds where no terminal can be asked, names the match on standard error and carries it under duplicates`, `cli/duplicate-file.test.ts › adds a file no item holds without a word, after asking which items hold its hash`, `cli/duplicate-file.test.ts › adds a file that changes while it is checked, and still adds one whose new bytes are already held`, `cli/duplicate-file.test.ts › adds nothing under --if-duplicate skip and reports the item that holds the file, and adds a file no item holds`.

### `cli/add-file-duplicate-skip`

Where `--if-duplicate` is `skip`, when the lookup returns a match before the CLI uploads the file, the CLI MUST upload nothing.

**Tests:** `cli/duplicate-file.test.ts › adds nothing under --if-duplicate skip and reports the item that holds the file, and adds a file no item holds`, `cli/duplicate-file.test.ts › checks an attached file the same way, and attaches nothing when skipped`, `cli/duplicate-file.test.ts › skips a held file when its path is replaced during the lookup, and uploads nothing`, `cli/duplicate-file.test.ts › adds the bytes a replaced path holds after the lookup, and skips a held file whose path is replaced`.

### `cli/add-file-duplicate-held-reports`

When the CLI creates no item because the lookup returns a match and `--json` is not given, the CLI MUST say that Marfa already holds a file with the same contents as this one when it was checked and print the id of each item that lookup returned.

**Tests:** `cli/duplicate-file.test.ts › adds nothing at a terminal on anything but yes, and reports the item that holds the file`, `cli/duplicate-file.test.ts › adds nothing under --if-duplicate skip and reports the item that holds the file, and adds a file no item holds`.

### `cli/add-file-duplicate-held-json`

When the CLI creates no item because the lookup returns a match and `--json` is given, the CLI MUST print `added` as `false` with the items that lookup returned and whether there are more under `duplicates`.

**Tests:** `cli/duplicate-file.test.ts › adds nothing under --if-duplicate skip and reports the item that holds the file, and adds a file no item holds`.

### `cli/add-file-duplicate-held-exit`

When the CLI creates no item because the lookup returns a match, the CLI MUST exit with status 0.

**Reason:** Skipping a match or declining the prompt is an expected outcome.

**Tests:** `cli/duplicate-file.test.ts › adds nothing at a terminal on anything but yes, and reports the item that holds the file`, `cli/duplicate-file.test.ts › adds nothing under --if-duplicate skip and reports the item that holds the file, and adds a file no item holds`.

### `cli/add-file-duplicate-add`

Where `--if-duplicate` is `add`, when a person runs `items add` or `items attach` with a file, the CLI MUST add the file without asking `POST /items/blobs` and write nothing about a check.

**Reason:** The person chose to add it, so the check has nothing to change.

**Tests:** `cli/duplicate-file.test.ts › adds under --if-duplicate add without asking which items hold the file`, `cli/duplicate-file.test.ts › adds a stream without checking it, and adds one under --if-duplicate add without a warning`, `› adds redirected standard input from a file without checking it, for ask and skip, and adds it under --if-duplicate add without a warning`.

### `cli/add-file-duplicate-lookup-failed`

If the CLI's request to `POST /items/blobs` fails, or its answer is not exactly one entry for the hash asked whose items each have a non-empty string `id`, a non-empty string `type` and a present `title` that is a string or null, or whose `more` is not a boolean, or that entry holds more than 20 items, or `more` is true while it holds fewer than 20, then the CLI MUST add the file.

**Reason:** A check that cannot be made must never stop a person from saving a file, and an answer that contradicts `items/blobs` or `items/blobs-list` proves nothing about the file.

**Tests:** `cli/duplicate-file.test.ts › adds the file and says the check could not be made when the lookup fails`, `cli/duplicate-file.test.ts › treats an answer that is not a whole lookup as a failed lookup, and adds the file`, `cli/duplicate-file.test.ts › believes a full page of holders and treats a contradictory more as a failed lookup`.

### `cli/add-file-duplicate-lookup-says`

If the CLI asks `POST /items/blobs` and the request fails or the answer is not a whole lookup, then the CLI MUST write one line to standard error that says the check could not be made.

**Tests:** `cli/duplicate-file.test.ts › adds the file and says the check could not be made when the lookup fails`, `cli/duplicate-file.test.ts › treats an answer that is not a whole lookup as a failed lookup, and adds the file`, `cli/duplicate-file.test.ts › believes a full page of holders and treats a contradictory more as a failed lookup`.

### `cli/add-file-duplicate-stream`

Where `--if-duplicate` is not `add`, when a person runs `items add` or `items attach` with a file that is not a regular file, or whose path names a descriptor or a device, the CLI MUST add the file without asking `POST /items/blobs` and write one line to standard error that says a stream cannot be checked.

**Reason:** A pipe, a fifo, or a path under `/dev/` such as `/dev/stdin` can be read once, so hashing it would consume the upload.

**Tests:** `cli/duplicate-file.test.ts › adds a stream without checking it, and adds one under --if-duplicate add without a warning`, `› adds redirected standard input from a file without checking it, for ask and skip, and adds it under --if-duplicate add without a warning`.

### `cli/add-file-duplicate-changed`

When an upload answers with a hash other than the hash the CLI asked `POST /items/blobs` about, the CLI MUST add the file, ask `POST /items/blobs` no further time, and write one line to standard error saying the file changed while it was being checked.

**Tests:** `cli/duplicate-file.test.ts › adds a file that changes while it is checked, and still adds one whose new bytes are already held`, `cli/duplicate-file.test.ts › adds the bytes a replaced path holds after the lookup, and skips a held file whose path is replaced`.

### `cli/add-file-duplicate-upload-once`

When a person runs `items add` or `items attach` with a file, the CLI MUST upload that file at most once.

**Tests:** `cli/duplicate-file.test.ts › adds a file no item holds without a word, after asking which items hold its hash`, `cli/duplicate-file.test.ts › adds a file that changes while it is checked, and still adds one whose new bytes are already held`, `cli/duplicate-file.test.ts › adds a stream without checking it, and adds one under --if-duplicate add without a warning`, `› adds redirected standard input from a file without checking it, for ask and skip, and adds it under --if-duplicate add without a warning`.

### `cli/add-file-duplicate-file-name`

When the CLI prints a file name or an item title without `--json`, if that name or title holds a control character, then the CLI MUST print each such character as an escape.

**Reason:** A file name or a title can hold a newline or an escape sequence that would move the cursor or erase a line of what the person reads. `--json` carries the title as JSON, unchanged.

**Tests:** `cli/duplicate-file.test.ts › prints a file name or an item title that holds a newline or an escape sequence without either`.

### `cli/add-file-duplicate-unreadable`

If the file cannot be read, then the CLI MUST fail with an error naming the file and send no upload.

**Tests:** `cli/duplicate-file.test.ts › fails on a file it cannot read, naming the file, before any upload`.

## Reading in a time zone

### `cli/time-zone-sent`

When `marfa items list`, `marfa items bulk-action`, `marfa search`, `marfa views items`, `marfa views groups` or `marfa rows groups` is given `--time-zone`, the CLI MUST send it as the operation's `time_zone`.

**Reason:** a script that needs the same day wherever it runs names one, such as `--time-zone UTC`.

**Tests:** `cli/time-zone.test.ts › reads a relative date in the zone each command names`, `› groups rows by the day in the machine's own zone, and in the zone the command names`.

### `cli/time-zone-own`

When `marfa views groups` or `marfa rows groups` is given no `--time-zone`, the CLI MUST send the IANA time zone of the machine it runs on, and not leave the operation to its default of UTC.

**Reason:** today is the reader's (`search-and-filters/relative-time-zone`), and the reader is at this terminal. `TZ` sets the machine's zone for one command, and `marfa device` reads in the same zone (`device/relative-date-zone`).

**Tests:** `cli/time-zone.test.ts › counts from today in the machine's own zone where no command names one`, `› groups rows by the day in the machine's own zone, and in the zone the command names`.

### `cli/time-zone-own-filter`

When `marfa items list`, `marfa items bulk-action`, `marfa items export` or `marfa search` is given a `--filter` that holds a relative date (`search-and-filters/relative-form`), or `marfa views items` or `marfa items export --view` a view whose `query.filter` holds one, and no `--time-zone`, the CLI MUST send the IANA time zone of the machine it runs on, and not leave the operation to its default of UTC.

**Reason:** at 20:00 in New York it is already tomorrow in UTC, so a bulk action on what is due before today would take what is due today.

**Tests:** `cli/time-zone.test.ts › counts from today in the machine's own zone where no command names one`, `› reads a view before its items or an export of them, and sends a time zone only where its filter counts from today`.

### `cli/time-zone-left-out`

When `marfa items list`, `marfa items bulk-action`, `marfa items export`, `marfa search` or `marfa views items` is given no `--time-zone`, and neither its `--filter` nor the `query.filter` of the view it names holds a relative date, the CLI MUST send no `time_zone`.

**Reason:** the command then works with a server that does not know `time_zone`.

**Tests:** `cli/time-zone.test.ts › sends no time zone where nothing it sends counts from today`, `› reads a view before its items or an export of them, and sends a time zone only where its filter counts from today`.

### `cli/time-zone-view-refused`

If the server refuses the read of a view that `marfa views items` or `marfa items export --view` makes to learn whether its filter holds a relative date, then the CLI MUST fail with that refusal.

**Tests:** `cli/time-zone.test.ts › reads a view before its items or an export of them, and sends a time zone only where its filter counts from today`.

### `cli/time-zone-rule-utc`

Where `TZ` holds a rule that stays at UTC, such as `UTC0`, when a command sends the machine's time zone, the CLI MUST send `UTC`.

**Tests:** `cli/time-zone.test.ts › sends UTC for a rule in TZ that stays there, and refuses any other rule where it would send a zone`.

### `cli/time-zone-unnamed`

If a command would send the machine's time zone and that zone has no IANA name, as with a rule in `TZ` such as `EST5`, then the CLI MUST exit 2 with `usage` and an error that names `--time-zone`, and not send the operation.

**Reason:** the server takes a zone by its name. The zone the platform names is another one than the rule sets, so a bulk action would count from another day than the person at the terminal meant. A command that sends no zone still runs (`cli/time-zone-left-out`).

**Tests:** `cli/time-zone.test.ts › sends UTC for a rule in TZ that stays there, and refuses any other rule where it would send a zone`.

## Terminal output

The CLI draws bold and color for the lines a person reads, on a terminal.

### `cli/no-escape-off-terminal`

If a standard stream of the CLI is not a terminal, or `NO_COLOR` is set and not empty, or `TERM` is `dumb`, or `--json` is given, then the CLI MUST write no escape character (U+001B) of its own to that stream.

**Reason:** An agent runs the CLI with no terminal and reads whatever it is sent, up to a limit, and a character that moves a cursor or sets a color is noise to it. Each stream is judged on its own, and a color never carries a meaning its words do not. The fixtures give the CLI no terminal, so the `NO_COLOR`, `TERM` and terminal halves are held by the CLI's own tests, which use a pseudo-terminal.

**Tests:** `device/contract.test.ts › writes no escape character to a stream that is not a terminal, with NO_COLOR set, or under --json`.

## A reader that goes away

A command's standard output is closed when whatever reads it stops, such as `head` once it has its lines or a pager that a person quits.

### `cli/output-closed-finishes`

When standard output is closed while a command that changes something runs, other than a command `cli/output-closed-follow` names or one writing a file's bytes to standard output, the CLI MUST finish the command's work and exit with the code that work earns.

**Reason:** a reader that stops says nothing about the work, so a command that stopped there would leave a bin half emptied and report success.

**Tests:** `cli/item-summaries.test.ts › empties the whole bin when its reader goes away after the first line`, `› exits with the code an emptying earned when nothing reads what it prints`, `cli/app-data.test.ts › deletes all of an app's data when nothing reads what it prints`, `cli/cloud.test.ts › starts the link and follows it to the end though nothing reads the notice before it`.

### `cli/output-closed-stderr`

When standard output and standard error are both closed while a command that changes something runs, the CLI MUST exit with the code it would exit with were they open.

**Tests:** `cli/item-summaries.test.ts › empties the whole bin and exits 0 with standard output and standard error both closed`, `› exits with the code an emptying earned when nothing reads what it prints`.

### `cli/output-closed-read`

When a command that only reads cannot print its answer because standard output is closed, the CLI MUST exit 0 and print no error.

**Tests:** `cli/exits.test.ts › ends a command that only reads with exit 0 and nothing on standard error`.

### `cli/output-closed-follow`

When standard output is closed while `marfa events`, `device follow`, `device watch`, `device changes` or `folders watch` runs, the CLI MUST stop at the first line it cannot print and exit 0.

**Reason:** a follow has no end of its own to reach, so one that nothing reads would run until a person finds it.

**Tests:** `cli/exits.test.ts › stops a follow at the first change it cannot print, and exits 0`, `› stops a folder watch at the first pass it cannot print, and exits 0`, `› ends a command that only reads with exit 0 and nothing on standard error`.

### `cli/output-closed-import-saves`

When standard output is closed before `marfa items import --yes` or `rows import --yes` prints its preview, the CLI MUST save what the preview holds.

**Tests:** `cli/items-transfer.test.ts › saves under --yes when nothing reads the preview, with standard error closed too`.

### `cli/output-closed-import-asks`

If standard output is closed where `marfa items import` or `rows import` would ask whether to save, then the CLI MUST save nothing, cancel the transfer, say so on standard error and exit 2.

**Reason:** the person cannot have seen what they would agree to.

**Tests:** `cli/items-transfer.test.ts › saves nothing and cancels the transfer where it would ask about a preview nothing reads`.

## Prompts that hide what is typed

A hidden prompt asks at the terminal for a secret, a password or a code. It takes one line, or many for a connector's setting whose `multiline` is `true`. A terminal that marks a paste says where pasted text starts and ends once a program turns bracketed paste on.

### `cli/hidden-prompt-says`

When the CLI asks at a hidden prompt, the CLI MUST say that what is typed isn't shown.

**Tests:** `cli/plugins-first-run.test.ts › takes a pasted list whole at a hidden prompt, a blank line in it too, and leaves the shell nothing to run`.

### `cli/hidden-prompt-paste`

While a hidden prompt that takes many lines waits at a terminal that marks a paste, the CLI MUST take everything that is pasted as part of the answer, empty lines included.

**Reason:** a pasted list often holds empty lines, and an answer that ended at one would lose the rest.

**Tests:** `cli/plugins-first-run.test.ts › takes a pasted list whole at a hidden prompt, a blank line in it too, and leaves the shell nothing to run`, `cli/connector-settings.test.ts › gives a secret of one line the first line pasted at a terminal and throws the rest away, saying so, and one of many lines every line`.

### `cli/hidden-prompt-ends`

When an empty line arrives at a hidden prompt that takes many lines and other input follows it at once, the CLI MUST NOT end the answer there.

**Reason:** a terminal that marks no paste sends a pasted list as if it were typed, and a person who ends the answer types nothing at once after it.

**Tests:** `cli/plugins-first-run.test.ts › takes a pasted list whole at a hidden prompt, a blank line in it too, and leaves the shell nothing to run`.

### `cli/hidden-prompt-unread`

When a hidden prompt has its answer, the CLI MUST throw away the input that the terminal still holds before it gives the terminal back.

**Reason:** the shell would otherwise run what is left of a paste and keep it in its history, secrets included.

**Tests:** `cli/connector-settings.test.ts › gives a secret of one line the first line pasted at a terminal and throws the rest away, saying so, and one of many lines every line`.

### `cli/hidden-prompt-unread-said`

If the CLI throws away text that followed the line it took at a hidden prompt, then the CLI MUST say that it kept only the first line and threw the rest away.

**Tests:** `cli/connector-settings.test.ts › gives a secret of one line the first line pasted at a terminal and throws the rest away, saying so, and one of many lines every line`.

## Telemetry

The command line reports a run only as a trace over OTLP, to the collector the standard `OTEL_EXPORTER_OTLP_*` settings name.

### `cli/cli-trace-endpoint`

When neither `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` nor `OTEL_EXPORTER_OTLP_ENDPOINT` is set, the CLI MUST send no trace.

**Reason:** A trace needs a collector to go to, and with nothing set the CLI sends nothing at all.

**Tests:** `device/cli-telemetry.test.ts › sends no trace when no OTLP endpoint is set, and one when it is`.

### `cli/cli-otlp-only`

When a command ends in a failure, the CLI MUST send no report of it to any address other than the one an `OTEL_EXPORTER_OTLP_*` setting names, whatever `MARFA_POSTHOG_HOST` and `MARFA_POSTHOG_PROJECT_TOKEN` hold.

**Reason:** The CLI has no instance to hold settings, and the OTLP variables are the standard ones. A PostHog host in its environment is not a place it sends to.

**Tests:** `device/cli-telemetry.test.ts › sends a failed command's report to the OTLP endpoint alone, whatever PostHog settings are set`.

### `cli/cli-telemetry-disabled`

When `OTEL_SDK_DISABLED` is `true`, the CLI MUST send no trace.

**Tests:** `device/cli-telemetry.test.ts › sends nothing when the SDK is disabled, with an endpoint or without`.

## The docs site

`marfa docs` reads the public docs site, `https://docs.marfa.so` unless `MARFA_DOCS_URL` names another. The docs site is not a Marfa instance: the command needs no server, working copy or key to read it.

### `cli/docs-site`

When `marfa docs` sends a request, the CLI MUST send it to the address in `MARFA_DOCS_URL` where that holds more than white space, whatever `MARFA_API_URL` holds.

**Reason:** an agent can read the docs before it has a server, a working copy or a key.

**Tests:** `device/contract.test.ts › reads the docs site, which names no contract and is sent no credential`.

### `cli/docs-paths`

When `marfa docs` reads the docs site, the CLI MUST read a page from `/<path>.md`, a search from `/api/docs/search` and the list of pages from `/api/docs/topics`.

**Tests:** `device/contract.test.ts › reads the docs site, which names no contract and is sent no credential`.

### `cli/docs-no-credential`

When `marfa docs` sends a request to the docs site, the CLI MUST send no credential, whatever `MARFA_API_KEY` holds.

**Reason:** the docs site has no keys, so a credential sent to it would reach a host that never asked for one.

**Tests:** `device/contract.test.ts › reads the docs site, which names no contract and is sent no credential`.

### `cli/docs-no-contract`

When the docs site answers `marfa docs` naming no contract, the CLI MUST read the answer.

**Reason:** the docs site names no contract, so the check the CLI holds a server's answers to would refuse every page.

**Tests:** `device/contract.test.ts › reads the docs site, which names no contract and is sent no credential`.

### `cli/docs-page-missing`

If the docs site answers `404` for the page `marfa docs` is given, then the CLI MUST exit 1 with `docs_page_not_found`, naming the path.

**Reason:** a retry does not change a missing page. The message points to `marfa docs search`, where an agent that guessed a path can find the page it meant.

**Tests:** `device/contract.test.ts › reads the docs site, which names no contract and is sent no credential`, `› names the page a docs site does not hold, and the site that answers with a fault`.

### `cli/docs-unreachable`

If the docs site cannot be reached, or answers with a server fault or a status the CLI does not read, then the CLI MUST exit 3 with `docs_unreachable`, naming the site's address.

**Reason:** a refused connection, a read that timed out and a `5xx` are statements about the environment rather than about the page asked for, and clear without anybody doing anything.

**Tests:** `device/contract.test.ts › reads the docs site, which names no contract and is sent no credential`, `› names the page a docs site does not hold, and the site that answers with a fault`.

### `cli/docs-page-names`

When `marfa docs` is given a page by its path, with or without leading and trailing slashes, a leading `docs/`, a trailing `.md`, a query or a fragment, or by the whole `http` or `https` address of the page, the CLI MUST read the one page at `/<path>.md`.

**Tests:** `device/contract.test.ts › reads one docs page however it is named: with a slash, under docs/, with .md, or by its address`.

### `cli/docs-search-miss`

When `marfa docs search` receives no hit and `--json` is not given, the CLI MUST print that no page matches, then the titles and paths of the pages whose title, path or description hold words of the query when the docs site lists any, then the line "`marfa docs topics` lists every page.", and exit 0.

**Reason:** an agent that searched for a word the docs do not use has no next step in a bare "no match". A site that cannot list its pages still gets the plain miss, because the search itself succeeded.

**Tests:** `device/contract.test.ts › helps a docs search that finds nothing, and reads one section of a page`.

### `cli/docs-search-miss-json`

Where `--json` is given, when `marfa docs search` receives no hit, the CLI MUST print the answer of the docs site and send no request to `/api/docs/topics`.

**Reason:** the answer of a search keeps one shape whether or not it found something, and a script reading it asked for nothing else.

**Tests:** `device/contract.test.ts › helps a docs search that finds nothing, and reads one section of a page`.

### `cli/docs-section`

When `marfa docs` is given a page and `--section` with the text or the anchor of one of the page's Markdown headings, in any case, the CLI MUST print the page from that heading up to the next heading of the same depth or a higher one, and where `--json` is given, report that text in `markdown` and the heading asked for in `section`.

**Reason:** the changelog is longer than any agent needs to read to learn what one command does, and the site needs no change because the page is cut where it is read.

**Tests:** `device/contract.test.ts › helps a docs search that finds nothing, and reads one section of a page`.

### `cli/docs-section-missing`

If the page `marfa docs` is given has no heading named by `--section`, then the CLI MUST exit 1 with `docs_section_not_found`, naming the page and listing the page's headings.

**Reason:** a retry does not change a heading the page lacks, and the list is the next step for an agent that guessed the wording.

**Tests:** `device/contract.test.ts › helps a docs search that finds nothing, and reads one section of a page`.

### `cli/docs-json-refused`

If the docs site answers a success to `marfa docs search` with anything but a JSON object whose `hits` is an array of hits that each carry a `title` and a `url`, or to `marfa docs topics` with anything but a JSON object whose `pages` is an array of pages that each carry a `title` and a `url`, then the CLI MUST exit 3 with `decoding`, printing nothing to standard output.

**Reason:** an answer the CLI cannot read is not a refusal and not a lost connection, and printing it would pass a proxy's or a catch-all page's words off as the docs.

**Tests:** `device/contract.test.ts › exits 3 with decoding for a docs search or topics answer that is not the JSON read, printing none of it`.

### `cli/docs-html`

If the docs site answers a page `marfa docs` asked for as `text/html`, then the CLI MUST exit 3 with `decoding`, printing nothing to standard output.

**Reason:** a site's catch-all page is never the page asked for.

**Tests:** `device/contract.test.ts › exits 3 with decoding for a docs page served as HTML, printing none of it`.

### `cli/docs-too-large`

If the body of a success the docs site answers `marfa docs` with is larger than 10 MiB, which is 10,485,760 bytes, then the CLI MUST exit 3 with `decoding`, printing nothing to standard output.

**Reason:** a page or the list of pages is far smaller, so a body that large is not what the CLI asked for, and a retry does not change it. It is not `docs_unreachable`, which says the site may answer next time.

**Tests:** `device/contract.test.ts › exits 3 with decoding for a docs answer larger than the command reads`.

### `cli/docs-not-utf8`

If the body of a success the docs site answers `marfa docs` with is not UTF-8, then the CLI MUST exit 3 with `decoding`, printing nothing to standard output.

**Tests:** `device/contract.test.ts › exits 3 with decoding for a docs page that is not UTF-8`.

### `cli/docs-redirect-followed`

When the docs site answers a request of `marfa docs` with a redirect that is no more than the fifth in a row, the CLI MUST follow it.

**Reason:** the docs site may move a page, and the CLI sends no credential for a redirect to carry to another host. A working copy follows no redirect from a server (`device/redirect-not-followed`).

**Tests:** `device/contract.test.ts › follows up to five redirects in a row from the docs site, and exits 3 with docs_unreachable past that`.

### `cli/docs-redirect-loop`

If the docs site answers more than five redirects in a row to one request of `marfa docs`, then the CLI MUST exit 3 with `docs_unreachable`.

**Reason:** more than five redirects in a row is a loop, which is the site failing.

**Tests:** `device/contract.test.ts › follows up to five redirects in a row from the docs site, and exits 3 with docs_unreachable past that`.

### `cli/docs-json-url`

Where `--json` is given, when `marfa docs` reads a page, the CLI MUST report in `url` the address it asked for, whether or not a redirect led it to another.

**Tests:** `device/contract.test.ts › reports the address a docs page was asked for, not the one a redirect led to`.

### `cli/docs-url-key`

If `--url`, `--key` or `--profile` is given to `marfa docs`, then the CLI MUST exit 2 with `usage` and send no request.

**Reason:** each names a Marfa server or a credential for it, and the docs site takes neither, so a person who gave one would believe it was used.

**Tests:** `device/contract.test.ts › refuses --url, --key and --profile on docs with usage, sending nothing`.

### `cli/docs-path-refused`

If the page `marfa docs` is given, once leading and trailing slashes, a leading `docs/`, a trailing `.md`, a query and a fragment are taken away, is not one or more segments divided by `/`, each of one or more ASCII letters, digits, `-`, `_`, `.` or `~` and neither `.` nor `..`, then the CLI MUST exit 1 with `invalid` and send no request.

**Reason:** a path outside that set could leave the docs site's pages or carry another request in its name.

**Tests:** `device/contract.test.ts › refuses a docs page path it does not accept with invalid, sending nothing`.

### `cli/docs-site-refused`

If `MARFA_DOCS_URL` holds more than white space and is not an `http` or `https` address with a host and no query or fragment, then the CLI MUST exit 1 with `invalid` and send no request.

**Tests:** `device/contract.test.ts › refuses a docs address that is not http or https with invalid, sending nothing`.

## A starting type definition

`marfa types scaffold` prints a definition for a type identifier and its fields. It names no server, working copy or key, and sends nothing.

### `cli/types-scaffold-prints`

When `marfa types scaffold` is given a type identifier, the CLI MUST print as JSON an object holding that `id`, the `parent` where given, a `description` that is the one given or an empty string, and `fields` with one definition for each `--field`, in the order given, holding its `type`, `required: true` where `--required` names it, the `enum_values` of an `enum` and the `items_type` of an `array`.

**Tests:** `device/types-scaffold.test.ts › prints the id, the fields in the order given, the parent and the description`.

### `cli/types-scaffold-needs-nothing`

While no server, working copy or key is named, the CLI MUST print the definition `marfa types scaffold` is asked for.

**Reason:** an agent can write a definition before it has an instance to put it on.

**Tests:** `device/types-scaffold.test.ts › needs no server, working copy or key, and sends nothing where a server is named`.

### `cli/types-scaffold-offline`

When `marfa types scaffold` runs, the CLI MUST send no request, whatever `MARFA_API_URL` and `MARFA_API_KEY` hold and whether it prints a definition or refuses.

**Reason:** a definition is written on this machine, so naming a server must not make the command contact it.

**Tests:** `device/types-scaffold.test.ts › needs no server, working copy or key, and sends nothing where a server is named`, `› refuses --url, --key, --profile and --socket with usage, sending nothing`.

### `cli/types-scaffold-no-server-options`

If `marfa types scaffold` is given `--url`, `--key`, `--profile` or `--socket`, then the CLI MUST exit 2 with `usage`.

**Reason:** the command uses none of them, so a person who gave one would believe it was used.

**Tests:** `device/types-scaffold.test.ts › refuses --url, --key, --profile and --socket with usage, sending nothing`.

### `cli/types-scaffold-id-refused`

If the identifier `marfa types scaffold` is given breaks the type grammar (`types/id-grammar`), is under a root `types/id-reserved-scope-root` names, or is under `core`, `system` or `marfa` (`types/id-reserved-namespace`), then the CLI MUST exit 1 with `invalid`, naming the reason.

**Reason:** the server would refuse a registration of the identifier, so the definition printed for it would be one nothing could register.

**Tests:** `device/types-scaffold.test.ts › refuses an id the grammar or a reserved root refuses, naming the reason`.

### `cli/types-scaffold-field-name-refused`

If a `--field` of `marfa types scaffold` names a field an item has of its own (`types/field-shadows-item`), or a field already given, then the CLI MUST exit 1 with `invalid`, naming the reason.

**Tests:** `device/types-scaffold.test.ts › refuses a field name an item has and a name given twice`.

### `cli/types-scaffold-field-type-refused`

If a `--field` of `marfa types scaffold` gives a type outside the field grammar, an `enum` with no values, or an `array` with no element type (`types/field-grammar`), or an `array` whose element type is `thumbnail` (`types/thumbnail-name`), then the CLI MUST exit 1 with `invalid`, naming the reason.

**Tests:** `device/types-scaffold.test.ts › refuses a field type outside the grammar, an enum with no values, and an array with no element type or of thumbnails`.

### `cli/types-scaffold-thumbnail-refused`

If the fields of `marfa types scaffold` include a second `thumbnail` (`types/thumbnail-one`), or a `thumbnail` named `title`, `body`, `description` or `name` (`types/thumbnail-name`), then the CLI MUST exit 1 with `invalid`, naming the reason.

**Tests:** `device/types-scaffold.test.ts › refuses a second thumbnail and a thumbnail named for a field search reads`.

### `cli/types-scaffold-parent-refused`

If the `--parent` of `marfa types scaffold` breaks the type grammar or names the type itself, then the CLI MUST exit 1 with `invalid`, naming the reason.

**Tests:** `device/types-scaffold.test.ts › refuses a parent that breaks the grammar or is the type itself`.

### `cli/types-scaffold-description-refused`

If the `--description` of `marfa types scaffold` is longer than 200 Unicode code points (`types/description-limit`), then the CLI MUST exit 1 with `invalid`, naming `description`.

**Reason:** the server refuses to register a definition with a description over the limit.

**Tests:** `device/types-scaffold.test.ts › refuses a description over 200 code points and prints one at the limit`.

### `cli/types-scaffold-parent-shape-refused`

If a `--field` of `marfa types scaffold` redeclares a field of a parent Marfa ships with another `type`, `format`, `items_type`, `searchable`, `max_length`, `max_items` or `enum_values`, or makes a field the parent requires optional (`types/child-shape`), then the CLI MUST exit 1 with `invalid`, naming the reason.

**Reason:** the server refuses such a subtype with `inheritance_violation`, so the definition would not register.

**Tests:** `device/types-scaffold.test.ts › refuses a field a shipped parent holds to another shape, or to be required`.

### `cli/types-scaffold-usage`

If a `--field` of `marfa types scaffold` is not `NAME:TYPE` or gives a third part to a type that takes none, or a `--required` names a field no `--field` gives, then the CLI MUST exit 2 with `usage`.

**Tests:** `device/types-scaffold.test.ts › refuses an option it cannot read with usage`.

### `cli/types-scaffold-declared`

The CLI MUST print, for `marfa types scaffold` given an identifier under `app`, a definition that `marfa device types declare` takes unchanged.

**Reason:** a definition written for an app's working copy is declared as it stands. A device declares only `app.*` (`device/declaration-refused`).

**Tests:** `device/types-scaffold.test.ts › declares what it printed on a working copy, unchanged`.

### `cli/types-scaffold-registered`

The CLI MUST print, for `marfa types scaffold`, a definition that `marfa types register` registers unchanged where the key may register its identifier.

**Reason:** the command exists so that a definition is not written by hand, and one that needed editing before it registered would not save that.

**Tests:** `device/types-scaffold-live.test.ts › is registered unchanged by a key that may register its id, and by no other`.

## Checking a folder of type definitions

`marfa types check` judges the item type definitions in a folder as a server judges each at registration. It names no server or key and sends nothing, so a repository that keeps type files can run it in its own checks. It reads each `*.json` file directly in the folder, named `<id>.json`, and the file named exactly `<id>.md` beside it as the type's guidance, as `marfa types register --file` does. It leaves every other file, every subfolder and every file whose name starts with a dot alone, except a Markdown file named for a type that no definition sits beside. A name is the same only when every byte is: `<id>.MD` is not `<id>.md`. It does not read edge types. It makes the rules of registration that need no instance, and leaves to a server the rules that need one: whether the type already exists, what a key may register and how large a body an instance takes.

### `cli/types-check-judges`

When `marfa types check` is given a folder, the CLI MUST report, for each `*.json` file directly in it, every problem the server's registration of the type in that file would refuse it for, each with the file, the path in the definition and the code and message the server gives, judging the type against the types the server ships and the types of the folder that passed before it, taking each type after the types of the folder that it names as its `parent` or in a table column's `type_constraints`, except a type in a loop of such names and a type that names itself.

**Reason:** a repository that keeps type files must learn at its own checks what a server would refuse, and learn all of it at once, not one refusal at a time. The files of a folder have no order, so a type is judged after the types it needs, as a person would register them. A server looks a name up only where it is a string, so a malformed name orders nothing.

**Tests:** `device/types-check.test.ts › refuses each definition a registration refuses, naming the file, the path, the code and the message`, `› refuses a loosened minimum and a reserved root`, `› passes a folder whose types name a shipped parent and each other`.

### `cli/types-check-passes`

When every file in the folder passes the folder's own checks and a server would register every definition in it, the CLI MUST exit 0 from `marfa types check`.

**Reason:** a file whose name differs from its id is refused although a server would register it, so it keeps the exit from being 0.

**Tests:** `device/types-check.test.ts › passes a folder whose types name a shipped parent and each other`.

### `cli/types-check-refused`

If `marfa types check` refuses a file in the folder, then the CLI MUST exit 1 with `invalid`, after it has reported every file.

**Tests:** `device/types-check.test.ts › refuses each definition a registration refuses, naming the file, the path, the code and the message`.

### `cli/types-check-parent-reason`

If a type in the folder names a type that is neither shipped nor accepted in the folder because it is missing, was refused or is in a loop with the type, then the CLI MUST give the type in `marfa types check` the answer a server gives with the named type absent and explain the absence beside that answer.

**Reason:** types that name one another in a loop cannot be registered in any order, so a server refuses each of them with the other absent whichever it is given first. Another fault the server finds in the type, such as an `enum` with no `enum_values`, is shown with it, and the reason the type is absent only adds to it.

**Tests:** `device/types-check.test.ts › gives a type that names an absent type the server's answer and says why beside it`.

### `cli/types-check-refused-supplies-nothing`

If `marfa types check` refuses a file in the folder, for the folder's own checks or for the server's answer, then the CLI MUST judge each type of the folder that names that file's type as the server judges it with the named type absent, and say beside the answer that the named type was refused in the folder.

**Reason:** a refused definition is never registered, so no later type can stand on it, however well the definition would otherwise hold.

**Tests:** `device/types-check.test.ts › gives a type that names an absent type the server's answer and says why beside it`.

### `cli/types-check-file-name`

If a file's definition has an `id` that is a string, the empty string included, and the file's name is not that `id` followed by `.json`, then the CLI MUST refuse the file in `marfa types check` with `file_name_mismatch`, in whatever case the name differs, before any answer of the server for the type and whatever else the type holds.

**Reason:** a plugins repository finds a type by its file name, so a name that differs from the id names another type. A definition with no `id`, or one that is not a string, has no name to compare, so the server's answer for it stands alone.

**Tests:** `device/types-check.test.ts › refuses a file name that differs from the id, including by case`.

### `cli/types-check-bad-files`

If a file in the folder cannot be read, is not valid UTF-8, is not valid JSON or is not a JSON object, then the CLI MUST refuse that file in `marfa types check` with the reason and check the other files.

**Tests:** `device/types-check.test.ts › reports unreadable and malformed files and still checks the others`.

### `cli/types-check-folder-refused`

If the path `marfa types check` is given is not a folder, then the CLI MUST exit 2 with `usage`.

**Tests:** `device/types-check.test.ts › refuses a folder that does not exist, is a file or holds no json files`.

### `cli/types-check-none-found`

If the folder `marfa types check` is given holds no `*.json` file, then the CLI MUST exit 1 with `invalid`, saying none were found.

**Reason:** a folder that was meant to hold type files and holds none would otherwise pass every check by checking nothing.

**Tests:** `device/types-check.test.ts › refuses a folder that does not exist, is a file or holds no json files`.

### `cli/types-check-offline`

When `marfa types check` runs, the CLI MUST send no request, whatever `MARFA_API_URL` and `MARFA_API_KEY` hold and whether it passes or refuses.

**Reason:** a folder is judged on this machine, so naming a server must not make the command contact it.

**Tests:** `device/types-check.test.ts › needs no server, key or keychain, and sends nothing where a server is named`.

### `cli/types-check-no-server-options`

If `marfa types check` is given `--url`, `--key`, `--profile` or `--socket`, then the CLI MUST exit 2 with `usage`.

**Reason:** the command uses none of them, so a person who gave one would believe it was used.

**Tests:** `device/types-check.test.ts › refuses --url, --key, --profile and --socket with usage, sending nothing`.

### `cli/types-check-guidance-file`

When the folder given to `marfa types check` holds a file named exactly `<name>.md` beside `<name>.json` (a link is followed to the file it names), and the definition names no `guidance` and the file can be read and holds more than white space, the CLI MUST judge the definition in `<name>.json` as a server judges a registration of it that carries the text of `<name>.md`, with its trailing whitespace removed, as its `guidance`.

**Reason:** `marfa types register --file` sends the Markdown file beside the definition as its guidance (`cli/types-guidance-file`), so a folder that passes must hold the guidance a registration would send. The text is trimmed so that an editor's final newline does not count toward the limit.

**Tests:** `device/types-check-guidance.test.ts › judges a definition with the Markdown file beside it as its guidance, trimmed as a registration trims it`, `› reads only the entry named exactly after the definition as its guidance, and follows a link`.

### `cli/types-check-guidance-refused`

If the guidance in `<name>.md` is one a server refuses at registration, because it is longer than 1,000 characters or the definition is of an `app.*` type, then the CLI MUST refuse the definition in `marfa types check` with the path `guidance` and the code and message the server gives.

**Reason:** guidance in a file is the author's own text, and a limit that only a server enforced would show only when the type is registered.

**Tests:** `device/types-check-guidance.test.ts › refuses guidance over the limit and guidance on an app type, with the server's code and message`.

### `cli/types-check-guidance-empty`

When the file `<name>.md` beside `<name>.json` can be read, holds only white space and the definition names no `guidance`, the CLI MUST judge the definition in `marfa types check` with no `guidance`.

**Tests:** `device/types-check-guidance.test.ts › judges a Markdown file that holds only whitespace as no guidance`.

### `cli/types-check-guidance-twice`

If the definition in `<name>.json` names `guidance` and the file `<name>.md` beside it can be read, then the CLI MUST refuse the definition in `marfa types check` with `guidance_named_twice`, whether or not the file holds more than white space.

**Reason:** two places for one text cannot both be right (`cli/types-guidance-ambiguous`).

**Tests:** `device/types-check-guidance.test.ts › refuses a definition that names guidance beside a Markdown file`.

### `cli/types-check-guidance-unreadable`

If the entry `<name>.md` beside `<name>.json` cannot be read, is not UTF-8, starts with a byte-order mark, or is not a regular file because it is a folder or a link that points at nothing or at something that is not a regular file, then the CLI MUST refuse the definition in `marfa types check` with `guidance_file_unreadable` and the reason, whether or not the definition names `guidance`, and check the other files.

**Reason:** a definition whose guidance cannot be read cannot be registered with `marfa types register --file` either (`cli/types-guidance-file-refused`). An unreadable file is judged first, so that a file that cannot be read is never taken for one that holds nothing.

**Tests:** `device/types-check-guidance.test.ts › refuses a Markdown file that cannot be read, is not UTF-8 or starts with a byte-order mark, and still checks the others`.

### `cli/types-check-guidance-orphan`

If a Markdown file in the folder has a name before `.md` that is a well-formed type identifier and no file `<name>.json` sits beside it, then the CLI MUST refuse that file in `marfa types check` with `guidance_file_without_definition` and exit 1.

**Reason:** a person who wrote guidance for a type believes it is registered with the type, and a file left without its definition, or named for another type, would otherwise pass without a word.

**Tests:** `device/types-check-guidance.test.ts › refuses a Markdown file named for a type that has no definition beside it`.

### `cli/types-check-guidance-refused-pair`

If `<name>.json` cannot be read or is not valid JSON and `<name>.md` sits beside it, then the CLI MUST report `<name>.md` in the `context` of the entry of `<name>.json` and give it no entry of its own.

**Reason:** the Markdown file is the guidance of a definition that was refused, not guidance for no type (`cli/types-check-guidance-orphan`).

**Tests:** `device/types-check-guidance.test.ts › reports a Markdown file beside a refused definition as paired with it, not as without a definition`.

### `cli/types-check-guidance-parent-refused`

If a type of the folder is refused for its guidance file and another type of the folder names it as its `parent`, then the CLI MUST say in the `context` of the other type that the parent was refused in this folder, and not that it is absent.

**Reason:** the parent is in the folder, so a person told it is missing would look for a file they already have.

**Tests:** `device/types-check-guidance.test.ts › tells a type whose parent was refused for its guidance file that the parent was refused in the folder`.

### `cli/types-check-no-definitions`

If the folder given to `marfa types check` holds no `*.json` file, then the CLI MUST exit 1 with `invalid` and a message that no `*.json` files were found, whether or not the folder holds Markdown files.

**Reason:** a folder of guidance with no definitions is as empty of types as an empty folder, and the Markdown files it reports are not types that were checked.

**Tests:** `device/types-check-guidance.test.ts › says no definitions were found for a folder that holds only Markdown files, and reports them`.

### `cli/types-check-markdown-other`

When a Markdown file in the folder has a name before `.md` that is not a well-formed type identifier, or its name ends in `.md` in any other letter case, the CLI MUST leave it alone in `marfa types check`.

**Reason:** a folder of type files usually holds a `README.md`.

**Tests:** `device/types-check-guidance.test.ts › leaves a Markdown file that is not named for a type alone`, `› reads only the entry named exactly after the definition as its guidance, and follows a link`.

## Plugins

A plugin's source folder holds `plugin.json` (its identity, with no version), `types/<id>.json` with `<id>.md` beside it as guidance, and `edge-types/<id>.json`. A release lists its bundles in `plugins.json`: `format`, which is 1, and `plugins`, each entry the plugin's identity fields, `version`, `has_connector`, `bundle` (its file name) and `sha256` (its bundle's digest, in hex).

### `cli/plugins-install-file`

When `marfa plugins install` is given a path, not written as a plugin's name, to a file that holds one JSON object, the CLI MUST send the file's bytes unchanged as the body of `POST /plugins` and print the server's answer.

**Reason:** a new install or update records the file's SHA-256 as its `fingerprint` (`plugins/install-fingerprint`). Submitting the installed version again, with the same bytes, returns its existing fingerprint (`plugins/update-same-version`).

**Tests:** `cli/plugins.test.ts › installs a plugin from a bundle file and from a source folder, and lists, reads and removes it`.

### `cli/plugins-mapping-set`

When `marfa plugins mapping set` is given a file that holds, as JSON or as YAML, an object with `kinds`, the CLI MUST send `PUT /plugins/{name}/connector/mapping` with those `kinds` and the file's `version`, or, where the file names none, the `version` `GET /plugins/{name}/connector/mapping` answers just before.

**Reason:** an owner edits the mapping `marfa plugins mapping show` printed, and a mapping saved since is refused (`plugins/mapping-stale`) rather than overwritten.

**Tests:** `cli/plugins.test.ts › sets a connector's mapping from a YAML file at the version read, shows it, refuses a stale version and counts a rewrite`.

### `cli/plugins-install-folder`

When `marfa plugins install` is given the path of a source folder, not written as a plugin's name, the CLI MUST send to `POST /plugins` the bytes of the bundle `marfa plugins bundle` writes from it, at the version `--version` names or `0.0.0` without it, and print their SHA-256 on standard error.

**Tests:** `cli/plugins.test.ts › installs a plugin from a bundle file and from a source folder, and lists, reads and removes it`, `cli/plugins-release.test.ts › installs a name from the release though a folder of that name is beside it, and installs the folder as ./name`.

### `cli/plugins-install-folder-edited`

If `marfa plugins install` is given the path of a source folder and the server answers `409 plugin_version_installed` or `409 plugin_version_older`, then the CLI MUST exit 1, install nothing and, without `--json`, print on its own line after the refusal the command it was given with `--version` set to the next patch of `details.installed`, keeping `--url` and `--profile`, leaving out `--key` and quoting each word for a shell, and no such line if the next patch is not a version.

**Reason:** a folder builds at `0.0.0` without `--version`, so an edited folder installed again is the usual way to reach the refusal, and the next edit reaches the older one; the person needs the next step and never needs to remove a plugin, which drops its settings. The hint is not in `--json`'s `error.message` (`cli/command-unreachable-hint-not-in-json`).

**Tests:** `cli/plugins.test.ts › says an edited folder is installed with other contents and names the version that installs it`.

### `cli/plugins-install-name`

When `marfa plugins install` is given an argument written as a plugin's name (lowercase words and numbers joined by hyphens, starting with a letter, at most 64 characters), the CLI MUST read `plugins.json`, the release's proof `attestation.sigstore.json` and then the bundle `plugins.json` lists for that name from the release `MARFA_PLUGINS_URL` names, or the latest release of the plugins repository without it, whatever the working folder holds, sending no credential, and send the bundle's bytes as read to `POST /plugins`.

**Reason:** what a name installs never depends on the folder the command runs in. The CLI fetches the release so the server needs no outbound connection. A new install or update records the SHA-256 from `plugins.json` as its fingerprint.

**Tests:** `cli/plugins-release.test.ts › installs a plugin once GitHub's proof holds, reading every file from the release's tag, and sends no credential`, `› installs a name from the release though a folder of that name is beside it, and installs the folder as ./name`.

### `cli/plugins-install-tag`

When `marfa plugins install` reads a plugin by name from a release, the CLI MUST take the release's tag from the last segment of the release address, where that segment is `v` followed by a version, or else from the one redirect that the address's `plugins.json` answers, and read `plugins.json`, the proof and the bundle from that tag's address.

**Reason:** the latest release can change while a plugin installs, and the files and the proof that vouches for them come from one release.

**Tests:** `cli/plugins-release.test.ts › installs a plugin once GitHub's proof holds, reading every file from the release's tag, and sends no credential`, `› reads every file from the tag latest led to, though a newer release is published while it installs`.

### `cli/plugins-install-untagged`

If the release address names no tag, and its `plugins.json` answers with a success or with a redirect to an address that names no tag, then the CLI MUST exit 1 with `plugins_unproven` and send nothing to the server.

**Reason:** a release's proof vouches for the run of its release workflow at one tag, so a release with no tag cannot be checked.

**Tests:** `cli/plugins-release.test.ts › refuses a release address that names no tag, exiting 1 with plugins_unproven and installing nothing`.

### `cli/plugins-install-proof`

If the release's `attestation.sigstore.json`, checked against the Sigstore trust root the CLI carries, does not prove that the release workflow of `https://github.com/withmarfa/plugins` at the release's tag made `plugins.json` and the plugin's bundle with the SHA-256 of the bytes the CLI read, then the CLI MUST exit 1 with `plugins_unproven`, saying why, and send nothing to the server.

**Reason:** the SHA-256 that `plugins.json` lists shows a bundle is intact, not who built it, and the connector host runs a connector's code only when it matches the SHA-256 the installed bundle names. Every release address is held to the plugins repository's workflow, `MARFA_PLUGINS_URL` included.

**Tests:** `cli/plugins-release.test.ts › refuses a bundle changed by one byte, exiting 1 with plugins_unproven and installing nothing`, `› refuses a plugins.json changed by one byte before it reads the bundle, installing nothing`, `› refuses a proof made for another tag or by another repository's release workflow`, `› refuses a proof that holds for another repository's release, naming the bundle's file as the way to install it`, `› refuses a proof another repository made for a release on the plugins repository's address as one that may have been altered, naming no other way to install it`, `› reads every file from the tag latest led to, though a newer release is published while it installs`.

### `cli/plugins-install-proof-size`

If the release's `attestation.sigstore.json` is larger than 128 KiB, which is 131,072 bytes, then the CLI MUST send nothing to the server.

**Reason:** a release's proof is far smaller, so a larger file is refused before it is read.

**Tests:** `cli/plugins-release.test.ts › refuses a proof file larger than 128 KiB, installing nothing`.

### `cli/plugins-install-proof-outdated`

If the CLI cannot verify a release's `attestation.sigstore.json` because it names a Sigstore bundle media type or a log entry kind and version that the CLI does not read, or a transparency log, a certificate authority, a certificate transparency log or a timestamp authority that the Sigstore trust root the CLI carries does not hold, then the CLI MUST say that it could not check the proof and to update `marfa`, in place of saying that the release may have been altered.

**Reason:** every `marfa` released before a change of Sigstore's keys meets this at once, and a newer one gets past it. A forged proof can name an unknown key too, so the refusal never says that the release is genuine.

**Tests:** `cli/plugins-release.test.ts › refuses a proof newer than it reads or naming a key it does not know as one it may be too old to check, saying to update marfa and installing nothing`.

### `cli/plugins-install-proof-absent`

If the release answers `404` for `attestation.sigstore.json`, then the CLI MUST exit 1 with `plugins_unproven`, naming the file, and send nothing to the server.

**Reason:** plugins releases `v0.0.13` to `v0.0.41` were published before the release workflow made proofs, so they cannot be checked, and any other release without a proof may have been altered.

**Tests:** `cli/plugins-release.test.ts › refuses a release from v0.0.13 to v0.0.41 that publishes no proof, saying its bundle is not checked and how to install it as a file`, `› refuses a release with no proof whose tag is not one of v0.0.13 to v0.0.41 as one that may have been altered, naming no other way to install it`.

### `cli/plugins-install-unchecked-route`

When the CLI refuses a tagged plugins release with `plugins_unproven`, the CLI MUST name the address of the plugin's bundle as a file to install unchecked if, and only if, the release answers `404` for `attestation.sigstore.json` and its tag is one of `v0.0.13` to `v0.0.41` written with no leading zero, or its proof holds for the bytes the CLI read but shows that a repository other than `https://github.com/withmarfa/plugins` made them and the release address is not under `https://github.com/withmarfa/plugins/`.

**Reason:** a release from before proofs, or a fork's or a mirror's release that is what it says it is, can be installed knowingly as a file, while a release on the plugins repository's own address that fails its check may have been altered.

**Tests:** `cli/plugins-release.test.ts › refuses a release from v0.0.13 to v0.0.41 that publishes no proof, saying its bundle is not checked and how to install it as a file`, `› refuses a release with no proof whose tag is not one of v0.0.13 to v0.0.41 as one that may have been altered, naming no other way to install it`, `› refuses a proof that holds for another repository's release, naming the bundle's file as the way to install it`, `› refuses a proof another repository made for a release on the plugins repository's address as one that may have been altered, naming no other way to install it`, `› refuses a proof made for another tag or by another repository's release workflow`, `› refuses a bundle changed by one byte, exiting 1 with plugins_unproven and installing nothing`.

### `cli/plugins-install-name-version`

If `marfa plugins install` is given `--version` with an argument written as a plugin's name, then the CLI MUST exit 2 with `usage`, naming `./<name>` as the way to give a folder, and send nothing.

**Reason:** `--version` builds a source folder, so a person who gives it with a bare name meant a folder.

**Tests:** `cli/plugins-release.test.ts › installs a name from the release though a folder of that name is beside it, and installs the folder as ./name`.

### `cli/plugins-install-name-local`

When the release lists the name given to `marfa plugins install` while the working folder holds a file or folder of that name, the CLI MUST say on standard error that it installs from the release, naming `./<name>` as the way to install what is there.

**Reason:** a person who meant what is beside them would otherwise not know that something else was installed.

**Tests:** `cli/plugins-release.test.ts › installs a name from the release though a folder of that name is beside it, and installs the folder as ./name`.

### `cli/plugins-install-unlisted-local`

If the release lists no plugin of the name given to `marfa plugins install` while the working folder holds a file or folder of that name, then the CLI MUST name `./<name>` as the way to install it.

**Reason:** a person who meant what is beside them has no other sign of how to say so.

**Tests:** `cli/plugins-release.test.ts › says how to name a local folder when the release lists no plugin of that name`.

### `cli/plugins-address-credential`

If the release address `MARFA_PLUGINS_URL` names, or an address a release redirects to, carries a user name or a password, then the CLI MUST refuse it before it sends any request, without printing the user name or the password.

**Reason:** an HTTP client turns user info in an address into an `Authorization` header, and `cli/plugins-install-name` sends no credential.

**Tests:** `cli/plugins-release.test.ts › refuses a plugins address carrying a user name or password before it fetches, printing and sending neither`.

### `cli/plugins-address-unread`

If the release address `MARFA_PLUGINS_URL` names is not text, or is not an `http` or `https` address with a host and no query or fragment, then the CLI MUST refuse it before it sends any request, naming `MARFA_PLUGINS_URL` without printing its value.

**Reason:** an address that does not parse cannot be checked for a user name or a password, so the CLI prints none of it. A value the CLI cannot read as text is set, so it never selects the default release.

**Tests:** `cli/plugins-release.test.ts › refuses a plugins address carrying a user name or password before it fetches, printing and sending neither`, `› refuses a plugins address that is not text before it fetches, naming the variable and printing no value`.

### `cli/plugins-install-unreachable`

If a file of the release the CLI installs from cannot be read, its proof included unless the release answers `404` for it, then the CLI MUST exit 3 with `plugins_unreachable`, naming the release's address and the file, and send nothing to the server.

**Reason:** a proof that did not arrive is not a proof that does not hold, so a person can tell a network fault from a release that fails its check.

**Tests:** `cli/plugins-release.test.ts › reports a proof it could not download as the release unreachable, not as a proof that does not hold`.

### `cli/plugins-check-judges`

When `marfa plugins check` is given a source folder, the CLI MUST report every problem installing its bundle would be refused for, with no server: each problem of `plugin.json` with its path, each edge type as installing judges it (`plugins/install-edge-conflict`, `plugins/install-edge-refused`) against the shipped edge types and the folder's own, and each file in `types/` as `cli/types-check-judges` reports it, except that a type under `common` is taken and a type under `core`, `system`, `marfa`, `app` or `user` is refused `forbidden`, its connector's `runs.every_minutes` as installing judges it (`plugins/connector-interval`), each `default_mapping` of its connector's kinds as installing judges it (`plugins/connector-default-mapping`) against the shipped types and the folder's own, and its connector's `edge_types` as installing judges them (`plugins/connector-edge-types`) against the shipped edge types and the folder's own.

**Reason:** the plugins repository checks a plugin as installing will, while `marfa types check` keeps judging as `POST /types` does.

**Tests:** `device/plugins-check.test.ts › judges a source folder as installing would: takes common.ticket, which types check refuses, and refuses user.ticket, which types check takes`, `› refuses an edge type that redefines a shipped one, or names a shipped edge as its reverse, as installing does`, `› refuses a connector default mapping from a field its type lacks, as installing does`, `› refuses a connector edge type that is unknown, named twice or on a system type, as installing does`, `› refuses a connector code that is not https, or a sha256 that is not 64 hex characters, as installing does`, `› refuses a connector's runs.every_minutes that is not a whole number from 5 to 1440, as installing does`.

### `cli/plugins-file-name`

If a source folder holds a file in `types/` or `edge-types/` whose definition has an `id` that is a string and whose name is not that `id` followed by `.json`, then the CLI MUST refuse the folder with `file_name_mismatch`, naming the file, in `marfa plugins check`, `marfa plugins bundle` and `marfa plugins install` alike.

**Reason:** a bundle contains definitions without their source filenames. The CLI can identify a misnamed file only while reading the source folder.

**Tests:** `device/plugins-check.test.ts › refuses an edge type file not named after its id, in the check, the bundle and the install alike`.

### `cli/plugins-check-version`

If the `plugin.json` of a source folder that `marfa plugins check` is given names a `version`, then the CLI MUST report it as a problem at `plugin.json: version` and exit 1.

**Reason:** a plugin's version is its release tag, which the release stamps into the bundle.

**Tests:** `device/plugins-check.test.ts › refuses a plugin.json that names a version, which a release stamps from its tag`.

### `cli/plugins-bundle`

When `marfa plugins bundle` is given a source folder, the CLI MUST write `<name>.plugin.json` in the output folder holding `format` 1, the identity fields of `plugin.json`, `version` from `--version`, `types` with each `<id>.md` joined as the type's `guidance`, `edge_types`, and `connector` where `plugin.json` names one.

**Tests:** `device/plugins-check.test.ts › builds a source folder into a bundle stamped with its version, and writes an index naming its SHA-256`.

### `cli/plugins-index`

When `marfa plugins index` is given a folder of bundles, the CLI MUST write `plugins.json` in it listing each bundle by name with its identity fields, `version`, `has_connector`, `bundle` and the SHA-256 of its bytes.

**Tests:** `device/plugins-check.test.ts › builds a source folder into a bundle stamped with its version, and writes an index naming its SHA-256`.

### `cli/plugins-list-plain`

When `marfa plugins list` prints without `--json`, the CLI MUST print one row for each plugin holding only its name, its version, whether it has a connector and its assigned host: the host's name, its ID where `GET /connector-hosts` does not give the name, or `none` for a connector no host runs.

**Reason:** the manifest is read with `--json`, and a key without `connectors.manage` still lists its plugins.

**Tests:** `cli/connector-hosts.test.ts › lists one row for each plugin, with its version, whether it has a connector and its host's name`.

### `cli/plugins-list-hosts-read`

While no listed connector is assigned to a host, the CLI MUST send no `GET /connector-hosts` for `marfa plugins list`.

**Tests:** `cli/connector-hosts.test.ts › lists one row for each plugin, with its version, whether it has a connector and its host's name`.

## Connector hosts

### `cli/hosts-link-printed`

When `marfa hosts add` or `marfa hosts link` makes a one-time link, the CLI MUST print the link the server answers.

**Reason:** the owner gives the link to the host program once, and the server does not show its code again.

**Tests:** `cli/connector-hosts.test.ts › makes, lists, reads, links and removes a host, printing its one-time link`.

### `cli/hosts-by-name`

When a `marfa hosts` command or `--host` names a connector host by text that is not an ID, the CLI MUST act on the one host of that name, and refuse with code `invalid` when no host or more than one has it.

**Tests:** `cli/connector-hosts.test.ts › makes, lists, reads, links and removes a host, printing its one-time link`, `› installs a plugin with a connector onto a host with --host, and without it says that it runs on no host`.

### `cli/plugins-install-host`

When `marfa plugins install` is given `--host` for a plugin with a connector, the CLI MUST assign the connector to that host with `PUT /plugins/{name}/connector` once the plugin is installed and, for a new plugin installed by name, has what `cli/plugins-first-run-settings-first` names.

**Tests:** `cli/connector-hosts.test.ts › installs a plugin with a connector onto a host with --host, and without it says that it runs on no host`.

### `cli/plugins-install-host-unknown`

If the `--host` of `marfa plugins install` names no host the instance holds, by ID or by name, or a name that more than one host has, then the CLI MUST refuse with code `invalid` and send no `POST /plugins`.

**Tests:** `cli/connector-hosts.test.ts › installs and updates nothing when --host names no single host`.

### `cli/plugins-install-host-unassigned`

If assigning the connector fails after `marfa plugins install --host` installed the plugin, then the CLI MUST exit as it does for that failure alone, with a message that says the plugin is installed and gives the `marfa plugins assign` command that finishes, keeping `--url`, `--profile` and `--socket`, leaving out `--key`, quoting each word for a shell and naming a host by its ID where its name cannot be typed.

**Tests:** `cli/connector-hosts.test.ts › says the plugin is installed and how to finish when assigning it to --host fails`.

### `cli/plugins-assign`

When `marfa plugins assign` is given a plugin and either `--host` or `--none`, the CLI MUST send `PUT /plugins/{name}/connector` naming that host or `null`.

**Tests:** `cli/connector-hosts.test.ts › assigns a connector to a host and to none, and says what removing its plugin stops and keeps`.

### `cli/plugins-remove-connector`

When `marfa plugins remove` removes a plugin with a connector, the CLI MUST print that its connector stopped and what its source keeps.

**Tests:** `cli/connector-hosts.test.ts › assigns a connector to a host and to none, and says what removing its plugin stops and keeps`.

### `cli/plugins-remove-kept-command`

When `marfa plugins remove` removes a plugin whose connector's source keeps a state document, an agreement or a purged link, the CLI MUST print the `marfa connectors kept clear` command that deletes them.

**Tests:** `cli/connectors.test.ts › names the command that clears what a removed plugin's connector left, shows what goes, and deletes it only on a yes or with --yes`.

### `cli/plugins-remove-kept-command-server`

When `marfa plugins remove` prints a `marfa connectors kept clear` command, the CLI MUST print in it each `--url`, `--profile` and `--socket` that the removal was given.

**Reason:** without them, the command could clear the same source on another instance.

**Tests:** `cli/connectors.test.ts › prints a command that clears the same source on the same server, whatever its code holds`.

### `cli/plugins-remove-kept-command-source`

When `marfa plugins remove` prints a `marfa connectors kept clear` command, the CLI MUST print the source so that the command, pasted into bash or zsh, names that source.

**Reason:** a source code can start with `-` or hold a space, a quote or another character that a shell reads.

**Tests:** `cli/connectors.test.ts › prints a command that clears the same source on the same server, whatever its code holds`.

### `cli/connectors-kept-asks`

When `marfa connectors kept clear` runs at a terminal without `--yes` and without `--json`, the CLI MUST print what the source keeps and delete it only once the person answers yes.

**Tests:** `cli/connectors.test.ts › names the command that clears what a removed plugin's connector left, shows what goes, and deletes it only on a yes or with --yes`.

### `cli/connectors-kept-says-installed`

When `marfa connectors kept clear` asks about a source whose `plugin` in `GET /connectors/kept` is not `null`, the CLI MUST print that the plugin is installed, that its connector needs what the source keeps when it next runs, and that without it the connector starts from nothing and may send or bring in everything again, with older values if what the source keeps came from a restored backup.

**Reason:** a restore brings no registration, so every connector with a state is listed until it registers. The clear also removes the `restored_at` by which a connector knows that its state came from a backup.

**Tests:** `cli/connectors.test.ts › says that an installed plugin's connector needs what its source keeps, before it clears it`.

### `cli/connectors-kept-says-items`

When `marfa connectors kept clear` asks about a source whose `plugin` in `GET /connectors/kept` is `null`, the CLI MUST print that the source's items stay and count as the owner's own unless another connector claims the source, and that a connector the owner lets sync their own items can then send, change and delete them.

**Reason:** `plugins/reach-owner-source` opens the items to a connector whose mapping sets `owner_items` for their type.

**Tests:** `cli/connectors.test.ts › names the command that clears what a removed plugin's connector left, shows what goes, and deletes it only on a yes or with --yes`.

### `cli/connectors-kept-unasked`

If `marfa connectors kept clear` runs without `--yes`, and with `--json` or without a terminal, and the server answers what it reads, then the CLI MUST delete nothing and exit `2`, whatever the source keeps.

**Tests:** `cli/connectors.test.ts › names the command that clears what a removed plugin's connector left, shows what goes, and deletes it only on a yes or with --yes`, `› exits 2 where it cannot ask, for a source that keeps nothing and for one with a registration, which it points to the command that clears it`.

### `cli/connectors-kept-registered`

If `marfa connectors kept clear` runs without `--json` for a source that a registration names, then the CLI MUST print the `marfa connectors state delete` command that clears it.

**Tests:** `cli/connectors.test.ts › exits 2 where it cannot ask, for a source that keeps nothing and for one with a registration, which it points to the command that clears it`.

### `cli/connectors-agreements-plain`

When `marfa connectors agreements list` or `lookup` prints without `--json`, the CLI MUST print each agreement's item, whether it is waiting and when it was written, and not its record.

**Reason:** a record is the connector's own object, read with `--json`.

**Tests:** `cli/connectors.test.ts › holds its registration, keeps its state and agreements, and the operator clears them`.

## Taking a new plugin to its first run

A plugin is new while the instance lists fewer than 100 runs of the connector of its source and none that succeeded, which covers a plugin that is not installed. The instance keeps the last 100 runs (`connectors/runs-capped-drop-earliest`), so with 100 listed an earlier one may have succeeded. `marfa plugins install` with the name of a new plugin that has a connector, and without `--no-setup`, takes it to its first run, and each statement below is about that command unless it says otherwise. It reads how far the plugin is from the instance and keeps no record of its own, so the same command goes on where an earlier one stopped. It asks only at a terminal, which means that standard input and standard error are terminals and `--json` is not given.

### `cli/plugins-first-run`

When a new plugin has its settings and its sign-in and one connector host is chosen, the CLI MUST assign the connector to that host, ask for a run with `POST /plugins/{name}/connector/run`, and exit 0 once a run succeeds, printing how many items of each enabled kind's `target_type` in `GET /plugins/{name}/connector/mapping` the instance holds from the connector since it first registered.

**Reason:** the person sees their own things arrive, which is what they installed the plugin for.

**Tests:** `cli/plugins-first-run.test.ts › asks for the secret without showing it, assigns the one host, waits for the run and says what arrived, and only updates from then on`, `› asks nothing without a terminal: it exits 6 with each missing step and its command, and goes on once they are done`, `› counts what arrived as the type the owner mapped each kind onto, and gives the run's words where two kinds share one`.

### `cli/plugins-first-run-no-counts`

If the credential of the command cannot read a type that the new plugin's connector writes, or two of its enabled kinds have one `target_type`, then the CLI MUST print the `summary` of the run that succeeded, or that the run ended well where it has none, in place of the counts.

**Reason:** a count that leaves out what the credential cannot read would say that less arrived than did. The private local command reads no items. An item doesn't say which kind it came as.

**Tests:** `cli/plugins-first-run.test.ts › makes this computer the host where there is none, one host for two runs at once and after a killed one, and uses it from then on`, `› counts what arrived as the type the owner mapped each kind onto, and gives the run's words where two kinds share one`.

### `cli/plugins-first-run-update`

When `marfa plugins install` is given the name of an installed plugin that is not new, without `--host`, the CLI MUST send `POST /plugins` and change no assignment, setting or pause.

**Reason:** an owner updates a plugin whose service broke, and their own choice of host or pause stands.

**Tests:** `cli/plugins-first-run.test.ts › asks for the secret without showing it, assigns the one host, waits for the run and says what arrived, and only updates from then on`, `› only updates a plugin that has run a hundred times, though every run Marfa still lists failed`, `› updates a plugin that another computer's host runs, from any computer, and says which host that is`.

### `cli/plugins-first-run-settings-first`

While `GET /plugins/{name}/connector/settings` answers a setting in `missing`, or the connector declares `sign_in` and its `token_setting` is not set or the provider refused it (`connectors/access-token-refused`), the CLI MUST NOT assign a new plugin's connector to a host.

**Reason:** an assigned connector starts at once, so its first run has what it needs.

**Tests:** `cli/plugins-first-run.test.ts › asks nothing without a terminal: it exits 6 with each missing step and its command, and goes on once they are done`, `› shows what is typed for a setting and not for a secret, asks again for a value Marfa refuses, and takes the person through the service's sign-in, which can end and start again`, `› needs a new sign-in where the service refused the one it has, and assigns no host before it`.

### `cli/plugins-first-run-asks`

While at a terminal, the CLI MUST ask for each setting in `missing` by its `label`, and send each answer in a `PATCH /plugins/{name}/connector/settings` of its own.

**Reason:** a command that stops keeps every answer that was given.

**Tests:** `cli/plugins-first-run.test.ts › asks for the secret without showing it, assigns the one host, waits for the run and says what arrived, and only updates from then on`, `› shows what is typed for a setting and not for a secret, asks again for a value Marfa refuses, and takes the person through the service's sign-in, which can end and start again`, `› keeps what was done when Ctrl-C ends it, and says the command that goes on`.

### `cli/plugins-first-run-where`

When the CLI is about to ask for a new plugin's first setting or to start its sign-in, the CLI MUST print the address `https://docs.marfa.so/catalog/connectors/<name>` and fetch nothing from it.

**Reason:** a newcomer doesn't know where a service keeps its token. A plugin installed by name comes from withmarfa/plugins (`cli/plugins-install-proof`), and the docs have a page for each connector there.

**Tests:** `cli/plugins-first-run.test.ts › says before it asks where to get what a plugin needs, and only where it asks`.

### `cli/plugins-first-run-hidden`

The CLI MUST NOT show what a person types for a secret setting.

**Tests:** `cli/plugins-first-run.test.ts › asks for the secret without showing it, assigns the one host, waits for the run and says what arrived, and only updates from then on`, `› shows what is typed for a setting and not for a secret, asks again for a value Marfa refuses, and takes the person through the service's sign-in, which can end and start again`.

### `cli/plugins-first-run-asks-again`

If the server answers `400` to a value that a person typed for a setting, then the CLI MUST print why and ask for that setting again.

**Tests:** `cli/plugins-first-run.test.ts › shows what is typed for a setting and not for a secret, asks again for a value Marfa refuses, and takes the person through the service's sign-in, which can end and start again`.

### `cli/plugins-first-run-sign-in`

Where the connector declares `sign_in`, while at a terminal and its `token_setting` is not set or the provider refused it (`connectors/access-token-refused`), the CLI MUST start the sign-in, print its address and wait for it, as `marfa plugins sign-in --wait` does.

**Tests:** `cli/plugins-first-run.test.ts › shows what is typed for a setting and not for a secret, asks again for a value Marfa refuses, and takes the person through the service's sign-in, which can end and start again`, `› needs a new sign-in where the service refused the one it has, and assigns no host before it`.

### `cli/plugins-first-run-sign-in-ended`

If the sign-in that the command waits for ends without a token, then the CLI MUST exit 1 with `sign_in_ended`, naming the `marfa plugins install` command that goes on.

**Tests:** `cli/plugins-first-run.test.ts › shows what is typed for a setting and not for a secret, asks again for a value Marfa refuses, and takes the person through the service's sign-in, which can end and start again`.

### `cli/plugins-first-run-one-host`

Where the instance has exactly one connector host, `--host` is not given and the plugin does not need the Apple bridge, the CLI MUST use that host for a new plugin, whichever computer it is on.

**Tests:** `cli/plugins-first-run.test.ts › asks for the secret without showing it, assigns the one host, waits for the run and says what arrived, and only updates from then on`, `› asks nothing without a terminal: it exits 6 with each missing step and its command, and goes on once they are done`.

### `cli/plugins-first-run-several-hosts`

If the instance has more than one connector host, the new plugin's connector is assigned to none, `--host` is not given and the plugin does not need the Apple bridge, then the CLI MUST exit 2 with `usage`, print the command with `--host` for each host, and send no `POST /plugins`.

**Tests:** `cli/plugins-first-run.test.ts › says how to choose between several hosts and changes nothing, and takes the one --host names`.

### `cli/plugins-first-run-unknown-host`

If `--host` names no connector host of the instance, then the CLI MUST exit 1 with `invalid` and send no `POST /plugins`.

**Tests:** `cli/plugins-first-run.test.ts › looks the host up before it installs anything, for an Apple plugin too`.

### `cli/plugins-first-run-no-host`

Where the instance has no connector host, leaving out a host that a set-up which did not end made (`cli/hosts-install-interrupted`), the CLI MUST set up this computer as one, as `marfa hosts install` does.

**Tests:** `cli/plugins-first-run.test.ts › makes this computer the host where there is none, one host for two runs at once and after a killed one, and uses it from then on`, `› confirms in the browser before this computer becomes the host and goes on with the new sign-in, or lists that step without a terminal`.

### `cli/plugins-first-run-no-host-here`

If the instance has no connector host, and `marfa hosts install` would refuse this computer for the link its program holds or for a cause that `cli/hosts-install-unsupported` lists, then the CLI MUST list the host as a missing step with the `marfa hosts` command that gets past it, such as `marfa hosts install --replace` for a link and `marfa hosts install --no-service` where nothing can run the service.

**Reason:** this command takes neither `--replace` nor `--no-service`.

**Tests:** `cli/plugins-first-run.test.ts › finds out before it asks that this computer can't be the host, and lists the command that makes it one`.

### `cli/plugins-first-run-no-host-first`

While at a terminal, if the CLI would list the host as `cli/plugins-first-run-no-host-here` says, then the CLI MUST say why this computer can't be the host before it asks for the first setting or starts a sign-in.

**Reason:** a person who is told only at the end has looked up a token for a command that couldn't finish.

**Tests:** `cli/plugins-first-run.test.ts › finds out before it asks that this computer can't be the host, and lists the command that makes it one`.

### `cli/plugins-first-run-awake`

When the CLI sets up this computer as the host for a new plugin, and the command reaches the instance neither by the private local command, nor at a loopback address, nor at the address of an install on this computer, the CLI MUST say that the plugin syncs only while this computer is awake.

**Tests:** `cli/plugins-first-run.test.ts › gives a key the command its owner runs to make the host, and says that the plugin syncs while this computer is awake unless Marfa runs here`.

### `cli/plugins-first-run-owner`

If the server answers `app_sign_in_required` or `insufficient_user_authentication` when the command makes the host, and the command cannot ask the owner to confirm it in a browser (`cli/hosts-install-confirm`), then the CLI MUST list the host as a missing step with the command that the owner runs.

**Reason:** only a person can confirm that it is them.

**Tests:** `cli/plugins-first-run.test.ts › gives a key the command its owner runs to make the host, and says that the plugin syncs while this computer is awake unless Marfa runs here`, `› confirms in the browser before this computer becomes the host and goes on with the new sign-in, or lists that step without a terminal`.

### `cli/plugins-first-run-unfinished`

If a new plugin needs a step that the command cannot take, then the CLI MUST take every step that needs none of them, exit 6, and print each missing step with its exact command.

**Reason:** an agent runs those commands and then the same one again. Exit 6 is used for nothing else.

**Tests:** `cli/plugins-first-run.test.ts › asks nothing without a terminal: it exits 6 with each missing step and its command, and goes on once they are done`, `› gives a key the command its owner runs to make the host, and says that the plugin syncs while this computer is awake unless Marfa runs here`, `› leaves a paused connector paused, and names the command that resumes it`.

### `cli/plugins-first-run-json`

Where `--json` is given for a new plugin, the CLI MUST print the answer of `POST /plugins` with `host`, holding the `id` and `name` of the host it uses or `null`, `done`, listing the steps this command took, `missing`, listing each missing step's `step`, `setting`, `needs` and `command`, and `run`, holding the run that ended with its counts by kind as `arrived`, or `null`.

**Tests:** `cli/plugins-first-run.test.ts › asks nothing without a terminal: it exits 6 with each missing step and its command, and goes on once they are done`, `› fails with the run's own error, and waits for a new run once the token is changed`.

### `cli/plugins-first-run-failed`

If the run that the command waits for fails, then the CLI MUST exit 1 with `first_run_failed`, printing the run's own `error` and, unless `cli/apple-plugin-run-failed` holds, the commands that change what the connector was given.

**Tests:** `cli/plugins-first-run.test.ts › fails with the run's own error, and waits for a new run once the token is changed`.

### `cli/plugins-first-run-failed-again`

While the run that the command asked for waits, the CLI MUST NOT take a failed run as its answer where the connector had reported a run before.

**Reason:** a run that started before the person changed the token says nothing of the new one.

**Tests:** `cli/plugins-first-run.test.ts › fails with the run's own error, and waits for a new run once the token is changed`.

### `cli/plugins-first-run-silent`

If Marfa has not heard from the chosen host within three minutes, then the CLI MUST exit 6 without waiting for a run, and say when Marfa last heard from the host.

**Reason:** a host asks for its work once a minute, so a silent one runs nothing. The connector is assigned all the same, so it starts once the host is back.

**Tests:** `cli/plugins-first-run.test.ts › says when Marfa last heard from a host that is silent, which host no computer has, and that a long run goes on by itself`.

### `cli/plugins-first-run-long`

If no run has ended five minutes after the command asked for one, then the CLI MUST exit 0, and say that the run goes on by itself and how to see how it went.

**Tests:** `cli/plugins-first-run.test.ts › says when Marfa last heard from a host that is silent, which host no computer has, and that a long run goes on by itself`.

### `cli/plugins-first-run-paused`

If the owner paused a new plugin's connector, then the CLI MUST leave it paused and list the command that resumes it as a missing step.

**Tests:** `cli/plugins-first-run.test.ts › leaves a paused connector paused, and names the command that resumes it`.

### `cli/plugins-first-run-interrupted`

When Ctrl-C ends the command after it installed the plugin, the CLI MUST undo nothing but a host whose set-up had not ended, and print the command that goes on.

**Tests:** `cli/plugins-first-run.test.ts › keeps what was done when Ctrl-C ends it, and says the command that goes on`.

### `cli/plugins-first-run-permission`

If the credential lacks `connectors.manage`, then the CLI MUST exit 1 and send no `POST /plugins` for a plugin with a connector.

**Tests:** `cli/plugins-first-run.test.ts › installs nothing for a key that cannot manage connectors`.

### `cli/plugins-first-run-no-setup`

Where `marfa plugins install` is given `--no-setup`, the CLI MUST install the plugin, ask for nothing and assign no host.

**Tests:** `cli/plugins-first-run.test.ts › does nothing but install with --no-setup, an Apple plugin too`.

## Setting up a plugin that needs the Apple bridge

A plugin needs the Apple bridge where its connector declares the secret setting `apple_bridge_key`. The bridge is a program of withmarfa/apple-bridge that reads and changes the apps of the Mac it runs on, and holds the macOS permissions for them. `marfa-connector-host` installs it and reports it as `bridge` in `marfa-connector-host status --json`, and its own `apple-bridge status --json` says which permissions each plugin needs: `readNeeds` to read its app, and `changeNeeds` to change it. Each statement below is about `marfa plugins install` with the name of such a plugin and without `--no-setup`. What "Taking a new plugin to its first run" says holds for it too. This Mac's own host is the one that the program here is linked as, by a link that works, as "Setting up the connector host on this computer" says.

### `cli/apple-plugin-needs-mac`

If the plugin is new and this computer is not a Mac on macOS 27 or later, then the CLI MUST exit 1 with `apple_bridge`, saying so, and change nothing.

**Reason:** the plugin is of no use on any other computer.

**Tests:** `cli/plugins-first-run.test.ts › changes nothing where another host has the plugin and no run has succeeded, where --host names another, and on a computer that can't run the bridge`.

### `cli/apple-plugin-elsewhere`

Where this computer is a Mac on macOS 27 or later, if the plugin's connector is assigned to a connector host that is not this Mac's own, and the plugin is new or `--host` names a host other than that one, then the CLI MUST exit 1 with `apple_bridge`, naming the host that has it and the command with `--no-setup` that only updates the plugin, and change nothing.

**Reason:** only the bridge on the other Mac takes the key that Marfa holds, so a new key would stop a plugin that works.

**Tests:** `cli/plugins-first-run.test.ts › changes nothing where another host has the plugin and no run has succeeded, where --host names another, and on a computer that can't run the bridge`, `› updates a plugin that another computer's host runs, from any computer, and says which host that is`.

### `cli/apple-plugin-updated-elsewhere`

When the CLI updates a plugin whose connector is assigned to a connector host that is not this computer's, the CLI MUST name that host and, on a Mac on macOS 27 or later, the commands that move the plugin to this Mac.

**Reason:** an update needs nothing of the Mac that runs the plugin, so an owner can run it anywhere.

**Tests:** `cli/plugins-first-run.test.ts › updates a plugin that another computer's host runs, from any computer, and says which host that is`.

### `cli/apple-plugin-own-host`

The CLI MUST assign the plugin's connector to no connector host but this Mac's own, however many hosts the instance has.

**Reason:** a host's record does not say which computer it is on.

**Tests:** `cli/plugins-first-run.test.ts › goes from a Mac with nothing to the first run, with only the permissions left to the person, and goes on after Ctrl-C with nothing done twice`.

### `cli/apple-plugin-host-first`

When the CLI sets this Mac up as a connector host for the plugin, the CLI MUST do so before it installs the plugin.

**Reason:** the plugin is of no use without one.

**Tests:** `cli/plugins-first-run.test.ts › raises no dialog without a terminal: it takes every other step, lists each missing permission with its command, and asks a second plugin only for its own`.

### `cli/apple-plugin-other-host`

Where this computer is a Mac on macOS 27 or later, if `--host` names a connector host that is not this Mac's own, and the plugin's connector is assigned to none or to this Mac's own host, then the CLI MUST exit 2 with `usage`, saying why, and change nothing.

**Tests:** `cli/plugins-first-run.test.ts › changes nothing where another host has the plugin and no run has succeeded, where --host names another, and on a computer that can't run the bridge`.

### `cli/apple-plugin-moves`

Where `--host` names this Mac's own host and the plugin's connector is assigned to none, the CLI MUST take the plugin to its first run as it does a new one, though it is not new.

**Reason:** this is how an owner moves the plugin to another Mac.

**Tests:** `cli/plugins-first-run.test.ts › moves to this Mac with --host once the plugin is assigned to none, with a key of this Mac's own`.

### `cli/apple-plugin-bridge-installed`

Where this Mac has no Apple bridge, or one that is too old to say how it stands or that does not know the plugin, the CLI MUST have the connector host install the newest one with `marfa-connector-host bridge install`.

**Reason:** the host checks who built the bridge, and updates one that an app installed in place.

**Tests:** `cli/plugins-first-run.test.ts › goes from a Mac with nothing to the first run, with only the permissions left to the person, and goes on after Ctrl-C with nothing done twice`, `› gives the host's or the bridge's own reason when the bridge can't be installed, updates a bridge that is too old, and goes on once it can`.

### `cli/apple-plugin-host-too-old`

If `marfa-connector-host status --json` has no `bridge` field, then the CLI MUST exit 1 with `apple_bridge`, saying that the host is too old and giving `marfa-connector-host update` and the command that goes on.

**Reason:** an older host cannot install the bridge.

**Tests:** `cli/plugins-first-run.test.ts › gives the host's or the bridge's own reason when the bridge can't be installed, updates a bridge that is too old, and goes on once it can`.

### `cli/apple-plugin-bridge-fails`

If the connector host cannot install the bridge, then the CLI MUST exit 1 with `apple_bridge`, giving the program's own reason and the command that goes on.

**Tests:** `cli/plugins-first-run.test.ts › gives the host's or the bridge's own reason when the bridge can't be installed, updates a bridge that is too old, and goes on once it can`.

### `cli/apple-plugin-bridge-on`

Where the Apple bridge is not on and running, the CLI MUST turn it on with `apple-bridge service on`.

**Tests:** `cli/plugins-first-run.test.ts › goes from a Mac with nothing to the first run, with only the permissions left to the person, and goes on after Ctrl-C with nothing done twice`, `› raises no dialog without a terminal: it takes every other step, lists each missing permission with its command, and asks a second plugin only for its own`.

### `cli/apple-plugin-login-items`

If the Apple bridge is turned off in Login Items, then the CLI MUST list it as a missing step of `step` `bridge`, with the command that opens that page of System Settings.

**Reason:** only the person can turn it on there.

**Tests:** `cli/plugins-first-run.test.ts › gives the host's or the bridge's own reason when the bridge can't be installed, updates a bridge that is too old, and goes on once it can`.

### `cli/apple-plugin-permissions`

While at a terminal, the CLI MUST ask for each permission that the plugin needs and the bridge lacks with `apple-bridge allow`, in the order the bridge gives, and wait until the bridge says that it is granted.

**Reason:** macOS lets nobody but the person give one.

**Tests:** `cli/plugins-first-run.test.ts › goes from a Mac with nothing to the first run, with only the permissions left to the person, and goes on after Ctrl-C with nothing done twice`.

### `cli/apple-plugin-permission-said`

When the CLI asks for a permission, the CLI MUST say what it lets the plugin do and how to give it: for Full Disk Access, to add Marfa Apple Bridge to the list or turn it on there, and to confirm with the Mac's password or Touch ID, and for any other, what the bridge says to do.

**Tests:** `cli/plugins-first-run.test.ts › goes from a Mac with nothing to the first run, with only the permissions left to the person, and goes on after Ctrl-C with nothing done twice`.

### `cli/apple-plugin-permission-skipped`

When the person presses Return while the CLI waits for a permission in `changeNeeds`, the CLI MUST go on without it and say that the plugin then only reads.

**Tests:** `cli/plugins-first-run.test.ts › says how to turn on a permission that was denied, goes on without one for changes when Return is pressed, and lists one nobody answers`.

### `cli/apple-plugin-permission-read`

While a permission in `readNeeds` is not granted, the CLI MUST NOT assign the plugin's connector to a host.

**Reason:** without it, the first run can only fail.

**Tests:** `cli/plugins-first-run.test.ts › raises no dialog without a terminal: it takes every other step, lists each missing permission with its command, and asks a second plugin only for its own`, `› says how to turn on a permission that was denied, goes on without one for changes when Return is pressed, and lists one nobody answers`.

### `cli/apple-plugin-permission-denied`

If a permission that the CLI asked for is turned off, then the CLI MUST say where in System Settings to turn it on, and go on waiting.

**Tests:** `cli/plugins-first-run.test.ts › says how to turn on a permission that was denied, goes on without one for changes when Return is pressed, and lists one nobody answers`, `› goes on waiting once the bridge stops waiting for an answer, and then goes by what the person did since`.

### `cli/apple-plugin-permission-slow`

If `apple-bridge allow` ends because nobody answered within its own two minutes, then the CLI MUST go on waiting, and ask for the permission no second time.

**Reason:** the request stays on the screen, and the person can still answer it.

**Tests:** `cli/plugins-first-run.test.ts › goes on waiting once the bridge stops waiting for an answer, and then goes by what the person did since`.

### `cli/apple-plugin-permission-off-listed`

Where a missing permission is turned off in System Settings, the CLI MUST list it with the command that opens its page there in place of its `apple-bridge allow` command.

**Reason:** macOS asks for a permission once only.

**Tests:** `cli/plugins-first-run.test.ts › goes on waiting once the bridge stops waiting for an answer, and then goes by what the person did since`.

### `cli/apple-plugin-permission-unanswered`

If a permission is not granted within ten minutes of the CLI asking for it, then the CLI MUST exit 6, listing it and each one not yet asked for as a missing step.

**Tests:** `cli/plugins-first-run.test.ts › says how to turn on a permission that was denied, goes on without one for changes when Return is pressed, and lists one nobody answers`.

### `cli/apple-plugin-no-terminal`

While not at a terminal, the CLI MUST list each permission that is not granted as a missing step of `step` `permission` with the command that asks for it or, where it is turned off, the one that opens its page, and run none of them.

**Reason:** the command raises a dialog, which nobody may be there to answer.

**Tests:** `cli/plugins-first-run.test.ts › raises no dialog without a terminal: it takes every other step, lists each missing permission with its command, and asks a second plugin only for its own`.

### `cli/apple-plugin-approved`

Where the bridge has not approved the plugin or Marfa holds no `apple_bridge_key` for it, the CLI MUST have the bridge approve the plugin and send the key it prints in `PATCH /plugins/{name}/connector/settings`.

**Tests:** `cli/plugins-first-run.test.ts › goes from a Mac with nothing to the first run, with only the permissions left to the person, and goes on after Ctrl-C with nothing done twice`, `› raises no dialog without a terminal: it takes every other step, lists each missing permission with its command, and asks a second plugin only for its own`.

### `cli/apple-plugin-approved-once`

While the bridge has the plugin approved and Marfa holds its key, the CLI MUST NOT approve the plugin again.

**Reason:** each approval ends the key before it.

**Tests:** `cli/plugins-first-run.test.ts › raises no dialog without a terminal: it takes every other step, lists each missing permission with its command, and asks a second plugin only for its own`, `› approves again when Marfa didn't take the key, and not otherwise`.

### `cli/apple-plugin-key-hidden`

The CLI MUST NOT print the bridge's key, in any output, error or `--json` answer.

**Reason:** whoever holds the key can read the app through the bridge.

**Tests:** `cli/plugins-first-run.test.ts › goes from a Mac with nothing to the first run, with only the permissions left to the person, and goes on after Ctrl-C with nothing done twice`, `› raises no dialog without a terminal: it takes every other step, lists each missing permission with its command, and asks a second plugin only for its own`, `› approves again when Marfa didn't take the key, and not otherwise`.

### `cli/apple-plugin-key-not-taken`

If Marfa does not take the key, then the CLI MUST exit with a failure that says so.

**Tests:** `cli/plugins-first-run.test.ts › approves again when Marfa didn't take the key, and not otherwise`.

### `cli/apple-plugin-run-failed`

If the plugin's first run fails, then the CLI MUST print the run's error and the command that goes on, and no command of its own that changes the plugin's settings.

**Reason:** the bridge makes the key, and one typed in its place would stop a plugin that works.

**Tests:** `cli/plugins-first-run.test.ts › approves again when Marfa didn't take the key, and not otherwise`.

### `cli/apple-plugin-goes-on`

When the command runs again after it stopped, the CLI MUST install no bridge that is there, turn on none that is on, ask for no permission that is granted, and make no second host.

**Tests:** `cli/plugins-first-run.test.ts › goes from a Mac with nothing to the first run, with only the permissions left to the person, and goes on after Ctrl-C with nothing done twice`, `› raises no dialog without a terminal: it takes every other step, lists each missing permission with its command, and asks a second plugin only for its own`.

## Setting up the connector host on this computer

The connector host's program is `marfa-connector-host`, which withmarfa/plugins releases with its installer, `install-host.sh`. The program is installed here when `.local/bin/marfa-connector-host` is in the home folder, and `marfa-connector-host status --json` says which host it is linked as, at which address and in which folder. That folder's `host.key` holds the host's key. A host that moved to another computer leaves its ID behind with a key that ended, so the link works only when `GET /connector-hosts/self` at the link's address answers that key with the host, and the instance there is the one of the command. That request moves the host's `last_seen_at` (`plugins/host-last-seen`), so the check counts as Marfa hearing from the host, whether or not its program runs. The CLI reads the release as `cli/plugins-install-name` and `cli/plugins-install-tag` say.

### `cli/hosts-install`

When `marfa hosts install` runs on a computer whose program is not linked, the CLI MUST make a host with `POST /connector-hosts`, run the release's `install-host.sh` with the host's one-time link, and exit 0 once the host's `last_seen_at` is set.

**Reason:** the person copies no link, and a success means that the host works.

**Tests:** `cli/host-install.test.ts › makes the host, runs the release's installer with its link and waits until Marfa hears from it, printing no link`.

### `cli/hosts-install-name`

Where `marfa hosts install` is given no name, the CLI MUST name the host after the computer's host name without its domain.

**Tests:** `cli/host-install.test.ts › names the host after this computer when it is given no name`.

### `cli/hosts-install-proof`

If `marfa hosts install` runs and the release's `attestation.sigstore.json`, checked as `cli/plugins-install-proof` says, does not prove that the plugins repository's release workflow made the `checksums.txt` and the `install-host.sh` the CLI read, then the CLI MUST exit 1 with `plugins_unproven`, run nothing and send no `POST /connector-hosts`.

**Reason:** the installer runs as the person, so it runs only once it is known who made it.

**Tests:** `cli/host-install.test.ts › makes no host and runs nothing when the release cannot be read or its proof does not hold`.

### `cli/hosts-install-proof-outdated`

If `marfa hosts install` cannot check the release's proof for a cause `cli/plugins-install-proof-outdated` lists, then the CLI MUST say to update `marfa`.

**Tests:** `cli/host-install.test.ts › makes no host and runs nothing when the release cannot be read or its proof does not hold`.

### `cli/hosts-install-unreachable`

If `marfa hosts install` cannot read a file of the release, then the CLI MUST exit 3 with `plugins_unreachable`, naming the file, and send no `POST /connector-hosts`.

**Tests:** `cli/host-install.test.ts › makes no host and runs nothing when the release cannot be read or its proof does not hold`.

### `cli/hosts-install-vouches`

When `marfa hosts install` runs `install-host.sh`, the CLI MUST set `MARFA_CONNECTOR_HOST_VERSION` to the release's version and `MARFA_CONNECTOR_HOST_CHECKSUMS_SHA256` to the SHA-256 of the `checksums.txt` it proved.

**Reason:** the installer then checks the program against those checksums and needs neither the GitHub CLI nor `cosign`.

**Tests:** `cli/host-install.test.ts › makes the host, runs the release's installer with its link and waits until Marfa hears from it, printing no link`.

### `cli/hosts-install-link-hidden`

The CLI MUST NOT print the one-time link or its code from `marfa hosts install`, on standard output or standard error, in the installer's own words or under `--json`.

**Reason:** whoever holds the link can take the host's place.

**Tests:** `cli/host-install.test.ts › makes the host, runs the release's installer with its link and waits until Marfa hears from it, printing no link`, `› removes the host it made when the installer fails, giving the installer's reason with no link`.

### `cli/hosts-install-linked`

While this computer's program runs and is linked as a host that the Marfa of the command holds, by a link that works, the CLI MUST answer `marfa hosts install` without `--replace` with exit 0, that host and the outcome `unchanged`, making no host and running no installer.

**Reason:** a person or an agent can run the command again safely.

**Tests:** `cli/host-install.test.ts › names the host this computer already has and changes nothing, with a key too`.

### `cli/hosts-install-not-running`

If `marfa hosts install` runs without `--replace`, this computer's link works, `marfa-connector-host status --json` says that the program isn't running and the program wasn't installed with `--no-service`, then the CLI MUST exit 1 with `connector_host`, saying that the program isn't running, that `marfa-connector-host logs` shows its log and how to start it, making no host and running no installer.

**Reason:** a host whose program is stopped runs no connector. The command to start it is the service manager's where `status` names the service's file and label, and `marfa-connector-host run` otherwise.

**Tests:** `cli/host-install.test.ts › says that the program here isn't running, with its log and how to start it, and leaves one under the person's own supervisor to them`.

### `cli/hosts-install-not-running-json`

When the CLI refuses a command under `cli/hosts-install-not-running` with `--json`, the CLI MUST set `running` to `false` beside the envelope's `exit`.

**Tests:** `cli/host-install.test.ts › says that the program here isn't running, with its log and how to start it, and leaves one under the person's own supervisor to them`.

### `cli/hosts-install-own-supervisor`

If `marfa hosts install` runs without `--replace`, this computer's link works, the program isn't running and the program was installed with `--no-service`, then the CLI MUST exit 0 with the outcome `unchanged` and `running` `false`, saying that it isn't running.

**Reason:** the person starts the host under a supervisor of their own.

**Tests:** `cli/host-install.test.ts › says that the program here isn't running, with its log and how to start it, and leaves one under the person's own supervisor to them`.

### `cli/hosts-install-moved`

If `marfa hosts install` runs without `--replace` and Marfa refuses the key of the host this computer's program is linked as, while another key of that host is live, then the CLI MUST exit 1 with `connector_host`, saying that the host moved to another computer and naming `--replace`, and change nothing.

**Tests:** `cli/host-install.test.ts › says that another computer has the host once it moved, and names the host --replace replaces only while this computer has it`.

### `cli/hosts-install-unlinked`

If `marfa hosts install` runs without `--replace` and Marfa refuses the key of the host this computer's program is linked as, while no key of that host is live, then the CLI MUST exit 1 with `connector_host`, saying that no computer has the host and naming `--replace`, and change nothing.

**Tests:** `cli/host-install.test.ts › says that no computer has the host once its key is revoked, and changes nothing`.

### `cli/hosts-install-link-unknown`

If `marfa hosts install` runs without `--replace` and cannot learn whether this computer's link to a host that Marfa holds works, then the CLI MUST exit 1 with `connector_host`, saying so and naming `--replace`, and change nothing.

**Tests:** `cli/host-install.test.ts › says that it cannot tell whether the link here works, and changes nothing`, `› sends the host's key to no other Marfa that answers at the link's address`.

### `cli/hosts-install-replaced`

When `marfa hosts install --replace` replaces a link, the CLI MUST name the replaced host as `replaced` only if that link worked.

**Reason:** the answer tells the owner to remove the replaced host, which would stop a host that runs on another computer.

**Tests:** `cli/host-install.test.ts › says that another computer has the host once it moved, and names the host --replace replaces only while this computer has it`.

### `cli/hosts-install-elsewhere`

If `marfa hosts install` runs without `--replace` and this computer's program is linked to an address that is neither the address of the command nor the sign-in address of its Marfa, as a host that Marfa does not hold, then the CLI MUST exit 1 with `connector_host`, naming that address and `--replace`, and change nothing.

**Reason:** replacing the link deletes every connector's key and code on the computer.

**Tests:** `cli/host-install.test.ts › refuses a computer linked to another Marfa or to a host its Marfa forgot until --replace is given`.

### `cli/hosts-install-forgotten`

If `marfa hosts install` runs without `--replace` and this computer's program is linked to the Marfa of the command as a host that Marfa no longer holds, then the CLI MUST exit 1 with `connector_host`, saying so and naming `--replace`, and change nothing.

**Tests:** `cli/host-install.test.ts › refuses a computer linked to another Marfa or to a host its Marfa forgot until --replace is given`.

### `cli/hosts-install-replace`

Where `marfa hosts install` is given `--replace`, the CLI MUST pass `--replace` to `install-host.sh`.

**Reason:** the host's folder can hold a link where the program's command is missing.

**Tests:** `cli/host-install.test.ts › refuses a computer linked to another Marfa or to a host its Marfa forgot until --replace is given`, `› passes --replace on where the program's command is missing, and names it when the installer finds a link`.

### `cli/hosts-install-link-found`

If `install-host.sh` exits with 73, its code for a computer that is already linked, and `marfa hosts install` was not given `--replace`, then the CLI MUST say to run the command again with `--replace` in place of the installer's own words.

**Reason:** the installer names a `curl` command that needs a link, which the CLI never prints.

**Tests:** `cli/host-install.test.ts › passes --replace on where the program's command is missing, and names it when the installer finds a link`.

### `cli/hosts-install-confirm`

When the server answers `marfa hosts install` with `401 insufficient_user_authentication` for a sign-in kept in the keychain, without `--json` and where a browser can open, the CLI MUST open the approval page as `marfa login --fresh-sign-in` does and make the host once the owner approves.

**Reason:** making a host takes a recent sign-in (`plugins/host-step-up-challenge`).

**Tests:** `cli/host-install.test.ts › makes nothing when the owner refuses in the browser, and carries on once they confirm`.

### `cli/hosts-install-confirm-refused`

If the owner refuses the sign-in that `marfa hosts install` asks for, then the CLI MUST exit with a failure and make no host.

**Tests:** `cli/host-install.test.ts › makes nothing when the owner refuses in the browser, and carries on once they confirm`.

### `cli/hosts-install-confirm-unavailable`

If the server answers `marfa hosts install` with `401 insufficient_user_authentication` under `--json` or where no browser can open, then the CLI MUST exit 5, naming `marfa login --fresh-sign-in` and the command to run after it, and open no browser.

**Reason:** a program that reads `--json` cannot answer a browser.

**Tests:** `cli/host-install.test.ts › opens no browser with --json or where none can open, naming the commands to run`.

### `cli/hosts-install-key`

If the server answers `marfa hosts install` with `403 app_sign_in_required`, then the CLI MUST exit 1, naming `marfa login --fresh-sign-in` and the command to run after it with the server's address and without the key, and run no installer.

**Reason:** a key cannot make a host (`plugins/host-step-up-key`), and an agent needs the exact words to give the owner.

**Tests:** `cli/host-install.test.ts › tells a key which commands the owner runs on this computer, and makes nothing`.

### `cli/hosts-install-undone`

If `marfa hosts install` fails after it made the host and before its installer succeeded, then the CLI MUST remove the host with `DELETE /connector-hosts/{id}` and exit 1 with `connector_host`, giving the installer's reason.

**Reason:** a failed set-up leaves no host that never runs.

**Tests:** `cli/host-install.test.ts › removes the host it made when the installer fails, giving the installer's reason with no link`.

### `cli/hosts-install-unheard`

If a host that `marfa hosts install` set up with a service has no `last_seen_at` 60 seconds after its installer succeeded, then the CLI MUST keep the host and its program and exit 1 with `connector_host`, saying that the computer is linked, that Marfa has not heard from the host, and that `marfa-connector-host logs` shows its log.

**Reason:** the program holds a link that works, so removing the host would leave it with a dead one.

**Tests:** `cli/host-install.test.ts › keeps the host and its program once the installer succeeded, whatever it cannot learn after that`.

### `cli/hosts-install-unread`

If a read of the host fails after the installer of `marfa hosts install` succeeded, then the CLI MUST read it again until 60 seconds have passed since the installer succeeded, and then keep the host and its program and exit 1 with `connector_host`, naming what it does not know.

**Tests:** `cli/host-install.test.ts › asks again after a failed read of the host, and keeps the host when every read fails`.

### `cli/hosts-install-undo-failed`

If `marfa hosts install` cannot remove the host it made, then the CLI MUST name the `marfa hosts remove` command that removes it by its ID.

**Tests:** `cli/host-install.test.ts › names the command that removes the host when Marfa cannot be reached to remove it`.

### `cli/hosts-install-stopped`

When `marfa hosts install` is sent `SIGINT` after it made the host and before its installer succeeded, the CLI MUST remove the host before it ends.

**Tests:** `cli/host-install.test.ts › refuses a second set-up at once, and removes the host a stopped or killed one made`.

### `cli/hosts-install-stopped-linked`

When `marfa hosts install` is sent `SIGINT` after its installer succeeded, the CLI MUST keep the host and its program, and say that the computer is linked and that `marfa-connector-host logs` shows its log, before it ends.

**Tests:** `cli/host-install.test.ts › keeps the host and its program once the installer succeeded, whatever it cannot learn after that`.

### `cli/hosts-install-interrupted`

When `marfa hosts install` makes a host after an earlier run on the same computer ended before its installer succeeded and without removing the host it made, the CLI MUST remove that earlier host.

**Reason:** a run that is killed cannot clear up after itself.

**Tests:** `cli/host-install.test.ts › refuses a second set-up at once, and removes the host a stopped or killed one made`, `› keeps the host and its program once the installer succeeded, whatever it cannot learn after that`.

### `cli/hosts-install-at-once`

If `marfa hosts install` runs while another one for the same home folder does, then the CLI MUST exit 1 with `connector_host` and make no host.

**Reason:** each would replace the other's link.

**Tests:** `cli/host-install.test.ts › refuses a second set-up at once, and removes the host a stopped or killed one made`.

### `cli/hosts-install-unsupported`

If `marfa hosts install` runs and this computer is not a Mac or a Linux machine on `aarch64` or `x86_64`, has no `curl`, or has no login session for `launchd` or no systemd user manager to run the service, then the CLI MUST exit 1 with `connector_host`, naming what is missing, and make no host.

**Tests:** `cli/host-install.test.ts › names what is missing where no service can run the host, and installs none with --no-service`.

### `cli/hosts-install-no-service`

Where `marfa hosts install` is given `--no-service`, the CLI MUST pass it to `install-host.sh`, need no service manager and exit 0 without waiting for the host's `last_seen_at`.

**Reason:** the person starts the host under a supervisor of their own.

**Tests:** `cli/host-install.test.ts › names what is missing where no service can run the host, and installs none with --no-service`.

### `cli/hosts-remove-program`

When `marfa hosts remove` is given `--uninstall` and the host this computer's program is linked as, and that link works, the CLI MUST remove the host and then run `marfa-connector-host uninstall --yes`.

**Tests:** `cli/host-install.test.ts › removes this computer's program too with --uninstall, and says under --json whether it did`.

### `cli/hosts-remove-program-other`

If `marfa hosts remove` is given `--uninstall` and any other host, then the CLI MUST refuse with code `invalid` and remove nothing.

**Reason:** the flag names this computer's program, which another host does not run on.

**Tests:** `cli/host-install.test.ts › removes this computer's program too with --uninstall, and says under --json whether it did`.

### `cli/hosts-remove-program-moved`

If `marfa hosts remove` is given `--uninstall` and the host this computer's program is linked as, and that link does not work or the CLI cannot learn whether it does, then the CLI MUST refuse with code `invalid`, naming the reason and `marfa-connector-host uninstall`, and remove nothing.

**Reason:** removing a host that moved ends its key on the other computer and stops its connectors.

**Tests:** `cli/host-install.test.ts › refuses --uninstall once the host moved to another computer, and asks nothing at a terminal`, `› says that it cannot tell whether the link here works, and changes nothing`.

### `cli/hosts-remove-program-asks`

When `marfa hosts remove` is given the host this computer's program is linked as by a link that works, at a terminal and without `--json` or `--uninstall`, the CLI MUST ask whether to remove the program too before it removes the host.

**Tests:** `cli/host-install.test.ts › asks at a terminal before it removes this computer's program, and for no other host`.

### `cli/hosts-remove-program-left`

When `marfa hosts remove` without `--json` or `--uninstall` removes the host this computer's program is linked as by a link that does not work, or that the CLI cannot learn about, the CLI MUST say so and name `marfa-connector-host uninstall`, asking nothing.

**Tests:** `cli/host-install.test.ts › refuses --uninstall once the host moved to another computer, and asks nothing at a terminal`.

### `cli/hosts-remove-program-said`

When `marfa hosts remove` prints its answer under `--json`, the CLI MUST add `program_removed`, saying whether it removed the program from this computer.

**Tests:** `cli/host-install.test.ts › removes this computer's program too with --uninstall, and says under --json whether it did`.

### `cli/hosts-remove-program-failed`

If the program cannot be removed after `marfa hosts remove` removed its host, then the CLI MUST exit 1 with `connector_host`, saying that the host is removed and naming `marfa-connector-host uninstall --yes`.

**Tests:** `cli/host-install.test.ts › says the program is still here when it cannot be removed`.

## Pausing, running and previewing a connector

### `cli/plugins-control`

When `marfa plugins pause`, `marfa plugins resume`, `marfa plugins run` or `marfa plugins status` is given a plugin, the CLI MUST send `POST /plugins/{name}/connector/pause`, `POST /plugins/{name}/connector/resume`, `POST /plugins/{name}/connector/run` or `GET /plugins/{name}/connector`, and print the connector's state the server answers.

**Tests:** `cli/connector-control.test.ts › pauses, resumes and runs a connector now, and shows what the owner chose`.

### `cli/plugins-control-host`

When the CLI prints a connector's state without `--json`, the CLI MUST name the assigned host by its name, or by its ID where `GET /connector-hosts` does not give the name, and say that no host is assigned where none is.

**Tests:** `cli/connector-hosts.test.ts › names a connector's host in its state, or says that none is assigned`.

### `cli/plugins-interval`

When `marfa plugins interval` is given a plugin and a number of minutes, or a plugin and `--default`, the CLI MUST send `PUT /plugins/{name}/connector/interval` with that number as `every_minutes`, or `DELETE /plugins/{name}/connector/interval`, print the connector's state the server answers with the interval in force and whether it is the plugin's default or the owner's choice, and leave a number the server refuses to the server's refusal.

**Reason:** the bounds are the server's (`plugins/interval-invalid`), so the CLI checks none of them.

**Tests:** `cli/connector-control.test.ts › sets how often a connector runs, clears it back to the plugin's default, shows which is in force, and prints the server's refusal of a number out of range`.

### `cli/plugins-preview-draft`

When `marfa plugins mapping preview` is given `--file`, the CLI MUST send the object the file holds, as JSON or as YAML, as the `mapping` of `POST /plugins/{name}/connector/previews`.

**Tests:** `cli/connector-control.test.ts › asks for a mapping preview with a draft from a YAML file, and with --wait prints the connector's answer or refuses its failure`.

### `cli/plugins-preview-wait`

When `marfa plugins mapping preview` is given `--wait`, the CLI MUST read `GET /plugins/{name}/connector/previews/{id}` for the preview it asked for until the preview's `status` is no longer `pending` or the server answers `404 connector_preview_not_found`.

**Reason:** the server keeps a preview for 10 minutes, so the wait ends when the connector answers or the preview expires.

**Tests:** `cli/connector-control.test.ts › asks for a mapping preview with a draft from a YAML file, and with --wait prints the connector's answer or refuses its failure`.

### `cli/plugins-preview-ended`

If the preview `marfa plugins mapping preview --wait` waits on is answered `failed`, or the server answers `404 connector_preview_not_found` for it, then the CLI MUST exit 1 with `preview_ended`.

**Tests:** `cli/connector-control.test.ts › asks for a mapping preview with a draft from a YAML file, and with --wait prints the connector's answer or refuses its failure`.

## A connector's settings

### `cli/plugins-settings-list`

When `marfa plugins settings` is given a plugin and neither `--set` nor `--clear`, the CLI MUST send `GET /plugins/{name}/connector/settings` and print each setting's name, whether it is set, and the value of each setting that is not secret.

**Tests:** `cli/connector-settings.test.ts › lists and sets a connector's settings, each value sent as its kind, and refuses a secret named with --set`.

### `cli/plugins-settings-set`

When `marfa plugins settings` is given `--set <name>=<value>` once or more, the CLI MUST send one `PATCH /plugins/{name}/connector/settings` holding each value as the kind `GET /plugins/{name}/connector/settings` answers for its setting: a number for `number`, `true` or `false` for `boolean`, and text otherwise.

**Tests:** `cli/connector-settings.test.ts › lists and sets a connector's settings, each value sent as its kind, and refuses a secret named with --set`.

### `cli/plugins-settings-clear`

When `marfa plugins settings` is given `--clear <name>` once or more, the CLI MUST send one `PATCH /plugins/{name}/connector/settings` giving each named setting `null`, together with each value `--set` gives.

**Reason:** a setting goes back to its default only when its value is removed, and clearing a setting carries no value to keep out of a process list.

**Tests:** `cli/connector-settings.test.ts › clears any setting with --clear, a secret too, in the one request that carries --set, and refuses a name not declared or given to both`.

### `cli/plugins-settings-undeclared`

If `marfa plugins settings` is given `--set` or `--clear` naming a setting `GET /plugins/{name}/connector/settings` does not answer, then the CLI MUST exit 2 with `usage` and send no `PATCH /plugins/{name}/connector/settings`.

**Tests:** `cli/connector-settings.test.ts › clears any setting with --clear, a secret too, in the one request that carries --set, and refuses a name not declared or given to both`.

### `cli/plugins-settings-set-and-clear`

If `marfa plugins settings` is given one setting's name with both `--set` and `--clear`, then the CLI MUST exit 2 with `usage` and send no `PATCH /plugins/{name}/connector/settings`.

**Reason:** one request cannot both set a setting and remove its value.

**Tests:** `cli/connector-settings.test.ts › clears any setting with --clear, a secret too, in the one request that carries --set, and refuses a name not declared or given to both`.

### `cli/plugins-settings-secret-refused`

If `marfa plugins settings` is given `--set` naming a setting the server answers as secret, then the CLI MUST exit 2 with `usage`, name `marfa plugins secret`, print no part of the value and send no `PATCH /plugins/{name}/connector/settings`.

**Reason:** a value on a command line is kept in the shell's history and shown to other processes on the machine.

**Tests:** `cli/connector-settings.test.ts › lists and sets a connector's settings, each value sent as its kind, and refuses a secret named with --set`.

### `cli/plugins-secret-stdin`

When `marfa plugins secret` is given a plugin and a setting without `--clear`, the CLI MUST read the value from standard input, or from a prompt with no echo when standard input is a terminal, drop one line ending at its end, and send it as text in `PATCH /plugins/{name}/connector/settings`.

**Tests:** `cli/connector-settings.test.ts › sets a secret from standard input without printing it, clears it with --clear, and refuses one given as an argument`.

### `cli/plugins-secret-many`

When `marfa plugins secret` is given a setting whose `multiline` is `true` and standard input is a terminal, the CLI MUST take many lines for it.

**Tests:** `cli/connector-settings.test.ts › gives a secret of one line the first line pasted at a terminal and throws the rest away, saying so, and one of many lines every line`.

### `cli/plugins-secret-argument`

If `marfa plugins secret` is given a value as an argument, then the CLI MUST exit 2 with `usage`, print no part of the value and send no `PATCH /plugins/{name}/connector/settings`.

**Tests:** `cli/connector-settings.test.ts › sets a secret from standard input without printing it, clears it with --clear, and refuses one given as an argument`.

### `cli/plugins-secret-clear`

When `marfa plugins secret` is given `--clear`, the CLI MUST send `PATCH /plugins/{name}/connector/settings` giving the setting `null`, and read nothing from standard input.

**Tests:** `cli/connector-settings.test.ts › sets a secret from standard input without printing it, clears it with --clear, and refuses one given as an argument`.

### `cli/plugins-secret-not-printed`

The CLI MUST NOT print the value of a connector's secret setting.

**Tests:** `cli/connector-settings.test.ts › sets a secret from standard input without printing it, clears it with --clear, and refuses one given as an argument`.

## A connector's sign-in

### `cli/plugins-sign-in`

When `marfa plugins sign-in` is given a plugin, the CLI MUST send `POST /plugins/{name}/connector/sign-in`, with `return_to` when `--return-to` gives it, and print the `url` it answers.

**Tests:** `cli/connector-sign-in.test.ts › prints the address to open, and with --wait exits 0 once the owner's browser finishes the sign-in`.

### `cli/plugins-sign-in-wait`

Where `marfa plugins sign-in` is given `--wait`, when `GET /plugins/{name}/connector/sign-in` answers the `id` the CLI's start answered with `status` `signed_in`, the CLI MUST exit 0.

**Tests:** `cli/connector-sign-in.test.ts › prints the address to open, and with --wait exits 0 once the owner's browser finishes the sign-in`.

### `cli/plugins-sign-in-wait-ended`

Where `marfa plugins sign-in` is given `--wait`, if `GET /plugins/{name}/connector/sign-in` answers the `id` the CLI's start answered with `status` `failed` or `expired`, then the CLI MUST exit 1 with `sign_in_ended`.

**Tests:** `cli/connector-sign-in.test.ts › exits 1 with sign_in_ended when the sign-in it waits on expires`.

### `cli/plugins-sign-in-wait-replaced`

Where `marfa plugins sign-in` is given `--wait`, if `GET /plugins/{name}/connector/sign-in` answers an `id` other than the one the CLI's start answered, then the CLI MUST exit 1 with `sign_in_ended`, naming the sign-in it started `replaced`.

**Reason:** another start for the same plugin replaces the sign-in the CLI waits on, and the browser that finishes the other one did not finish this one.

**Tests:** `cli/connector-sign-in.test.ts › exits 1 with sign_in_ended, naming its sign-in replaced, when a later start replaces the one it waits on`.

## Type guidance

To keep a type's guidance in a separate Markdown file, name it `PATH.md` and place it beside `PATH.json`.

### `cli/types-guidance-file`

When `marfa types register`, `marfa types replace` or `marfa types normalize` reads a definition that names no `guidance` from `--file PATH.json`, and the folder holds an entry named exactly `PATH.md` that is a regular file or a link to one, is UTF-8 with no byte-order mark and holds more than white space, the CLI MUST send the text of `PATH.md` with its trailing whitespace removed as the definition's `guidance`.

**Reason:** a folder that can be entered but not listed still opens `PATH.md` by its name, so its guidance is sent; there the CLI cannot tell `PATH.md` from a name that differs only by case.

**Tests:** `device/types-guidance-live.test.ts › sends the Markdown file beside the definition as its guidance on register, replace and normalize`, `› reads only the entry named exactly PATH.md as guidance, and follows a link`, `› refuses a Markdown file that cannot be read, sending no request, and reads one in a folder that cannot be listed`.

### `cli/types-guidance-no-file`

When `marfa types register` or `marfa types replace` reads its definition from `--body` or from `--file -`, or from `--file PATH.json` with no entry named exactly `PATH.md` beside it (in a folder the CLI can list, a file `PATH.MD` is not that entry, on any file system), the CLI MUST send the definition as it is, but for the `revision` a replacement names (`cli/types-replace-revision`, `cli/types-replace-revision-given`).

**Reason:** a replacement without guidance removes it (`types/guidance-replace-permission`), so the command adds nothing the author did not write.

**Tests:** `device/types-guidance-live.test.ts › sends a definition as it is when no Markdown file sits beside it, on register and replace, from a file, --body and --file -`, `› reads only the entry named exactly PATH.md as guidance, and follows a link`.

### `cli/types-guidance-empty-file`

When `marfa types register`, `marfa types replace` or `marfa types normalize` reads a definition that names no `guidance` from `--file PATH.json`, and the file `PATH.md` is UTF-8 with no byte-order mark and holds only white space, the CLI MUST send the definition with no `guidance`.

**Tests:** `device/types-guidance-live.test.ts › sends no guidance for a Markdown file that holds only whitespace`.

### `cli/types-guidance-ambiguous`

If the definition of `--file PATH.json` names `guidance` and the file `PATH.md` can be read, then the CLI MUST exit 1 with `invalid` and a message that names `guidance_named_twice`, whether or not the file holds more than white space.

**Reason:** two places for one text cannot both be right.

**Tests:** `device/types-guidance-live.test.ts › exits 1 with invalid for a definition that names guidance beside a Markdown file, on register, replace and normalize`, `› judges an unreadable Markdown file before the definition's own guidance, and a readable empty one beside it as named twice`.

### `cli/types-guidance-ambiguous-offline`

If the definition of `--file PATH.json` names `guidance` and the file `PATH.md` can be read, then the CLI MUST send no request.

**Tests:** `device/types-guidance-live.test.ts › sends no request for a definition that names guidance beside a Markdown file, though the same definition without the file sends one`.

### `cli/types-guidance-file-refused`

If the entry `PATH.md` beside `--file PATH.json` cannot be read, is not UTF-8, starts with a byte-order mark, or is not a regular file because it is a folder or a link that points at nothing or at something that is not a regular file, then the CLI MUST exit 1 with `invalid` and a message that names `guidance_file_unreadable`, whether or not the definition names `guidance`.

**Reason:** a byte-order mark would be stored as the first character of the guidance, and text that is not UTF-8 cannot be sent. An unreadable file is judged first, so that a file that cannot be read is never taken for one that holds nothing.

**Tests:** `device/types-guidance-live.test.ts › exits 1 with invalid for a Markdown file that is not UTF-8 or starts with a byte-order mark, on register, replace and normalize`, `› refuses a Markdown name that is a folder or a link to nothing, sending no request`, `› refuses a Markdown file that cannot be read, sending no request, and reads one in a folder that cannot be listed`, `› judges an unreadable Markdown file before the definition's own guidance, and a readable empty one beside it as named twice`.

### `cli/types-guidance-file-offline`

If the entry `PATH.md` beside `--file PATH.json` cannot be read, is not UTF-8, starts with a byte-order mark, or is not a regular file because it is a folder or a link that points at nothing or at something that is not a regular file, then the CLI MUST send no request.

**Tests:** `device/types-guidance-live.test.ts › sends no request for a Markdown file that is not UTF-8 or starts with a byte-order mark, though a readable one sends one`, `› refuses a Markdown name that is a folder or a link to nothing, sending no request`, `› refuses a Markdown file that cannot be read, sending no request, and reads one in a folder that cannot be listed`.

### `cli/types-get-guidance`

When `marfa types get` reads a type that has guidance or ancestors that carry guidance, the CLI MUST print the type's `guidance` and its `ancestor_guidance`, as JSON members under `--json` and as text otherwise.

**Tests:** `device/types-guidance-live.test.ts › prints a type's guidance and its ancestors' as members under --json and as text otherwise`.

## Writes that name what they change

The server takes a type replacement or delete only with the type's `revision` (`types/revision-required`), and a webhook change only with its `version` (`events/webhook-version-required`).

### `cli/types-replace-revision`

When `marfa types replace` is given no `--revision` and a definition that names no `revision`, the CLI MUST send as the definition's `revision` the one `GET /types/{id}` answers it just before.

**Tests:** `device/contract.test.ts › reads a type's revision before replacing it or removing it, and sends one it is given without reading`.

### `cli/types-replace-revision-given`

Where `marfa types replace` is given `--revision` or a definition that names a `revision`, the CLI MUST send that one, `--revision` before the definition's, without reading the type.

**Reason:** the revision a person read, such as the one `types get --json` printed into the file they edited, guards against every change since then.

**Tests:** `device/contract.test.ts › reads a type's revision before replacing it or removing it, and sends one it is given without reading`.

### `cli/types-delete-revision`

When `marfa types delete` is given no `--revision`, the CLI MUST send as the `revision` query parameter the one `GET /types/{id}` answers it just before.

**Tests:** `device/contract.test.ts › reads a type's revision before replacing it or removing it, and sends one it is given without reading`.

### `cli/types-revision-unread`

If the read `marfa types replace` or `marfa types delete` makes is answered `409 type_chain_unresolvable` or `404 type_not_found`, then the CLI MUST send the write with no `revision`.

**Reason:** such a type has none. These commands are how a type that does not read is repaired or removed (`types/revision-unread`), and the server's answer to the write says why a missing one cannot be changed.

**Tests:** `device/contract.test.ts › sends the write with no revision for a type that does not read or is not there`.

### `cli/webhooks-update-version`

When `marfa webhooks update` is given no `--version`, the CLI MUST send as `version` the one `GET /webhooks/{id}` answers it just before.

**Tests:** `device/contract.test.ts › reads a webhook's version before changing it, and sends one it is given without reading`.

### `cli/webhooks-update-version-given`

Where `marfa webhooks update` is given `--version`, the CLI MUST send that one without reading the webhook.

**Tests:** `device/contract.test.ts › reads a webhook's version before changing it, and sends one it is given without reading`.

### `cli/types-move-confirm`

Where `marfa types move` is given `--confirm`, the CLI MUST send its value as the move's `confirm`.

**Tests:** `cli/doors.test.ts › moves only what a dry run showed, by the confirm it printed`.

### `cli/types-move-confirm-printed`

When `marfa types move --dry-run` prints its answer as text, the CLI MUST print the answer's `confirm`.

**Tests:** `cli/doors.test.ts › moves only what a dry run showed, by the confirm it printed`.

### `cli/types-move-left-printed`

When `marfa types move` prints as text a job that answers settings in `result.settings_left`, the CLI MUST name each of them.

**Tests:** `device/contract.test.ts › names each setting a confirmed move left as it was`.

### `cli/types-move-refused-printed`

When `marfa types move` prints as text a job that answers an `error` on a setting in `result.settings_left`, the CLI MUST print that `error`'s `code` beside the setting.

**Tests:** `device/contract.test.ts › says why a confirmed move left a setting its dry run showed, and exits with an error`.

### `cli/types-move-refused-exit`

If a job `marfa types move` waited for answers an `error` on a setting in `result.settings_left`, then the CLI MUST exit with an error.

**Reason:** the person agreed to that setting's rewrite, and it still names the old type.

**Tests:** `device/contract.test.ts › says why a confirmed move left a setting its dry run showed, and exits with an error`.

## Normalizing a type definition

### `cli/normalize-cli`

When a caller runs `marfa types normalize` with a definition supplied by `--body`, `--file PATH` or `--file -`, the CLI MUST send the definition it read, with the `guidance` that `cli/types-guidance-file` takes from `PATH.md`, to `POST /types/normalize` and return its answer.

**Reason:** a `PATH.md` the CLI refuses (`cli/types-guidance-ambiguous`, `cli/types-guidance-file-refused`) sends no request.

**Tests:** `cli/doors.test.ts › normalizes an inline or stdin declaration with a read-only key and compares the registered definition`.

## The CLI's keys

### `cli/command-mint-nothing`

When `marfa keys create` runs with `--no-permissions`, the CLI MUST mint a key holding nothing in `permissions` and in each of the five maps.

**Tests:** `cli/instance.test.ts › mints, lists, changes and revokes a key, and a revoked key is refused with exit 5`.

### `cli/command-update-nothing`

When `marfa keys update` runs with `--no-permissions`, the CLI MUST name `permissions` and every map empty, so the key holds nothing in any of them.

**Reason:** A key minted too wide is narrowed to nothing in place, rather than revoked and minted again.

**Tests:** `cli/instance.test.ts › mints, lists, changes and revokes a key, and a revoked key is refused with exit 5`.

### `cli/command-update-one-map`

When `marfa keys update` runs with one `--no-<map>` option, the CLI MUST empty that map and leave every other family as it was.

**Tests:** `cli/instance.test.ts › empties one key permission map at a time and retains every other family`.

### `cli/command-expires-in`

When `marfa keys create` or `marfa keys update` runs with `--expires-in`, the CLI MUST send `expires_at` as the time on its own clock plus that duration.

**Reason:** The duration is the CLI's, measured on its own clock; the server holds only the time it is sent.

**Tests:** `cli/instance.test.ts › mints a key with an expiry, changes and clears it, and a key past it is refused with exit 5`.

### `cli/command-expires-at`

When `marfa keys create` or `marfa keys update` runs with `--expires-at`, the CLI MUST send that time as `expires_at`, as it was written.

**Tests:** `cli/instance.test.ts › mints a key with an expiry, changes and clears it, and a key past it is refused with exit 5`.

### `cli/command-no-expiry`

When `marfa keys update` runs with `--no-expiry`, the CLI MUST send `expires_at` as `null`.

**Tests:** `cli/instance.test.ts › mints a key with an expiry, changes and clears it, and a key past it is refused with exit 5`.

### `cli/command-expiry-duration`

If `marfa keys create` or `marfa keys update` runs with an `--expires-in` that is not a whole number above zero and one of the units `s`, `m`, `h`, `d` or `w`, then the CLI MUST exit 1 with the code `invalid` and send nothing.

**Tests:** `cli/instance.test.ts › mints a key with an expiry, changes and clears it, and a key past it is refused with exit 5`.

### `cli/command-expiry-conflict`

If `marfa keys create` or `marfa keys update` runs with both `--expires-in` and `--expires-at`, then the CLI MUST exit 2 with the code `usage`.

**Tests:** `cli/instance.test.ts › mints a key with an expiry, changes and clears it, and a key past it is refused with exit 5`.

### `cli/command-no-expiry-conflict`

If `marfa keys update` runs with `--no-expiry` and with `--expires-in` or `--expires-at`, then the CLI MUST exit 2 with the code `usage`.

**Tests:** `cli/instance.test.ts › mints a key with an expiry, changes and clears it, and a key past it is refused with exit 5`.

### `cli/command-revoked-key`

When the server refuses a request the CLI sends under a revoked key, the CLI MUST exit 5 and report `unauthorized`.

**Tests:** `cli/instance.test.ts › mints, lists, changes and revokes a key, and a revoked key is refused with exit 5`.

## What a key holds, in the approval pages' words

### `cli/access-words-cli`

Where the CLI prints what a key or an app holds in its readable output, the CLI MUST name each level of access it prints as "Read and Edit", "Read Only" or "No Access", and each permission by the title the approval pages use.

**Tests:** `cli/access-words.test.ts › prints what a key holds in the words the approval pages use`.

## The owner's password and one setting

`marfa owner password` replaces the owner's password through `PUT /owner/password`, and `marfa config set` and `config unset` change one setting through `PATCH /config`, each with a key, an app's token or the private socket.

### `cli/owner-password-request`

When `owner password --stdin` reads a JSON object with `current_password` and `new_password`, the CLI MUST send one `PUT /owner/password` with that object, through its selected credential or private socket.

**Tests:** `cli/owner-commands.test.ts › replaces the owner's password with a key and with the private socket, asking for no password as an argument`.

### `cli/owner-password-no-argument`

If `owner password` is given a password as an argument or an option, then the CLI MUST exit 2 with `usage` and send nothing.

**Reason:** an argument stays in the process list and in a shell's history.

**Tests:** `cli/owner-commands.test.ts › replaces the owner's password with a key and with the private socket, asking for no password as an argument`.

### `cli/owner-password-no-terminal`

If `owner password` runs with no terminal and without `--stdin`, then the CLI MUST exit 2 with `usage`, naming `--stdin`, and send nothing.

**Tests:** `cli/owner-commands.test.ts › replaces the owner's password with a key and with the private socket, asking for no password as an argument`.

### `cli/owner-password-refusal-through-socket`

If the server answers `PUT /owner/password` with `401` through `--socket PATH`, then the CLI MUST report the server's refusal in the server's own words, without the sentence that the operation needs a key.

**Reason:** the private socket carries no key, but this door asks for the current password, so its `401` is that password's refusal and not a missing credential.

**Tests:** `cli/owner-commands.test.ts › replaces the owner's password with a key and with the private socket, asking for no password as an argument`.

### `cli/owner-password-refusal-exit`

If the server answers `PUT /owner/password` with `401`, then the CLI MUST fail with exit `1`, through a key, an app's token or `--socket PATH`.

**Reason:** exit `5` tells a person to sign in again, and a key that just passed the server's check, or the socket, is not what this `401` refuses: the current password is.

**Tests:** `cli/owner-commands.test.ts › replaces the owner's password with a key and with the private socket, asking for no password as an argument`.

### `cli/owner-recover-reports-passkeys`

When `owner recover` recovers the owner's password, the CLI MUST print how many passkeys still sign in.

**Tests:** `cli/owner-recover.test.ts › prints how many passkeys still sign in, and removes them only with --remove-passkeys`.

### `cli/owner-recover-remove-hint`

When `owner recover` recovers the owner's password and at least one passkey still signs in, the CLI MUST say to run it again with `--remove-passkeys`.

**Tests:** `cli/owner-recover.test.ts › prints how many passkeys still sign in, and removes them only with --remove-passkeys`.

### `cli/owner-recover-keeps-passkeys`

When `owner recover` recovers the owner's password without `--remove-passkeys`, the CLI MUST leave every passkey able to sign in.

**Tests:** `cli/owner-recover.test.ts › prints how many passkeys still sign in, and removes them only with --remove-passkeys`.

### `cli/owner-recover-remove-flag`

When `owner recover --remove-passkeys` recovers the owner's password, the CLI MUST leave no passkey able to sign in.

**Tests:** `cli/owner-recover.test.ts › prints how many passkeys still sign in, and removes them only with --remove-passkeys`.

### `cli/config-set-request`

When a person runs `config set <name> <value>`, the CLI MUST read `GET /config/settings` and send one `PATCH /config` that holds `<name>`, with the value as the kind the listed setting holds: a number, a boolean, a list of the comma-separated entries or text, and no other member without `--confirm-address-change` (`cli/command-address-change-flag`).

**Reason:** a body written by hand sends a number as text or a boolean as a word, and the server refuses it.

**Tests:** `cli/owner-commands.test.ts › sets one setting by name as the kind it holds, and removes it`.

### `cli/config-set-refused-value`

If `config set` is given a name the settings listing lacks, or a value that is not of the kind the listed setting holds, then the CLI MUST exit 2 with `usage` and send no `PATCH /config`.

**Tests:** `cli/owner-commands.test.ts › sets one setting by name as the kind it holds, and removes it`.

### `cli/config-unset-request`

When a person runs `config unset <name>`, the CLI MUST send one `PATCH /config` that holds `<name>`, set to `null`, and no other member without `--confirm-address-change` (`cli/command-address-change-flag`).

**Tests:** `cli/owner-commands.test.ts › sets one setting by name as the kind it holds, and removes it`.

### `cli/config-set-secret-stdin`

When `config set` names a setting that the listing marks as a secret, the CLI MUST read its value from standard input, or from a prompt with no echo when standard input is a terminal, and send it as text.

**Tests:** `cli/owner-commands.test.ts › reads a secret setting from standard input and refuses it as an argument`.

### `cli/config-set-secret-argument`

If `config set` is given a value as an argument for a setting that the listing marks as a secret, then the CLI MUST exit 2 with `usage`, print no part of the value and send no `PATCH /config`.

**Reason:** an argument stays in the process list and in a shell's history.

**Tests:** `cli/owner-commands.test.ts › reads a secret setting from standard input and refuses it as an argument`.

### `cli/config-settings-secret-plain`

When `config settings` prints without `--json`, the CLI MUST show a secret setting's value as `(set)` while the listing marks it `set`, and as `(not set)` otherwise.

**Reason:** the listing holds no secret's value, so a set secret would otherwise read as one never set.

**Tests:** `cli/owner-commands.test.ts › shows in plain output whether a secret setting is set, and names a stored value it cannot read as unreadable`.

### `cli/config-settings-unreadable-plain`

When `config settings` prints without `--json`, the CLI MUST print `unreadable` in the `from` column of each setting that the listing marks `unreadable`.

**Reason:** a stored value the server cannot read is not in force, so the owner needs to set it again.

**Tests:** `cli/owner-commands.test.ts › shows in plain output whether a secret setting is set, and names a stored value it cannot read as unreadable`.

### `cli/config-settings-start-only-plain`

When `config settings` prints without `--json`, the CLI MUST list each setting that the listing names in `start_only`, as `(set)` while the listing marks it `set` and as `(not set)` otherwise.

**Reason:** the listing holds no value for these settings, and an owner reads from it whether the environment sets one, such as `MARFA_KEY_SALT`.

**Tests:** `cli/owner-commands.test.ts › lists in plain output every setting only the environment sets, and whether it is set`.

## The owner's passkeys

### `cli/passkey-add-link`

If the server answers `marfa owner passkeys add` with anything but one `http` or `https` address free of white space, control characters and bidirectional formatting characters, then the CLI MUST refuse it `invalid`, showing it with its control and bidirectional formatting characters escaped, and open nothing.

**Reason:** the system's opener also starts programs, opens files and mounts shares, and what it is handed comes from the server. The host is not checked, because the owner signs in at the instance's configured address (`authentication/passkey-add-url`), which can differ from the one the CLI was given.

**Tests:** `cli/passkey-link.test.ts › opens only an http or https address for a passkey, on any host, and refuses anything else with the address escaped`.

## Checking for a new release

`marfa update check` has the server check for a new release now, and `marfa update status` reads what the last check found.

### `cli/update-check-request`

When a person runs `update check`, the CLI MUST send one `POST /housekeeping/release-check/run`, and once that run succeeds print what `update status` prints.

**Tests:** `cli/update-check.test.ts › runs the release check and prints what update status prints`.

### `cli/update-check-failed`

If the check that `update check` ran did not find the newest release, because the run failed or `check_error` of `GET /update` is not `null` after it, then the CLI MUST exit 3 with the code `release_check_failed` and the server's reason.

**Reason:** the server ends the run of a failed check as `succeeded` (`updates/check-run-succeeds`), so a script that read exit 0 would take a failed check for no newer release.

**Tests:** `cli/update-check.test.ts › exits 3 with the reason when the check fails, so a script does not read it as nothing newer`.

### `cli/update-check-off`

If a person runs `update check` while the stored setting `update_check_enabled` is `false`, then the CLI MUST exit 1, saying that the check is off and that `marfa config set update_check_enabled true` turns it on.

**Tests:** `cli/update-check.test.ts › says that the check is off and how to turn it on while update_check_enabled is false`.

### `cli/update-check-running`

If a person runs `update check` while a check for a release is already running, then the CLI MUST exit 3, saying that one is already running and that `marfa update status` shows what it finds.

**Reason:** the running check answers the same question, so there is nothing to fix and a later try succeeds.

**Tests:** `cli/update-check.test.ts › exits 3 while a check is already running, saying where to read what it finds`.

### `cli/update-check-needs-read`

If the credential of `update check` holds `instance.maintain` and lacks `instance.read`, then the CLI MUST exit 1 with the server's refusal of `GET /update` once the check has run.

**Reason:** the check needs one permission and what it found needs the other, so the refusal names the one that is missing.

**Tests:** `cli/update-check.test.ts › refuses a key without instance.maintain before anything is asked, and one without instance.read once the check has run`.

## Bin commands

### `cli/owner-trash-cli`

When a caller runs `marfa --socket PATH items bin list` or `items bin empty`, or `items trash`, `items restore` or `items purge` with the item and its `--version`, the CLI MUST use the corresponding operation through private local authority.

**Tests:** `cli/item-summaries.test.ts › manages trash through local authority with summary responses`, `device/contract.test.ts › holds every bin command to the contract through its private socket`.

### `cli/owner-empty-bin-cli`

When a caller runs `marfa --socket PATH items bin empty --confirm PURGE`, the CLI MUST send each batch's `next_cursor` back to `POST /trash/empty` until the server names none.

**Reason:** the server deletes at most 200 items at a time, so a person with a bigger bin would otherwise copy a cursor between runs.

**Tests:** `cli/item-summaries.test.ts › sends each batch's cursor back until the server names none, so a bin of more than 200 empties in one command`.

### `cli/owner-empty-bin-progress`

When a caller runs `marfa --socket PATH items bin empty --confirm PURGE` without `--json`, the CLI MUST print how many items have been deleted so far after each batch that has a `next_cursor`, and the total at the end.

**Tests:** `cli/item-summaries.test.ts › prints how many items have been deleted so far after each batch that has another to follow, and the total at the end`.

### `cli/owner-empty-bin-json`

When a caller runs `marfa --socket PATH items bin empty --confirm PURGE --json`, the CLI MUST print one JSON object holding `purged`, `stayed` and `failures`.

**Tests:** `cli/item-summaries.test.ts › prints one JSON object of purged, stayed and failures under --json, with no line for a batch`.

### `cli/owner-empty-bin-exit`

When a caller runs `marfa --socket PATH items bin empty --confirm PURGE` and no deletion was left unconfirmed, the CLI MUST exit `0`.

**Tests:** `cli/item-summaries.test.ts › exits 0 when no deletion was left unconfirmed`.

### `cli/owner-empty-bin-unconfirmed`

If a batch of `marfa --socket PATH items bin empty --confirm PURGE` lists a deletion that could not be confirmed, then the CLI MUST exit with a code other than `0`.

**Tests:** `cli/item-summaries.test.ts › stops an uncertain bin emptying and exposes its outcome through the real socket CLI`.

### `cli/trash-named-cli`

When `marfa items trash-named` names items, the CLI MUST send them to `POST /items/trash-named`, giving a version to each item named as `ID@VERSION` and to no other.

**Tests:** `cli/items.test.ts › trashes only the items trash-named names, judging the version after an @`.

## An app's data

### `cli/app-data-delete-pages`

When a caller runs `marfa apps vendors data delete VENDOR --confirm PURGE`, the CLI MUST send `DELETE /app-vendors/{vendor}/data` again until the server answers `remaining_items` as `0`.

**Reason:** the server deletes at most 1,000 items a request, so a person whose app kept more would otherwise run the command again and again.

**Tests:** `cli/app-data.test.ts › lists an app's data and deletes it in pages until none is left, and refuses the delete without --confirm PURGE`.

### `cli/app-data-delete-progress`

When a caller runs `marfa apps vendors data delete VENDOR --confirm PURGE` without `--json`, the CLI MUST print how many items have been deleted so far and how many are left after each request that leaves items, and the totals of items and types at the end.

**Tests:** `cli/app-data.test.ts › lists an app's data and deletes it in pages until none is left, and refuses the delete without --confirm PURGE`.

### `cli/app-data-delete-confirm`

If a caller runs `marfa apps vendors data delete VENDOR` without `--confirm PURGE`, then the CLI MUST exit with a code other than `0` and send no delete.

**Reason:** the data purges, and only a backup taken before brings it back, so the command asks for the word out loud, as `marfa items bin empty` does.

**Tests:** `cli/app-data.test.ts › lists an app's data and deletes it in pages until none is left, and refuses the delete without --confirm PURGE`.

### `cli/remove-data-refuses`

If a caller runs `marfa apps revoke ID --remove-data` or `marfa sign-ins end ID --remove-data` with neither `--dry-run` nor `--confirm`, at no terminal or with `--json`, then the CLI MUST exit with a code other than `0`, end nothing, and say to run it with `--dry-run` and then with `--confirm`.

**Reason:** the data purges, and a script that has not shown what goes has not agreed to it.

**Tests:** `cli/app-data.test.ts › ends an app with its data with apps revoke --remove-data, and keeps it without`.

### `cli/remove-data-prompt`

When a caller runs `marfa apps revoke ID --remove-data` or `marfa sign-ins end ID --remove-data` with neither `--dry-run` nor `--confirm` at a terminal without `--json`, the CLI MUST print what would end and be deleted and ask whether to delete it for good, with no as the default.

**Reason:** the person sees what goes before answering, and an answer other than yes ends nothing.

**Tests:** `cli/app-data.test.ts › asks at a terminal before deleting an app's data, and ends nothing unless the answer is yes`.

### `cli/end-dry-run`

When a caller runs `marfa apps revoke ID --dry-run` or `marfa sign-ins end ID --dry-run`, the CLI MUST print what would end and be deleted, name the `--confirm` value to run it again with, end nothing, and with `--json` print the server's answer.

**Tests:** `cli/app-data.test.ts › ends an app with its data with apps revoke --remove-data, and keeps it without`.

### `cli/end-dry-run-links`

When a caller runs `marfa apps revoke ID --remove-data --dry-run` or `marfa sign-ins end ID --remove-data --dry-run` and the server's answer counts links under `data`, the CLI MUST print how many links to other items are deleted.

**Reason:** the person sees the links that go with the data before running it again with `--confirm`.

**Tests:** `cli/app-data.test.ts › says in a dry run how many links to other items the removal deletes, and ends nothing on a confirm given before one was made`.

### `cli/end-confirm`

When a caller runs `marfa apps revoke ID` or `marfa sign-ins end ID` with `--confirm` and the value a dry run printed, the CLI MUST send that value.

**Tests:** `cli/app-data.test.ts › ends an app with its data with apps revoke --remove-data, and keeps it without`.

### `cli/end-confirm-stale`

If the server answers `confirmation_stale` to `marfa apps revoke ID --confirm VALUE` or `marfa sign-ins end ID --confirm VALUE`, then the CLI MUST exit with a code other than `0` and say that nothing ended and to run `--dry-run` again.

**Tests:** `cli/app-data.test.ts › ends nothing on a confirm that an added item made stale, and refuses a dry run with a confirm`.

### `cli/end-confirm-conflict`

If a caller runs `marfa apps revoke ID` or `marfa sign-ins end ID` with both `--dry-run` and `--confirm`, then the CLI MUST exit with a code other than `0` and send nothing.

**Tests:** `cli/app-data.test.ts › ends nothing on a confirm that an added item made stale, and refuses a dry run with a confirm`.

## Item summaries

### `cli/owner-summaries-cli`

When a caller runs `marfa --socket PATH items summaries`, the CLI MUST send the optional `--type`, `--q`, `--limit` and `--cursor` filters to `GET /items/summaries` through private local authority and return its summary page.

**Tests:** `cli/item-summaries.test.ts › lists and searches names through local authority without item content`.

## Names in item lists

### `cli/list-item-names`

When the CLI prints a table of items without `--json`, the CLI MUST show as each item's title the name that `types/item-name-part` to `types/item-name-text` give it, and no title where they give none.

**Tests:** `cli/item-names.test.ts › names each item in every item list by Marfa's rule`, `› names each item in a copy's lists by the same rule`.

### `cli/list-json-display`

When the CLI prints a list of items under `--json` without `--include display`, the CLI MUST NOT ask the server for `display`.

**Tests:** `cli/item-names.test.ts › asks for no display under --json`.

### `cli/list-names-without-display`

If the server refuses `display` in `include`, then the CLI MUST list the items, naming each by `types/item-name-fields` to `types/item-name-text` with the display hints of the types Marfa ships.

**Reason:** a server from before `display` still holds the items, and only a part's host, which it does not send, is missing from the name.

**Tests:** `cli/item-names.test.ts › lists the items of a server that refuses display, naming each by its own fields`.

## Connector problems

### `cli/problems-cli`

When `marfa --json connectors list` returns a registration, the CLI MUST include its current problems.

**Tests:** `cli/connectors.test.ts › registers, heartbeats, reports a run, and is removed by the operator`.

### `cli/problems-cli-plain`

When `marfa connectors list` returns a registration, the CLI MUST show its current problems in its plain output.

**Tests:** `cli/connectors.test.ts › registers, heartbeats, reports a run, and is removed by the operator`.

### `cli/connector-host-sandbox`

When a person inspects a connector with `marfa plugins status`, `marfa connectors get` or `marfa connectors list`, the CLI MUST show the host sandbox status the server returned, including the warning when the host reports `off`.

**Tests:** `cli/connector-control.test.ts › shows the host sandbox status and warning when inspecting the plugin and its registration`.

## The program launchd starts

On macOS, launchd starts a copy of `marfa` named `marfa` in `Library/Application Support/Marfa` under the home directory. The launchd agents of every native install of the account and of `folders autostart` start by this one copy, and the copy starts the `marfa` that the agent names as its child. macOS keeps the owner's answer about a disk, a network volume or a private folder by the path of the program that launchd started.

### `cli/launchd-one-program`

Where launchd runs a native install or the watch of `folders autostart`, the CLI MUST name in its agent the copy of `marfa` in `Library/Application Support/Marfa` as the program to start, and give it the path of the `marfa` it starts and that program's arguments.

**Reason:** a package manager installs each release at a new path, and macOS asks the owner again for each path it has no answer for.

**Tests:** `cli/one-program.test.ts › starts a native install by the copy of marfa in the home directory, and uninstall removes the copy`, `device/folders-autostart.test.ts › starts the watch through one copy of marfa that stays the same at every start and with the programs at another path, and removes it with the agent`.

### `cli/launchd-program-kept`

While the copy starts the program it is given, the CLI MUST NOT replace it.

**Reason:** macOS refuses access to a running program whose file is gone, and to every program it started.

**Tests:** `device/folders-autostart.test.ts › starts the watch through one copy of marfa that stays the same at every start and with the programs at another path, and removes it with the agent`.

### `cli/launchd-program-remade`

If the copy is missing or does not start the program it is given when the CLI starts a launchd agent, then the CLI MUST make the copy again and start by it that agent and every running agent that names it.

**Tests:** `device/folders-autostart.test.ts › makes the copy of marfa that starts the watch again when it is gone or broken, and starts the watch by it`.

### `cli/launchd-program-asked`

If the copy that the CLI made does not start the program it is given, then the CLI MUST exit 3 without loading the agent or replacing a copy already there, and name the copy and the reason.

**Reason:** a home folder can be on a volume that runs no programs, and launchd would accept the agent and never start it.

**Tests:** `device/folders-autostart.test.ts › refuses to turn the watch on where the copy of marfa cannot run, and says why`.

### `cli/launchd-watch-leaves-old-copy`

If the watch of `folders autostart` still runs from a copy that was replaced when a person runs `marfa folders autostart on`, then the CLI MUST start the watch again by the copy in its place.

**Reason:** macOS refuses access to a running program whose file is gone, and an earlier `on` can have replaced the copy and then failed to stop the watch.

**Tests:** `device/folders-autostart.test.ts › starts the watch again when it still runs from a copy of marfa that was replaced`.

### `cli/launchd-program-removed`

When `marfa server uninstall` or `folders autostart off` leaves no launchd agent that names the copy, the CLI MUST remove it.

**Tests:** `cli/one-program.test.ts › starts a native install by the copy of marfa in the home directory, and uninstall removes the copy`, `device/folders-autostart.test.ts › starts the watch through one copy of marfa that stays the same at every start and with the programs at another path, and removes it with the agent`.

### `cli/launchd-program-ends`

When the program that the copy started ends, the CLI MUST make the copy exit with that program's status, or with 128 added to the signal's number where a signal ended it.

**Reason:** launchd starts an agent again only after a failure, and sees only the copy.

**Tests:** `cli/one-program.test.ts › ends as the program it started ends, and passes a stop on to it`.

### `cli/launchd-program-stops`

When the copy is sent `SIGTERM`, `SIGINT` or `SIGHUP`, the CLI MUST pass that signal on to the program that the copy started.

**Reason:** launchd stops only the program it started.

**Tests:** `cli/one-program.test.ts › ends as the program it started ends, and passes a stop on to it`.

### `cli/launchd-program-kills`

If the program that the copy started has not ended 20 seconds after the copy passed a signal on to it, then the CLI MUST kill that program.

**Reason:** launchd kills the copy 25 seconds after it asks it to stop, and a program left behind would hold its database and its port against the next start.

**Tests:** `cli/one-program.test.ts › kills a program that outlives the grace of a stop`.

## The folder a service names

The service of a native install has the install's name, `marfa` unless `--name` gave another, and names the install's folder. A service names a folder when the two paths lead to the same place once their links are followed, whether or not anything is there.

### `cli/server-uninstall-left-behind`

When `marfa server uninstall` runs for a folder that holds no install, and the CLI made the service of the name given with `--name`, or of `marfa` without it, and that service names the folder, the CLI MUST remove that service.

**Reason:** a person who deletes a server's folder by hand leaves its service, which the service manager keeps starting and which holds the name against a new install.

**Tests:** `cli/server-service-folder.test.ts › removes the service of a folder that is gone by the command the install gives, and nothing else`, `› removes the service of the name given with --name`.

### `cli/server-uninstall-left-behind-only`

When `marfa server uninstall` runs for a folder that holds no install, the CLI MUST NOT delete a file in that folder other than the service's own.

**Tests:** `cli/server-service-folder.test.ts › removes the service of a folder that is gone by the command the install gives, and nothing else`.

### `cli/server-uninstall-left-behind-json`

When `marfa server uninstall --json` removes the service of a folder that holds no install, the CLI MUST give the service in `service_removed`, the folder it named in `dir` and `false` in `data_deleted`.

**Tests:** `cli/server-service-folder.test.ts › removes the service of a folder that is gone by the command the install gives, and nothing else`.

### `cli/server-uninstall-left-behind-asks`

When `marfa server uninstall` without `--yes` is about to remove the service of a folder that holds no install, and standard input is a terminal, the CLI MUST ask first, saying that the server needs its service if the folder is on a disk that isn't connected.

**Tests:** `cli/server-service-folder.test.ts › asks on a terminal before it removes the service of a folder that is gone`.

### `cli/server-uninstall-not-its-own`

If `marfa server uninstall` runs for a folder that holds no install, and the service of the name names another folder or is not one the CLI made, then the CLI MUST change nothing, exit 2 and give the folder that the service names, where it names one.

**Tests:** `cli/server-service-folder.test.ts › removes no service that it did not make`, `› changes nothing when the service of the name belongs to another folder`.

### `cli/server-install-left-behind`

If `marfa server install` finds that the service of its name is one the CLI made for a folder that holds no install, then the CLI MUST change nothing, exit 2, give the `marfa server uninstall` command that removes that service, and say to connect the disk first if the folder is on one.

**Tests:** `cli/server-service-folder.test.ts › removes the service of a folder that is gone by the command the install gives, and nothing else`.

### `cli/server-service-another-folder`

If `marfa server install`, `start`, `stop`, `restart`, `upgrade` or `uninstall` without `--delete-data` runs for a native install, and the service of its name names another folder, then the CLI MUST change nothing, exit 2 and give that folder.

**Reason:** a folder keeps its install's name after `marfa server uninstall`, so a later install in another folder can hold the same name, and a command for the first folder would stop or replace the second one's server.

**Tests:** `cli/server-service-folder.test.ts › changes nothing when the service of the name belongs to another folder`.

### `cli/server-uninstall-kept-data-already`

If `marfa server uninstall` without `--delete-data` runs for a native install, and the service of its name names another folder, then the CLI MUST say that the install is already uninstalled and where its data is.

**Tests:** `cli/server-service-folder.test.ts › deletes only the kept data of a folder whose name another install holds`.

### `cli/server-uninstall-kept-data`

When `marfa server uninstall --delete-data` runs for a native install whose name's service names another folder, the CLI MUST delete that install's data.

**Reason:** data that a person kept stays theirs to delete, whatever holds its name since.

**Tests:** `cli/server-service-folder.test.ts › deletes only the kept data of a folder whose name another install holds`.

### `cli/server-uninstall-kept-data-only`

When `marfa server uninstall --delete-data` runs for a native install whose name's service names another folder, the CLI MUST NOT change that service, that folder or the programs kept under the name.

**Tests:** `cli/server-service-folder.test.ts › deletes only the kept data of a folder whose name another install holds`.

### `cli/server-docker-another-folder`

Where the machine is a Mac, if `marfa server install` or `uninstall` runs for a Docker install, and the launchd agent of its name names another folder, then the CLI MUST change nothing, exit 2 and give that folder.

**Reason:** on a Mac, a Docker install that starts at login has a launchd agent of its name, as a native install does.

**Tests:** `cli/server-service-folder.test.ts › refuses a Docker install or uninstall under a name another folder's agent holds`.

## Stopping a native server

The service of a native install runs `marfa server run`, which runs the server and passes a stop on to it. On macOS, launchd runs `marfa server run` by the copy of `marfa` that "The program launchd starts" describes.

### `cli/server-run-ends-server`

If the server has not ended 15 seconds after `marfa server run` passed a stop on to it, then the CLI MUST kill it.

**Reason:** the service manager sees only `marfa server run`, and a server it left behind would hold the database and the port against the next start.

**Tests:** `cli/server-stop.test.ts › ends a server that outlives the grace of a stop`.

### `cli/server-run-waits-for-last`

If another `marfa server run` holds a native install's update lock when `marfa server run` starts, then the CLI MUST wait up to 30 seconds for that lock before it starts the server.

**Reason:** a service manager can start `marfa server run` again while the last one still ends, such as when the copy that launchd started was killed. The lock is what lets the server update itself.

**Tests:** `cli/server-stop.test.ts › starts no server beside another run of the install, and waits for one that is ending`.

### `cli/server-run-not-beside-another`

If another `marfa server run` still holds a native install's update lock after those 30 seconds, then the CLI MUST exit without starting a server, with a status that its service manager starts it again on.

**Reason:** the server would run without the update lock, and could not update itself until its next start.

**Tests:** `cli/server-stop.test.ts › starts no server beside another run of the install, and waits for one that is ending`.

### `cli/server-stop-waits`

Where a launchd agent runs a native install, when a person runs `marfa server stop`, the CLI MUST NOT exit 0 while the install's server runs.

**Tests:** `cli/server-stop.test.ts › asks a server the service left running to end, and returns 0 once it has`, `› names a server that does not end, and starts no other beside it`.

### `cli/server-stop-asks-left-running`

Where a launchd agent runs a native install, if the install's server still runs once its agent has stopped, then the CLI MUST send that server `SIGTERM`.

**Reason:** launchd sends its last signal while it stops the agent, and a server that outlived its `marfa server run` may have had none.

**Tests:** `cli/server-stop.test.ts › asks a server the service left running to end, and returns 0 once it has`.

### `cli/server-stop-names-running`

Where a launchd agent runs a native install, if the install's server still runs 15 seconds after its agent stopped, then the CLI MUST exit 3 and give the server's process ID.

**Reason:** launchd no longer knows that process, so only its ID lets a person end it.

**Tests:** `cli/server-stop.test.ts › names a server that does not end, and starts no other beside it`.

### `cli/server-restart-waits`

Where a launchd agent runs a native install, when the CLI restarts its server, as `marfa server upgrade` does, the CLI MUST NOT load the agent again while the install's last server runs.

**Reason:** the lock on the database refuses a second server, so the new one would fail until the last one had ended.

**Tests:** `cli/server-stop.test.ts › names a server that does not end, and starts no other beside it`.

## Waiting for a server that upgrades its database

`marfa server install`, `start`, `restart` and `upgrade` wait for the server they start to answer, for the time `--wait-seconds` gives. A server that upgrades its database answers nothing until the upgrade has ended, and logs how far it is (`instance/upgrade-progress-logged`).

### `cli/server-wait-upgrade`

While the log of the server that `marfa server install`, `start`, `restart` or `upgrade` started shows its database upgrade further on than any line before it, the CLI MUST go on waiting for that server past the time `--wait-seconds` gives.

**Reason:** the copy of a large database takes longer than any fixed wait, and a person told that the upgrade failed may stop it in the middle.

**Tests:** `cli/upgrade-waits.test.ts › waits past --wait-seconds while the log shows the copy further on, and ends 0 once the server answers`.

### `cli/server-wait-ends`

If the log of a server that has not answered shows its database upgrade no further on for the time `--wait-seconds` gives, then the CLI MUST stop waiting and exit 3.

**Reason:** a server that hangs, or that dies and starts its copy over again and again, never answers.

**Tests:** `cli/upgrade-waits.test.ts › stops waiting once the log shows the copy no further on, says that the server still runs, and puts nothing back`, `› stops waiting for a server that begins its copy again and again, and says how often it did`.

### `cli/server-wait-says-running`

If the CLI stops waiting for a server that still runs, then the CLI MUST say that the server is still running and name `marfa server status`.

**Tests:** `cli/upgrade-waits.test.ts › stops waiting once the log shows the copy no further on, says that the server still runs, and puts nothing back`.

### `cli/server-wait-says-again`

If the time that the CLI waits for a server runs out, and the server's log shows that it began its database upgrade again meanwhile, then the CLI MUST say how often it did and where that server's log is.

**Reason:** a server that something ends each time, such as a lack of memory, never finishes its upgrade, so its owner must look for why and not only wait.

**Tests:** `cli/upgrade-waits.test.ts › stops waiting for a server that begins its copy again and again, and says how often it did`.

### `cli/server-wait-puts-nothing-back`

If the CLI stops waiting for a server that still upgrades its database, then the CLI MUST leave the programs that install's service runs as they are.

**Reason:** an earlier release cannot open a database that the upgrade has moved on.

**Tests:** `cli/upgrade-waits.test.ts › stops waiting once the log shows the copy no further on, says that the server still runs, and puts nothing back`.

### `cli/server-upgrade-joined`

While the server of an install upgrades its database, when `marfa server start`, or `marfa server upgrade` to that server's release, runs for the install, the CLI MUST wait for that server without starting it again.

**Reason:** a start again throws away the copy that is under way.

**Tests:** `cli/upgrade-waits.test.ts › joins the wait for the upgrade that is under way, in upgrade and in start, and starts nothing again`.

### `cli/server-upgrade-other-release`

If `marfa server upgrade` is asked to move an install to another release than the one whose server upgrades the install's database, then the CLI MUST change nothing, exit 3, and name the release that upgrades the database and the `marfa server stop` that gives its upgrade up.

**Tests:** `cli/upgrade-waits.test.ts › refuses an upgrade to another release than the one that upgrades the database, names that one, and changes nothing`.

### `cli/server-status-upgrading`

While the server of an install upgrades its database, when `marfa server status --json` runs for the install, the CLI MUST give in `upgrade` the `release` of that server, the `step` it is at (`copy`, `migrate` or `vacuum`), and the `elapsed_ms`, `bytes` and `written_bytes` its log last gave.

**Tests:** `cli/upgrade-waits.test.ts › says in marfa server status how far the upgrade is, and advises no upgrade until the server answers`.

### `cli/server-upgrading-no-advice`

While the server of an install upgrades its database, the CLI MUST NOT advise `marfa server upgrade` in the output of `marfa server status` or `marfa server start`.

**Tests:** `cli/upgrade-waits.test.ts › says in marfa server status how far the upgrade is, and advises no upgrade until the server answers`, `› joins the wait for the upgrade that is under way, in upgrade and in start, and starts nothing again`.

## Upgrading a native server

A native install's `marfa server run` keeps the programs it started as `.marfa.ran.<name>`, `.marfa-server.ran.<name>` and, when the connector is there, `.cloudflared.ran.<name>` beside them, where `<name>` is the install's name, once the server has named its release beside the database. While the server starts, it keeps them aside as `.<program>.ran.<name>.<pid>`. These are the programs that last ran on the install, and each install that runs the same programs keeps its own. `marfa server uninstall` removes the programs its install kept, with or without `--delete-data`, and no other install's.

### `cli/server-keeps-ran`

When the server that a native install's `marfa server run` started names its release beside the database, Homebrew did not install the programs it started, and the CLI can write to the folder they are in, the CLI MUST keep those programs as the programs that last ran on that install.

**Reason:** a later release that refuses the database can then be replaced by programs known to open it. The set is kept per install name, so two installs of one name on the same programs share it, and a put-back then happens only when the set is the release the database names.

**Tests:** `cli/upgrade-put-back.test.ts › keeps the programs that ran once the server has named its release`.

### `cli/server-refused-start-restores`

If the server that a native install's `marfa server run` started refuses the database, the programs that last ran on that install report the release the database names, that release is not the CLI's own, the server has no update of its own programs under way, no other native install whose service runs the same programs last ran another release or a release that cannot be told, and that release's `marfa-server` opens the database, then the CLI MUST put those programs back in place of the ones it started.

**Reason:** the service would otherwise stay down until a person put the earlier release back by hand.

**Tests:** `cli/upgrade-put-back.test.ts › puts back the programs that last ran and exits so that the service starts them`.

### `cli/server-restored-exits-to-restart`

When `marfa server run` has put back the programs that last ran on a native install after a refusal, the CLI MUST exit with a status that its service manager starts it again on.

**Reason:** the service then starts the release that last ran without a person restarting it.

**Tests:** `cli/upgrade-put-back.test.ts › puts back the programs that last ran and exits so that the service starts them`.

### `cli/upgrade-refused-puts-back`

If `marfa server upgrade` finds that the release installed beside it will not open a native install's database, the programs that install's service runs are already that release's, the programs that last ran on that install report the release that last ran there, the server has no update of its own programs under way, and no other native install whose service runs the same programs last ran another release or a release that cannot be told, then the CLI MUST put the programs that last ran back in place of the ones the service runs.

**Reason:** the service would otherwise start the refusing release at its next start, such as when the machine restarts, and the server would stay down.

**Tests:** `cli/upgrade-put-back.test.ts › puts back the programs that last ran while the earlier release goes on serving, and the next start runs them`.

### `cli/upgrade-put-back-no-restart`

When `marfa server upgrade` puts back the programs that last ran on a native install after the release installed beside it would not open the database, the CLI MUST NOT restart the service.

**Reason:** the server that runs goes on serving the database it opened, and the programs put back are what the service starts next.

**Tests:** `cli/upgrade-put-back.test.ts › puts back the programs that last ran while the earlier release goes on serving, and the next start runs them`.

### `cli/upgrade-kept-other-release`

If `marfa server upgrade` finds that the release installed beside it will not open a native install's database, and the programs that last ran on that install report another release than the one the database names, then the CLI MUST leave the programs as they are.

**Reason:** programs of another release could not open the database either, or could move it on to a schema the release that last ran cannot read.

**Tests:** `cli/upgrade-put-back.test.ts › leaves kept programs of another release where they are, and says how to put the earlier release back`.

### `cli/upgrade-kept-shared`

If `marfa server upgrade` finds that the release installed beside it will not open a native install's database, and another native install whose service runs the same programs last ran another release than the one that last ran on that install, or a release that cannot be told, then the CLI MUST leave the programs that last ran as they are.

**Reason:** putting them back would move the other install onto a different release, which can refuse its database or move it on.

**Tests:** `cli/upgrade-put-back.test.ts › leaves the kept programs where they are while another install on the same programs ran another release`.

### `cli/upgrade-kept-own-update`

If `marfa server upgrade` finds that the release installed beside it will not open a native install's database, and the server has an update of its own programs under way, then the CLI MUST leave the programs that last ran as they are.

**Reason:** the server finishes or puts back its own update itself, and a put-back from the command line would cross it.

**Tests:** `cli/upgrade-put-back.test.ts › leaves the kept programs where they are while the server's own update is under way`.

### `cli/upgrade-kept-left-says-why`

If `marfa server upgrade` leaves the programs that last ran on a native install as they are after the release installed beside it would not open the database, then the CLI MUST say why it left them.

**Tests:** `cli/upgrade-put-back.test.ts › leaves kept programs of another release where they are, and says how to put the earlier release back`, `› leaves the kept programs where they are while another install on the same programs ran another release`, `› leaves the kept programs where they are while the server's own update is under way`.

### `cli/upgrade-left-install-command`

If `marfa server upgrade` leaves the programs that last ran on a native install as they are after the release installed beside it would not open the database, and the release that last ran on that install can be told, then the CLI MUST give the command that installs that release.

**Tests:** `cli/upgrade-put-back.test.ts › leaves kept programs of another release where they are, and says how to put the earlier release back`, `› leaves the kept programs where they are while another install on the same programs ran another release`, `› leaves the kept programs where they are while the server's own update is under way`.

## Export and restore

### `cli/cli-restore-refused`

When `POST /restore` refuses an archive that `marfa restore` sends, whether before the body or while it arrives, the CLI MUST report that refusal's status and code.

**Reason:** a person restoring a large archive learns why it was refused, not that a connection broke.

**Tests:** `cli/archive-blobs.test.ts › reports the refusal of a large archive the server refuses before or while it arrives`.

### `cli/cli-restore-not-restored`

When `POST /restore` answers `marfa restore` with `not_restored`, the CLI MUST print the `message` of each entry on its own line on standard error.

**Reason:** the person running the command learns there and then each thing that is not restored, and what to do about it.

**Tests:** `cli/restore-says.test.ts › prints one line on standard error for each kind a restore left out, and what it did with the settings`.

### `cli/cli-restore-previous-instance`

When `POST /restore` answers `marfa restore` with `previous_instance`, the CLI MUST print its `message` on standard error.

**Reason:** the person running the command learns where the old instance's backups stay, and that they may be deleted only once that instance no longer runs and nothing else restores from them.

**Tests:** `cli/restore-says.test.ts › prints one line on standard error for each kind a restore left out, and what it did with the settings`.

### `cli/cli-export-default`

When `marfa export` is given no `--state`, the CLI MUST export the whole archive, the bin included.

**Reason:** a person who exports to keep their data and does not read the help gets every item, the bin included, the tables, the settings and the files, not the items alone. The server's own default leaves the bin out, and the CLI asks for it.

**Tests:** `cli/instance-archive.test.ts › exports the whole archive, the bin included, unless a state is named`.

### `cli/cli-export-archive-alone`

If `marfa export` is given `--format`, then the CLI MUST refuse it as a usage error and exit 2.

**Reason:** `marfa export` moves a whole instance and writes the archive alone. One table's rows or one type's items come out through `marfa rows export` and `marfa items export`, which name their formats.

**Tests:** `cli/instance-archive.test.ts › exports the whole archive, the bin included, unless a state is named`.

### `cli/cli-export-lacking`

When `marfa export` has received an archive whose `files.ndjson.gz` names files as `not_carried` or `lost`, the CLI MUST exit 1 with `blobs_missing`, naming up to ten of the blobs and counting the rest.

**Reason:** the exit says the archive is not a whole backup.

**Tests:** `cli/archive-blobs.test.ts › keeps an archive that lacks a blob beside the path, exits 1 with blobs_missing, and leaves the earlier archive as it was`, `› keeps the archive where it is, and still names the blobs, when the incomplete name cannot be taken`.

### `cli/cli-export-lacking-kept`

When `marfa export --output <path>` has received an archive whose `files.ndjson.gz` names files as `not_carried` or `lost`, if `<path>.incomplete` can be replaced, then the CLI MUST keep the whole archive at `<path>.incomplete`, replacing only an earlier file of that name.

**Reason:** the archive holds everything else, and may hold the only copy of a file the server has since lost, so it is kept where the person can get it back and is named as incomplete.

**Tests:** `cli/archive-blobs.test.ts › keeps an archive that lacks a blob beside the path, exits 1 with blobs_missing, and leaves the earlier archive as it was`, `› keeps an archive that lacks a blob beside a path where nothing was, and says so`.

### `cli/cli-export-lacking-refused`

When `marfa export --output <path>` has received an archive whose `files.ndjson.gz` names files as `not_carried` or `lost`, if `<path>.incomplete` cannot be replaced, then the CLI MUST keep the whole archive in a hidden partial file beside `<path>`.

**Reason:** the bytes are kept where the person can get them back, and the exit, the `blobs_missing` code and the hashes of `cli/cli-export-lacking` still reach the person.

**Tests:** `cli/archive-blobs.test.ts › keeps the archive where it is, and still names the blobs, when the incomplete name cannot be taken`.

### `cli/cli-export-refused-named`

When `marfa export --output <path>` has kept an archive that lacks blobs in a hidden partial file because `<path>.incomplete` cannot be replaced, the CLI MUST name that file and the reason in its message.

**Reason:** the person learns from the message alone where the archive is and why it is not at the incomplete name.

**Tests:** `cli/archive-blobs.test.ts › keeps the archive where it is, and still names the blobs, when the incomplete name cannot be taken`.

### `cli/cli-export-lacking-path`

When `marfa export --output <path>` has received an archive whose `files.ndjson.gz` names files as `not_carried` or `lost`, the CLI MUST NOT write to `<path>`.

**Reason:** a file at the path is the last complete backup when the command is run on a schedule, and a script that reads the path must never get an archive that lacks files. An earlier file stays byte for byte, and where none was, none is made.

**Tests:** `cli/archive-blobs.test.ts › keeps an archive that lacks a blob beside the path, exits 1 with blobs_missing, and leaves the earlier archive as it was`, `› keeps an archive that lacks a blob beside a path where nothing was, and says so`.

### `cli/cli-export-lacking-named`

When `marfa export --output <path>` has kept an archive that lacks blobs at `<path>.incomplete`, the CLI MUST name `<path>` and `<path>.incomplete` in its message.

**Reason:** the person learns from the message alone where the incomplete archive is.

**Tests:** `cli/archive-blobs.test.ts › keeps an archive that lacks a blob beside the path, exits 1 with blobs_missing, and leaves the earlier archive as it was`, `› keeps an archive that lacks a blob beside a path where nothing was, and says so`.

### `cli/cli-export-lacking-path-state`

When `marfa export --output <path>` has received an archive whose `files.ndjson.gz` names files as `not_carried` or `lost`, the CLI MUST say in its message whether `<path>` still holds an earlier file or was not written.

**Reason:** the person learns that the path was left alone, and whether a backup is still there.

**Tests:** `cli/archive-blobs.test.ts › keeps an archive that lacks a blob beside the path, exits 1 with blobs_missing, and leaves the earlier archive as it was`, `› keeps an archive that lacks a blob beside a path where nothing was, and says so`.

### `cli/cli-export-whole`

When `marfa export --output <path>` receives an archive that ends whole and has a readable manifest followed by a readable `files.ndjson.gz` that names no file as `not_carried` or `lost`, the CLI MUST replace `<path>` with it.

**Reason:** the earlier backup is replaced only by one that is at least as complete.

**Tests:** `cli/archive-blobs.test.ts › replaces the path with a whole archive and leaves no other file`.

### `cli/cli-export-whole-clean`

When `marfa export --output <path>` replaces `<path>`, the CLI MUST leave no partial file beside it.

**Reason:** a file left behind would be mistaken by a later run, or a person, for a backup. An older `<path>.incomplete` is not a partial file of this run, and is left as it was.

**Tests:** `cli/archive-blobs.test.ts › replaces the path with a whole archive and leaves no other file`.

### `cli/cli-export-archive-wait`

When `marfa export` has sent its request, the CLI MUST wait up to 30 minutes for the server to begin its answer.

**Reason:** the server checks the whole selection before it sends an archive (`archive/archive-restorable`), so its first byte comes after a time that grows with the instance: about 4 seconds for 250,000 items on a fast computer at rest, and many times that on a small server that is busy, which can pass the 90 seconds the CLI gives most commands for an answer to begin. A bound that is too short ends the export of the instances that most need a backup, and the server then drops the request.

**Tests:** `cli/archive-wait.test.ts › waits for an archive whose first byte comes after the usual answer budget, says it is working, and writes the path once the archive ends whole`.

### `cli/cli-export-archive-working`

While `marfa export` waits for the server to begin its answer, the CLI MUST say on standard error, from the fifth second and every 15 seconds after, that it is still preparing the archive.

**Reason:** an export that says nothing for minutes looks like a hung command, and a person or a scheduler would end it.

**Tests:** `cli/archive-wait.test.ts › waits for an archive whose first byte comes after the usual answer budget, says it is working, and writes the path once the archive ends whole`.

### `cli/cli-restore-lacking`

When `POST /restore` answers `marfa restore` with hashes in `blobs_missing`, the CLI MUST print the answer and exit 1 with `blobs_missing`, naming up to ten of the blobs and counting the rest.

**Tests:** `cli/archive-blobs.test.ts › prints the answer of a restore of it and exits 1 with blobs_missing`.

### `cli/cli-export-cut`

If the stream of `marfa export --output <path>` ends early, then the CLI MUST leave the path as it was before the command and exit 3.

**Reason:** a file cut short at the path would pass for a backup until a restore needed it.

**Tests:** `cli/archive-blobs.test.ts › leaves the path as it was when the export is cut short, and the next export names the struck blob`.

### `cli/cli-export-cut-clean`

If the stream of `marfa export --output <path>` ends early, then the CLI MUST leave no partial file beside the path.

**Reason:** a file cut short, kept anywhere the person looks for backups, would pass for one. Only a process killed outright leaves its partial file, which no code can prevent.

**Tests:** `cli/archive-blobs.test.ts › leaves the path as it was when the export is cut short, and the next export names the struck blob`.

## Marfa Cloud

`marfa cloud link`, `marfa cloud status` and `marfa cloud unlink` drive the owner's link to Marfa Cloud (`cloud.md`). Each needs `config.manage`.

### `cli/cloud-status-readable`

When a person runs `marfa cloud status`, the CLI MUST print the link's state, and for a link that is waiting, made or failed its code and page, its name and address, or its reason, and exit 0 whatever the state.

**Tests:** `cli/cloud.test.ts › reads the link in every state, prints it plainly naming the service as alpha, and under --json prints the server's answer unchanged`.

### `cli/cloud-status-connector-failed`

When a person runs `marfa cloud status` without `--json` while the link is linked and its connector is `failed`, the CLI MUST print the connector's `reason` in words, with what the owner can do about it.

**Tests:** `cli/cloud.test.ts › says why the connector cannot run, and what to do while another program holds the tunnel socket`.

### `cli/cloud-status-socket-unavailable`

When a person runs `marfa cloud status` without `--json` while the server cannot open the link's private tunnel socket, the CLI MUST explain how to check the socket and its directory permissions.

**Reason:** while the link is linking the connector does not run, so only `linking.socket_unavailable` reports the problem.

**Tests:** `cli/cloud.test.ts › says why the connector cannot run, and what to do while another program holds the tunnel socket`.

### `cli/cloud-status-json`

When a person runs `marfa cloud status --json`, the CLI MUST print the answer of `GET /cloud/link` unchanged.

**Reason:** a script reads the link from the server's own shape, not from the CLI's wording.

**Tests:** `cli/cloud.test.ts › reads the link in every state, prints it plainly naming the service as alpha, and under --json prints the server's answer unchanged`.

### `cli/cloud-link-start`

When a person runs `marfa cloud link` and no link is waiting or made, the CLI MUST start one with `sign_in_address` set to `move`, or to `keep` when `--keep-sign-in-address` is given.

**Tests:** `cli/cloud.test.ts › starts a link to move the sign-in address, prints the code and the page, opens nothing, waits through the server's reads until it is approved, and leaves the move waiting with the command that makes it`, `› keeps the sign-in address with --keep-sign-in-address, says plainly what to approve and check, and ends once the link is made`.

### `cli/cloud-link-code-printed`

When a link has started, the CLI MUST print the link's user code and approval URL, and tell the person to approve only if the code on the approval page matches, before it waits.

**Reason:** a person who approves a page whose code differs could link another instance.

**Tests:** `cli/cloud.test.ts › keeps the sign-in address with --keep-sign-in-address, says plainly what to approve and check, and ends once the link is made`.

### `cli/cloud-link-browser-local`

Where the CLI reaches the server through its local socket, when it has started a link, the CLI MUST open the approval URL in a browser.

**Tests:** `cli/cloud.test.ts › opens the approval page and moves the sign-in address when it reaches the server through the private socket, as the confirmation allowed`.

### `cli/cloud-link-browser-never-else`

If the CLI does not reach the server through its local socket, then the CLI MUST NOT open the approval URL in a browser.

**Reason:** an address the server sends is not known to be this instance's own, and a browser opened on it could lead an owner to approve another instance.

**Tests:** `cli/cloud.test.ts › starts a link to move the sign-in address, prints the code and the page, opens nothing, waits through the server's reads until it is approved, and leaves the move waiting with the command that makes it`.

### `cli/cloud-link-waits`

While the link is waiting for approval, the CLI MUST keep reading the link until the server says it is made, failed or gone.

**Reason:** the server decides when a link has expired, so the CLI ends on no time limit of its own.

**Tests:** `cli/cloud.test.ts › starts a link to move the sign-in address, prints the code and the page, opens nothing, waits through the server's reads until it is approved, and leaves the move waiting with the command that makes it`.

### `cli/cloud-link-made`

When the link is made, the CLI MUST print its name and where the sign-in address stands, and exit 0.

**Tests:** `cli/cloud.test.ts › keeps the sign-in address with --keep-sign-in-address, says plainly what to approve and check, and ends once the link is made`, `› opens the approval page and moves the sign-in address when it reaches the server through the private socket, as the confirmation allowed`.

### `cli/cloud-link-move-waits`

When the link is made and the move of the sign-in address waits, the CLI MUST print the command the server names to make the move.

**Tests:** `cli/cloud.test.ts › starts a link to move the sign-in address, prints the code and the page, opens nothing, waits through the server's reads until it is approved, and leaves the move waiting with the command that makes it`.

### `cli/cloud-link-json-records`

When a person runs `marfa cloud link --json`, the CLI MUST print the link as it stands once it is waiting, and then the link as the wait ended, each as one line of JSON.

**Reason:** a script reads the code as soon as it exists, and the outcome once it is decided.

**Tests:** `cli/cloud.test.ts › starts a link to move the sign-in address, prints the code and the page, opens nothing, waits through the server's reads until it is approved, and leaves the move waiting with the command that makes it`.

### `cli/cloud-link-json-code-on-stderr`

When a person runs `marfa cloud link --json`, the CLI MUST print the link's user code, its approval URL and the instruction to approve only if the code on the approval page matches on standard error, and keep standard output to the server's answers.

**Reason:** a person reading a terminal must still be told what to check, and a script reads standard output as JSON alone.

**Tests:** `cli/cloud.test.ts › under --json prints the code, the page and what to check on standard error, and leaves standard output the server's answer`.

### `cli/cloud-link-alpha-notice`

When a person runs `marfa cloud link`, the CLI MUST print, before it starts the link, that Marfa Cloud is in alpha, may change, may sometimes be unavailable, and that the person's data stays on this machine, on standard error under `--json`.

**Reason:** Marfa Cloud is an alpha service, and a person is told so before they link to it.

**Tests:** `cli/cloud.test.ts › keeps the sign-in address with --keep-sign-in-address, says plainly what to approve and check, and ends once the link is made`, `› under --json prints the code, the page and what to check on standard error, and leaves standard output the server's answer`.

### `cli/cloud-status-alpha-name`

When a person runs `marfa cloud status` without `--json`, the CLI MUST name the service as "Marfa Cloud (alpha)".

**Tests:** `cli/cloud.test.ts › reads the link in every state, prints it plainly naming the service as alpha, and under --json prints the server's answer unchanged`.

### `cli/cloud-link-failed`

If the link fails or ends before it is made, then the CLI MUST exit 1 with the code `cloud_link_failed`, naming the reason.

**Tests:** `cli/cloud.test.ts › exits 1 with cloud_link_failed naming why when the link is refused on the approval page or expires`.

### `cli/cloud-link-interrupt`

If Ctrl-C ends `marfa cloud link` while it waits, then the CLI MUST leave the link waiting, say how to wait on it again and how to cancel it, and exit 130.

**Tests:** `cli/cloud.test.ts › leaves a link pending when Ctrl-C ends it with 130, waits on the pending link when run again, starts no other, and refuses a link that is already made`.

### `cli/cloud-link-resume`

If a link is waiting for approval when a person runs `marfa cloud link`, then the CLI MUST wait on that link instead of starting another.

**Tests:** `cli/cloud.test.ts › leaves a link pending when Ctrl-C ends it with 130, waits on the pending link when run again, starts no other, and refuses a link that is already made`.

### `cli/cloud-link-already-made`

If the link is already made when a person runs `marfa cloud link`, then the CLI MUST exit 1 and start no link.

**Tests:** `cli/cloud.test.ts › leaves a link pending when Ctrl-C ends it with 130, waits on the pending link when run again, starts no other, and refuses a link that is already made`.

### `cli/cloud-link-confirm-flag`

When a person runs `marfa cloud link --confirm-address-change`, the CLI MUST send `confirm_sign_in_address_change` set to `true` with the start.

**Reason:** the server holds a move of the sign-in address until it is confirmed, and a person confirms it by naming the flag after reading what the move does.

**Tests:** `cli/cloud.test.ts › opens the approval page and moves the sign-in address when it reaches the server through the private socket, as the confirmation allowed`.

### `cli/cloud-link-unconfirmed`

If the server holds a start for confirmation and the CLI has no terminal, then the CLI MUST exit 1 without starting a link, naming the consequences the server lists and the flags that go on.

**Tests:** `cli/cloud.test.ts › refuses a move that needs confirming when it has no terminal, names the consequences and the flags, and starts nothing`.

### `cli/cloud-link-ask`

If the server holds a start for confirmation and the CLI has a terminal, then the CLI MUST print the consequences and ask before it sends the start again confirmed.

**Tests:** `cli/cloud.test.ts › asks at a terminal before moving the sign-in address, and starts nothing on a no`.

### `cli/cloud-link-ask-no`

If the person answers anything but yes to the question about moving the sign-in address, then the CLI MUST exit 1 without starting a link.

**Tests:** `cli/cloud.test.ts › asks at a terminal before moving the sign-in address, and starts nothing on a no`.

### `cli/cloud-unlink-told`

When a person runs `marfa cloud unlink`, the CLI MUST say whether the link was ended or cancelled, and when the answer says `service_told` is `false`, that Marfa Cloud could not be told.

**Tests:** `cli/cloud.test.ts › unlinks, says whether Marfa Cloud was told, cancels a link waiting for approval and answers when nothing is linked`.

### `cli/cloud-unlink-json`

When a person runs `marfa cloud unlink --json`, the CLI MUST print the answer of `DELETE /cloud/link` unchanged.

**Tests:** `cli/cloud.test.ts › unlinks, says whether Marfa Cloud was told, cancels a link waiting for approval and answers when nothing is linked`.

### `cli/cloud-unlink-none`

If nothing is linked when a person runs `marfa cloud unlink`, then the CLI MUST say so and exit 0.

**Tests:** `cli/cloud.test.ts › unlinks, says whether Marfa Cloud was told, cancels a link waiting for approval and answers when nothing is linked`.

### `cli/cloud-unlink-confirm`

When a person runs `marfa cloud unlink --confirm-address-change`, the CLI MUST send `confirm_sign_in_address_change` set to `true` with the request.

**Tests:** `cli/cloud.test.ts › puts back the sign-in address only on confirmation, asks at a terminal, and refuses a key`.

### `cli/cloud-unlink-unconfirmed`

If the server holds an unlink for confirmation and the CLI has no terminal, then the CLI MUST exit 1, change nothing, and name the flag that confirms.

**Tests:** `cli/cloud.test.ts › puts back the sign-in address only on confirmation, asks at a terminal, and refuses a key`.

### `cli/cloud-unlink-ask`

If the server holds an unlink for confirmation and the CLI has a terminal, then the CLI MUST print the consequences and ask before it sends the request again confirmed.

**Tests:** `cli/cloud.test.ts › puts back the sign-in address only on confirmation, asks at a terminal, and refuses a key`.

### `cli/cloud-unlink-ask-no`

If the person answers anything but yes to the question about putting the sign-in address back, then the CLI MUST exit 1 and change nothing.

**Tests:** `cli/cloud.test.ts › puts back the sign-in address only on confirmation, asks at a terminal, and refuses a key`.

## Importing and exporting rows and items

`marfa rows import`, `marfa rows export`, `marfa items import` and `marfa items export` move one table's rows or one type's items through a file. Each runs a transfer on the server, and what an import reads, matches and writes, and what an export writes, is in "Transfers". An import uploads the file, shows the transfer's preview and confirms it only on a yes. `marfa export` writes the archive of a whole instance and is in "Export and restore".

### `cli/transfer-formats`

When `marfa rows import` or `marfa items import` is given a file, the CLI MUST send as the import's `format` the format `--format` names, and where `--format` is left out the format the file's extension names.

**Tests:** `cli/transfer-files.test.ts › reads TSV, JSON and JSON Lines files by their extension, and a format that is named over a name that says none`, `› reads a workbook, asks for its sheet when it has several, and keeps a number and a text as they are`, `cli/items-transfer.test.ts › writes each format and reads each back as nothing to change`.

### `cli/transfer-options-sent`

When `marfa rows import` or `marfa items import` starts a transfer, the CLI MUST send `--sheet`, `--encoding`, `--map`, `--skip`, `--match-key`, `--match-id`, `--kind`, `--blanks clear`, `--date-format`, `--time-zone`, `--link` and `--as` as the import's `sheet`, `encoding`, `map`, `skip`, `match_key`, `match_id`, `kinds`, `blanks`, `date_formats`, `time_zone`, `links` and `name`.

**Reason:** the server reads the file and decides what each record does, so the command line's options are the import's own fields ("Transfers").

**Tests:** `cli/transfer-files.test.ts › reads a file in the encoding it is named in, ignores a byte order mark, and refuses a file that is not in the encoding it is read as`, `› refuses a column that matches no column of the table until it is mapped or skipped, and names it`, `› makes each column of the kind its values fit, or the kind --kind names, and keeps a leading zero`, `cli/rows-transfer.test.ts › refuses a date that reads two ways, then reads it under a date format`, `cli/items-transfer.test.ts › reads a date alone and a time with no offset in the zone --time-zone names, and refuses them when no zone is named`, `cli/items-links.test.ts › links each item to the one its cell names by title, by a field and by a source id, and a second run changes nothing`, `cli/items-transfer.test.ts › imports books under a key and a name twice, and the second time changes nothing`, `cli/transfer-files.test.ts › sends blanks clear for --blanks clear, and no blanks field for --blanks skip or for neither`.

### `cli/transfer-blanks-skip`

When `marfa rows import` or `marfa items import` starts a transfer with `--blanks skip`, or with no `--blanks`, the CLI MUST send the import with no `blanks` field.

**Reason:** the option's word `skip` is the API's `keep`, which is the default of `blanks`, so only `--blanks clear` is sent (`cli/transfer-options-sent`).

**Tests:** `cli/transfer-files.test.ts › sends blanks clear for --blanks clear, and no blanks field for --blanks skip or for neither`, `› leaves a value a blank cell would clear as it is, unless --blanks clear says to clear it`.

### `cli/transfer-format-unnamed`

If the file's extension names no format and `--format` is not given, then the CLI MUST refuse the command as a usage error with exit 2.

**Tests:** `cli/transfer-files.test.ts › reads TSV, JSON and JSON Lines files by their extension, and a format that is named over a name that says none`.

### `cli/transfer-format-unnamed-saves-nothing`

If the file's extension names no format and `--format` is not given, then the CLI MUST save nothing.

**Tests:** `cli/transfer-files.test.ts › reads TSV, JSON and JSON Lines files by their extension, and a format that is named over a name that says none`.

### `cli/transfer-sheet-named`

If an Excel file holds several sheets and `--sheet` is not given, then the CLI MUST exit 1.

**Reason:** the CLI does not choose which sheet a person meant.

**Tests:** `cli/transfer-files.test.ts › reads a workbook, asks for its sheet when it has several, and keeps a number and a text as they are`.

### `cli/transfer-sheet-not-workbook`

If `--sheet` is given for a file that is not an Excel file, then the CLI MUST refuse the command as a usage error with exit 2.

**Tests:** `cli/transfer-files.test.ts › refuses --sheet for a file that is not a workbook and --encoding for a workbook, as a usage error that saves nothing`.

### `cli/transfer-encoding-workbook`

If `--encoding` is given for an Excel file, then the CLI MUST refuse the command as a usage error with exit 2.

**Reason:** a workbook holds its text in a form of its own, so no encoding applies.

**Tests:** `cli/transfer-files.test.ts › refuses --sheet for a file that is not a workbook and --encoding for a workbook, as a usage error that saves nothing`.

### `cli/transfer-encoding-invalid`

If the file's text is not valid in the encoding it is read in, UTF-8 where `--encoding` is not given, then the CLI MUST exit 1.

**Reason:** a guessed encoding would store the wrong characters without saying so.

**Tests:** `cli/transfer-files.test.ts › reads a file in the encoding it is named in, ignores a byte order mark, and refuses a file that is not in the encoding it is read as`.

### `cli/transfer-header-refused`

If the file's header row leaves a column unnamed or names two columns alike, then the CLI MUST exit 1.

**Tests:** `cli/transfer-files.test.ts › refuses a header row that leaves a column unnamed or names one twice, and saves nothing`.

### `cli/transfer-record-limit`

If a file holds more than 100,000 records, then the CLI MUST exit 1.

**Tests:** `cli/transfer-files.test.ts › refuses a file of more than 100,000 records before it saves any`.

### `cli/transfer-size-limit`

If a file is larger than 64 MiB, then the CLI MUST exit 1.

**Reason:** the server ends a transfer of a larger file as `failed` (`transfers/size-limit`), so the CLI refuses the file before it sends it.

**Tests:** `cli/transfer-files.test.ts › refuses a file of more than 64 MiB, and saves nothing`.

### `cli/transfer-column-unmatched`

If a column of the file matches no column of the table or field of the type, then the CLI MUST exit 1.

**Tests:** `cli/transfer-files.test.ts › refuses a column that matches no column of the table until it is mapped or skipped, and names it`.

### `cli/transfer-keyless-refused`

If a table already holds rows and the import names no key and the file has no column of row ids, then the CLI MUST exit 1.

**Tests:** `cli/transfer-files.test.ts › refuses a file with no key for a table that already holds rows, rather than add every record again`.

### `cli/transfer-new-table-date-hint`

When `marfa rows import --new-table` proposes a text column whose every value reads as a date, the CLI MUST print the `--kind` and `--date-format` options that make it a date column.

**Reason:** the file may write dates two ways, so the CLI keeps the column as text until a person names the layout.

**Tests:** `cli/transfer-files.test.ts › says how to make a text column that reads as dates a date column, and makes one under --kind and --date-format`.

### `cli/transfer-key-and-ids`

If `--match-key` and `--match-id` are both given, then the CLI MUST exit 1.

**Tests:** `cli/rows-transfer.test.ts › refuses a key and a column of ids together, and a column of ids for a new table, and saves nothing`.

### `cli/transfer-ids-new-table`

If `--match-id` is given with `--new-table`, then the CLI MUST refuse the command as a usage error with exit 2.

**Tests:** `cli/rows-transfer.test.ts › refuses a key and a column of ids together, and a column of ids for a new table, and saves nothing`.

### `cli/transfer-ids-new-table-saves-nothing`

If `--match-id` is given with `--new-table`, then the CLI MUST save nothing.

**Reason:** a new table holds no rows to match.

**Tests:** `cli/rows-transfer.test.ts › refuses a key and a column of ids together, and a column of ids for a new table, and saves nothing`.

### `cli/transfer-items-name-refused`

If `--as` names something that cannot be a source name, then the CLI MUST exit 1.

**Tests:** `cli/items-transfer.test.ts › refuses a name that cannot be a source, and each record whose key repeats in the file`.

### `cli/transfer-preview-changes`

When the preview holds a changed record, the CLI MUST show each changed field with the value Marfa holds and the value the file holds.

**Tests:** `cli/rows-transfer.test.ts › previews an edit made in Marfa, saves it only with --yes, and shows each change as Marfa holds it and as the file says it`.

### `cli/transfer-preview-saves-nothing`

Where `--preview` is given, the CLI MUST save nothing.

**Tests:** `cli/rows-transfer.test.ts › previews an edit made in Marfa, saves it only with --yes, and shows each change as Marfa holds it and as the file says it`.

### `cli/transfer-preview-refused-exit`

Where `--preview` is given and the preview holds a refused record, the CLI MUST exit 1.

**Reason:** a save exits 1 for the same record, so a script that previews first gets the answer the save would give.

**Tests:** `cli/rows-transfer.test.ts › previews up to five new records with the values the file gives, and exits 1 for a preview that holds a refused record`.

### `cli/transfer-preview-samples`

When the preview holds a new record, the CLI MUST show the values the file gives for up to the first five new records.

**Reason:** a person sees how the file's columns read before agreeing to save.

**Tests:** `cli/rows-transfer.test.ts › previews up to five new records with the values the file gives, and exits 1 for a preview that holds a refused record`.

### `cli/transfer-yes-saves`

Where `--yes` is given, the CLI MUST save what the preview showed without asking.

**Tests:** `cli/rows-transfer.test.ts › previews an edit made in Marfa, saves it only with --yes, and shows each change as Marfa holds it and as the file says it`.

### `cli/transfer-no-terminal`

If an import whose preview holds a record to save has no terminal and no `--yes`, then the CLI MUST save nothing.

**Reason:** nobody is there to answer, so the safe answer is no.

**Tests:** `cli/rows-transfer.test.ts › saves nothing without a terminal or --yes, and says so`, `cli/items-transfer.test.ts › saves nothing without a terminal or --yes, and says so`.

### `cli/transfer-no-terminal-exit`

If an import whose preview holds a record to save has no terminal and no `--yes`, then the CLI MUST exit 2.

**Tests:** `cli/rows-transfer.test.ts › saves nothing without a terminal or --yes, and says so`, `cli/items-transfer.test.ts › saves nothing without a terminal or --yes, and says so`.

### `cli/transfer-no-terminal-message`

If an import whose preview holds a record to save has no terminal and no `--yes`, then the CLI MUST say that nothing was saved and that `--yes` saves.

**Tests:** `cli/rows-transfer.test.ts › saves nothing without a terminal or --yes, and says so`, `cli/items-transfer.test.ts › saves nothing without a terminal or --yes, and says so`.

### `cli/transfer-no-terminal-json`

If an import under `--json` is not saved for want of `--yes`, then the CLI MUST print the preview with `saved` false.

**Tests:** `cli/rows-transfer.test.ts › saves nothing without a terminal or --yes, and says so`.

### `cli/transfer-json-needs-yes`

If an import whose preview holds a record to save runs under `--json` without `--yes`, then the CLI MUST save nothing, even at a terminal.

**Reason:** a machine reading the output cannot answer a question, so `--json` never asks.

**Tests:** `cli/rows-transfer.test.ts › never asks under --json, even at a terminal, and saves nothing without --yes`.

### `cli/transfer-json-no-prompt`

If an import runs under `--json` without `--yes`, then the CLI MUST NOT ask whether to save.

**Tests:** `cli/rows-transfer.test.ts › never asks under --json, even at a terminal, and saves nothing without --yes`.

### `cli/transfer-json-needs-yes-exit`

If an import whose preview holds a record to save runs under `--json` without `--yes`, then the CLI MUST exit 2.

**Tests:** `cli/rows-transfer.test.ts › never asks under --json, even at a terminal, and saves nothing without --yes`.

### `cli/transfer-asks-terminal`

While an import has a terminal and neither `--json` nor `--yes`, the CLI MUST ask before it saves.

**Tests:** `cli/rows-transfer.test.ts › asks on a terminal, and saves only on a yes`.

### `cli/transfer-asks-yes-only`

While an import has a terminal and neither `--json` nor `--yes`, the CLI MUST save only when the answer is yes.

**Tests:** `cli/rows-transfer.test.ts › asks on a terminal, and saves only on a yes`.

### `cli/transfer-nothing-to-ask`

If the preview of an import holds no record to save and `--yes` is not given, then the CLI MUST exit 0 without asking.

**Reason:** a run that would change nothing needs no answer, so a script can rerun an import safely.

**Tests:** `cli/rows-transfer.test.ts › asks nothing of a terminal when the file holds nothing to save`.

### `cli/transfer-undo-rows`

When an import of rows saves, the CLI MUST list the id of each row batch it wrote.

**Reason:** a person undoes an import batch by batch, so each batch is named.

**Tests:** `cli/rows-transfer.test.ts › imports a made-up wine list into a new table, and says what it saved and how to undo it`.

### `cli/transfer-undo-rows-batch`

When `marfa rows undo` is given a row batch id that an import listed, the CLI MUST delete the rows that batch added.

**Reason:** an import is undone batch by batch.

**Tests:** `cli/rows-transfer.test.ts › imports a made-up wine list into a new table, and says what it saved and how to undo it`.

### `cli/transfer-undo-items`

When an import of items saves, the CLI MUST list the ids of the items it created, and for each item it changed the version before and the version after.

**Tests:** `cli/items-transfer.test.ts › keeps two files that both have an ID of 1 apart under different names, and finds an item again only under its own name`, `› imports books under a key and a name twice, and the second time changes nothing`.

### `cli/transfer-new-table-named`

When `marfa rows import --new-table` saves, the CLI MUST report the id of the item that holds the new table.

**Tests:** `cli/rows-transfer.test.ts › imports a made-up wine list into a new table, and says what it saved and how to undo it`.

### `cli/transfer-changed-exit`

If a row's value in a column the import writes differs from what the preview read, then the CLI MUST exit 1.

**Tests:** `cli/rows-transfer.test.ts › leaves a row edited after the preview as it is, and reports it as changed since the preview`.

### `cli/transfer-tags-exit`

If another writer changes an item's tags after the preview and the file's tags for the item differ from the tags the preview read, then the CLI MUST exit 1.

**Tests:** `cli/items-transfer.test.ts › keeps a tag added after the preview, and reports the item as changed since the preview when the file sets its tags`.

### `cli/transfer-time-stale-exit`

If another writer sets an item's own time after the preview and the file's `occurred_at` for the item is another instant than the preview read, then the CLI MUST exit 1.

**Tests:** `cli/items-transfer.test.ts › keeps an own time set after the preview, and reports the item as changed since the preview when the file sets another time`.

### `cli/transfer-key-taken-exit`

If another writer creates an item under the import's source with a key the preview found no item for, then the CLI MUST exit 1.

**Tests:** `cli/items-transfer.test.ts › leaves an item another writer made for a key after the preview as it is, and reports the file's record as changed since the preview`.

### `cli/transfer-stop`

If Ctrl-C ends an import after its transfer started, then the CLI MUST cancel the transfer with `POST /transfers/{id}/cancel`.

**Reason:** the server runs the import, so only a cancel stops its writes.

**Tests:** `cli/transfer-stops.test.ts › cancels the transfer at Ctrl-C while the file is read, says nothing was saved and exits 130`, `› cancels the transfer at Ctrl-C after the first write, reports what was saved, and a rerun completes it with no duplicates`.

### `cli/transfer-stop-report`

If Ctrl-C ends an import after its transfer started, then the CLI MUST print the report of what the canceled transfer saved, or say that nothing was saved where the file was still being read.

**Tests:** `cli/transfer-stops.test.ts › cancels the transfer at Ctrl-C while the file is read, says nothing was saved and exits 130`, `› cancels the transfer at Ctrl-C after the first write, reports what was saved, and a rerun completes it with no duplicates`.

### `cli/transfer-export-stop`

If Ctrl-C ends an export while the server reads it, then the CLI MUST cancel the transfer with `POST /transfers/{id}/cancel`.

**Tests:** `cli/transfer-stops.test.ts › cancels the export at Ctrl-C, leaves the file it was asked to write as it was and exits 130`.

### `cli/transfer-stop-exit`

If Ctrl-C ends an import or an export, then the CLI MUST exit 130.

**Tests:** `cli/transfer-stops.test.ts › cancels the transfer at Ctrl-C while the file is read, says nothing was saved and exits 130`, `› cancels the transfer at Ctrl-C after the first write, reports what was saved, and a rerun completes it with no duplicates`, `› cancels the export at Ctrl-C, leaves the file it was asked to write as it was and exits 130`.

### `cli/transfer-unread-report`

If an import ends with a report that holds no count or list of records, then the CLI MUST print the report's `stopped` and say to check what was imported before importing again.

**Reason:** the server could not read what the import saved, so some records may be saved and a second run could save them twice.

**Tests:** waiting on #4130.

### `cli/transfer-unread-no-claim`

If an import ends with a report that holds no count or list of records, then the CLI MUST NOT print a count, say nothing was saved or print a command that runs the import again.

**Reason:** a count of zero or a command to run again would claim what the server does not know.

**Tests:** waiting on #4130.

### `cli/transfer-finish-command`

If an import into an existing table or of items ends with a record not sent, refused by Marfa or unsettled, or with a link not written, and a second run would not add a saved record again, then the CLI MUST print the command that runs the import again, with the options that read the file.

**Reason:** a person who stopped an import, or whose connection dropped, finishes it by running the command, with no flag to recall.

**Tests:** `cli/transfer-stops.test.ts › prints the command that runs a stopped import again when it holds a key, as text and as the report's finish`, `cli/items-links.test.ts › reports a link Marfa refuses beside the saved record, exits 1 and prints the command that finishes it`.

### `cli/transfer-finish-new-table`

If an import into a new table ends with a record not sent after the table was made, and the import holds a key given by `--match-key`, then the CLI MUST print the command that runs the import against the table it made.

**Reason:** running the import with `--new-table` again would make a second table.

**Tests:** `cli/transfer-stops.test.ts › prints the command that runs a stopped import into a new table against the table it made, and a rerun finds the columns by header`.

### `cli/transfer-finish-new-table-maps`

If the CLI prints the command that runs an import against the table it made, and a header of the file is not found by name or by label among the table's columns, then the CLI MUST add a `--map` of that header to its column to the command.

**Tests:** `cli/transfer-stops.test.ts › names a header too long to be found by its label, so a rerun against the table it made completes the import`.

### `cli/transfer-finish-id-column`

If an import into a new table ends with a record not sent after the table was made, and the file's id column gave the rows their ids, then the CLI MUST NOT print a command that runs the import against the table it made.

**Reason:** a second run against the table finds the rows by their ids and refuses each one it did not send before, since an id that matches no row is not made into one.

**Tests:** `cli/transfer-stops.test.ts › says to start again, and prints no command, when a stopped new table takes its row ids from the file's id column`.

### `cli/transfer-finish-id-column-start-again`

If an import into a new table ends with a record not sent after the table was made, and the file's id column gave the rows their ids, then the CLI MUST say to undo what was saved, to move the table to the bin and to run the same command again.

**Tests:** `cli/transfer-stops.test.ts › says to start again, and prints no command, when a stopped new table takes its row ids from the file's id column`.

### `cli/transfer-finish-table-maybe`

If an import into a new table ends while no answer says whether the table was made, then the CLI MUST report the table's id as `table_maybe` and say to check it with `marfa items get`.

**Reason:** a make whose answer was lost may still have been saved, so saying that no table was made would be a claim the CLI cannot support.

**Tests:** `cli/transfer-stops.test.ts › names the table as maybe made and says to check it, and prints no command, when no answer says whether it was`.

### `cli/transfer-finish-table-maybe-no-command`

If an import into a new table ends while no answer says whether the table was made, then the CLI MUST NOT print a command that runs the import again.

**Reason:** running it again would make a second table if the first exists.

**Tests:** `cli/transfer-stops.test.ts › names the table as maybe made and says to check it, and prints no command, when no answer says whether it was`.

### `cli/transfer-finish-new-table-unmade`

If an import into a new table ends because Marfa refused to make the table, then the CLI MUST print the command that makes the table again, with `--new-table` and the options that read the file.

**Tests:** `cli/rows-transfer.test.ts › prints the command that makes the table again when Marfa refused to make it`.

### `cli/transfer-finish-keyless`

If an import of rows with no key ends with a record not sent, refused by Marfa or unsettled after it saved a row, then the CLI MUST say that a second run would add the saved rows again and that `--match-key` names the column that prevents it.

**Tests:** `cli/transfer-stops.test.ts › says that a stopped import with no key would add the saved rows again, and prints no command`.

### `cli/transfer-finish-keyless-no-command`

If an import of rows with no key ends with a record not sent, refused by Marfa or unsettled after it saved a row, then the CLI MUST NOT print a command that runs the import again.

**Reason:** the same command would add every saved row a second time.

**Tests:** `cli/transfer-stops.test.ts › says that a stopped import with no key would add the saved rows again, and prints no command`.

### `cli/transfer-finish-json`

Where `--json` is given, the CLI MUST carry what it says of finishing an import in the report's `finish` member, as `command` and `note`.

**Tests:** `cli/transfer-stops.test.ts › prints the command that runs a stopped import again when it holds a key, as text and as the report's finish`, `› says that a stopped import with no key would add the saved rows again, and prints no command`.

### `cli/transfer-export-formats`

When `marfa rows export` or `marfa items export` starts an export, the CLI MUST ask for the format `--format` names, and where `--format` is left out the format the extension of `--output` names, and CSV where neither names one.

**Tests:** `cli/rows-transfer.test.ts › writes each format and reads each back as nothing to change`, `cli/items-transfer.test.ts › writes each format and reads each back as nothing to change`.

### `cli/transfer-export-stdout`

Where `--output` is not given, the CLI MUST write the export to standard output and its summary to standard error.

**Tests:** `cli/rows-transfer.test.ts › writes to standard output when no file is named, and the report to standard error`, `cli/items-transfer.test.ts › exports the items of a type to standard output, and the same to a file`.

### `cli/transfer-export-options`

When `marfa items export` starts an export, the CLI MUST send `--type`, `--filter`, `--time-zone`, `--view` and `--guard-formulas` as the export's `type`, `filter`, `time_zone`, `view` and `guard_formulas`.

**Tests:** `cli/time-zone.test.ts › reads a relative date in the zone each command names`, `cli/items-transfer.test.ts › writes the items a view of one type lists in the view's order, and refuses a view of several types naming them`, `› writes the items a filter selects, and refuses a filter that reaches several types naming them`, `cli/rows-transfer.test.ts › counts the cells a spreadsheet may run as formulas, and guards them on request`.

### `cli/transfer-formula-count`

When an export holds cells a spreadsheet may run as formulas, the CLI MUST count them in its summary.

**Tests:** `cli/rows-transfer.test.ts › counts the cells a spreadsheet may run as formulas, and guards them on request`.

### `cli/transfer-guard-json-refused`

If `--guard-formulas` is given for an export that writes JSON or JSON Lines, then the CLI MUST exit 1.

**Reason:** JSON is written as it is, and a guard would change a value a program reads back.

**Tests:** `cli/rows-transfer.test.ts › refuses --guard-formulas for JSON and JSON Lines, and writes nothing`.

### `cli/transfer-guard-json-writes-nothing`

If `--guard-formulas` is given for an export that writes JSON or JSON Lines, then the CLI MUST write nothing.

**Tests:** `cli/rows-transfer.test.ts › refuses --guard-formulas for JSON and JSON Lines, and writes nothing`.

### `cli/transfer-export-atomic`

If an export's file stops arriving, or Ctrl-C ends the export, before the whole file is written, then the CLI MUST leave the file `--output` names as it was.

**Reason:** a half-written export that replaced a good one would look whole.

**Tests:** `cli/rows-transfer.test.ts › leaves the file it was asked to write as it was until the whole export has arrived, fetching it again when it stops partway`, `cli/transfer-stops.test.ts › cancels the export at Ctrl-C, leaves the file it was asked to write as it was and exits 130`.

### `cli/transfer-id-named`

When the server answers the start of an import or an export, the CLI MUST write one line to standard error, before it waits for anything else, that names the transfer's id and the command `marfa transfers show` with it.

**Reason:** a command that is killed, or whose connection drops, leaves a transfer in Marfa that only its id can find, and standard output holds only what a script reads, so the line never goes there.

**Tests:** `cli/transfer-failures.test.ts › names the transfer on standard error as soon as the start answers, and never on standard output`.

### `cli/transfer-start-key-held`

If the server answers the start of a transfer `409 idempotency_key_in_flight`, then the CLI MUST send the start again with the same `Idempotency-Key` until the retry budget of 120 seconds ends, and once more when it ends.

**Reason:** a first send that was cut off may still be making the transfer, and a send by the same key answers that transfer instead of making a second.

**Tests:** `cli/transfer-failures.test.ts › sends a start again by its key when its answer is cut and while the key is held, and makes one transfer`.

### `cli/transfer-start-unanswered`

If the answer to a send of a transfer's start was lost, and the start then ends in an error, then the CLI MUST say on standard error that a transfer may have started and name `marfa transfers list`.

**Reason:** a start whose answer never came may still have made a transfer that holds one of the instance's open slots. An answer is lost when the connection drops, the answer cannot be read, the server answers `408`, `502` or `504`, or the server answers `409 idempotency_key_in_flight`.

**Tests:** `cli/transfer-failures.test.ts › says a transfer may have started when its start never gets an answer`.

### `cli/transfer-start-refused-not-unanswered`

If the server refuses the start of a transfer with `429` or `503` and no answer to a send of that start was lost, then the CLI MUST NOT say that a transfer may have started.

**Reason:** a refusal shows nothing started, and a line that says one may have started sends the person looking for a transfer that does not exist.

**Tests:** `cli/transfer-failures.test.ts › says nothing of a transfer that may have started when the start is refused and no answer was lost`.

### `cli/transfer-queued-notice`

If a transfer the CLI follows still reads `queued` 2 seconds after its start, then the CLI MUST say once on standard error that the transfer waits for another transfer in Marfa.

**Reason:** an instance runs one transfer at a time, and a command that says nothing looks stuck.

**Tests:** `cli/transfer-failures.test.ts › says once that the transfer waits for another when it still reads queued after two seconds`.

### `cli/transfer-confirm-never-canceled`

If the CLI has sent the confirm of an import and Ctrl-C does not end the command, then the CLI MUST NOT cancel the transfer.

**Reason:** a confirm whose answer was lost may have started the write, and a cancel after some of it was saved leaves the file half imported.

**Tests:** `cli/transfer-failures.test.ts › names the transfer and its cancel when a confirm is refused, and cancels nothing itself`, `cli/transfer-failures.test.ts › does not send a confirm again when its answer is cut, and the import finishes`, `cli/transfer-failures.test.ts › names the transfer and cancels nothing when a confirm is sent and the transfer cannot be read again`.

### `cli/transfer-confirm-failure-named`

If the answer to a send of the confirm of an import was lost and the CLI then cannot read the transfer, then the CLI MUST name the transfer on standard error with the commands `marfa transfers show` and `marfa transfers cancel` for its id.

**Reason:** the transfer goes on in Marfa, and its id is the only way to read how it ends or to stop it.

**Tests:** `cli/transfer-failures.test.ts › names the transfer and cancels nothing when a confirm is sent and the transfer cannot be read again`.

### `cli/transfer-confirm-refused-named`

If the server refuses the confirm of an import and no answer to a send of that confirm was lost, then the CLI MUST say on standard error that the import was not confirmed, and name the command `marfa transfers cancel` with its id.

**Reason:** the transfer stays previewed and holds one of the instance's open slots until it is canceled or expires, and it does not go on writing.

**Tests:** `cli/transfer-failures.test.ts › names the transfer and its cancel when a confirm is refused, and cancels nothing itself`.

### `cli/transfer-cancel-failed-named`

If the CLI cancels a transfer it leaves and the cancel fails, then the CLI MUST name the transfer on standard error with the commands `marfa transfers show` and `marfa transfers cancel` for its id.

**Reason:** a preview left open holds one of the instance's open slots until it expires.

**Tests:** `cli/transfer-failures.test.ts › names the transfer and its cancel when the cancel of a preview it leaves fails`.

### `cli/transfer-output-first`

If the path `--output` names cannot be written, then the CLI MUST exit with an error before it sends the start of the export.

**Reason:** an export started for a file that cannot be written is kept in Marfa for nothing.

**Tests:** `cli/transfer-failures.test.ts › sends no start when the path cannot be written`.

### `cli/transfer-file-whole`

When the CLI fetches the file of an export, the CLI MUST write the file only once it holds exactly the export's `size_bytes`, fetching it again from the start while the connection drops, the server answers `408`, `429`, `502`, `503` or `504`, or the file ends short, until the retry budget ends.

**Reason:** a file that is cut short and kept would pass for the whole export.

**Tests:** `cli/transfer-failures.test.ts › fetches the file again from the start when it stops arriving, and writes it only whole`, `cli/transfer-failures.test.ts › writes nothing to standard output for a file of a finished export until the whole file has arrived`.

### `cli/transfer-file-failure-named`

If the CLI began to fetch the file of an export that completed and does not write it, because the connection or the retry budget ended the fetch, writing the file failed, or Ctrl-C stopped it, then the CLI MUST name the export on standard error with the command `marfa transfers file` and its id.

**Reason:** the export is kept in Marfa, so the file can be fetched again without running the export a second time.

**Tests:** `cli/transfer-failures.test.ts › names the export and the command that fetches its file again when the file keeps stopping short`.

### `cli/transfer-export-no-workbook-name`

If the file name `--output` gives asks for an Excel workbook, then the CLI MUST exit 1.

**Tests:** `cli/transfer-files.test.ts › refuses to write a workbook, whether the format or the file name asks for one, and writes nothing`.

### `cli/transfer-export-name-writes-nothing`

If the file name `--output` gives asks for an Excel workbook, then the CLI MUST write nothing.

**Tests:** `cli/transfer-files.test.ts › refuses to write a workbook, whether the format or the file name asks for one, and writes nothing`.

### `cli/transfer-export-no-workbook-flag`

If `--format xlsx` is given to an export, then the CLI MUST refuse the command as a usage error with exit 2.

**Tests:** `cli/transfer-files.test.ts › refuses to write a workbook, whether the format or the file name asks for one, and writes nothing`.

### `cli/transfer-export-types-refused`

If the items a view or a filter selects are of more than one type, then the CLI MUST exit 1.

**Reason:** a file holds one type's fields, so a mixed selection has no single set of columns.

**Tests:** `cli/items-transfer.test.ts › writes the items a view of one type lists in the view's order, and refuses a view of several types naming them`, `› writes the items a filter selects, and refuses a filter that reaches several types naming them`.

### `cli/transfer-link-refused-exit`

If Marfa refuses a link of a record whose item the import saved, then the CLI MUST exit 1.

**Tests:** `cli/items-links.test.ts › reports a link Marfa refuses beside the saved record, exits 1 and prints the command that finishes it`.

## Transfers on the server

`marfa transfers start`, `show`, `list`, `confirm`, `cancel` and `file` are the command line's reach to the server's transfers, whose contract is in "Transfers". `start` takes an import or an export as the request body.

### `cli/transfers-start-confirm-report`

When a caller runs `marfa transfers start` with a request body, then `show`, `confirm` and `show` again with the transfer's id, the CLI MUST send `POST /transfers`, `GET /transfers/{id}`, `POST /transfers/{id}/confirm` and `GET /transfers/{id}` and print each answer.

**Reason:** every app and agent reaches an import through the server, so the command line has no import of its own to keep in step.

**Tests:** `cli/transfers.test.ts › starts an import with a body, shows its preview, confirms it and reads its report`.

### `cli/transfers-list`

When a caller runs `marfa transfers list`, the CLI MUST send `GET /transfers` and print each open transfer, or the answer as it is under `--json`.

**Tests:** `cli/transfers.test.ts › lists the open transfers, as a table and as JSON`.

### `cli/transfers-cancel`

When a caller runs `marfa transfers cancel` with the id of a previewed transfer, the CLI MUST send `POST /transfers/{id}/cancel` and print the transfer.

**Tests:** `cli/transfers.test.ts › cancels a previewed import and saves nothing`.

### `cli/transfers-json-answer`

Where `--json` is given, when a caller runs `marfa transfers start`, `show`, `list`, `confirm` or `cancel`, the CLI MUST print the answer of the API as JSON.

**Reason:** an app or an agent reads the transfer's phase, preview and report from the one answer the server gave.

**Tests:** `cli/transfers.test.ts › starts an import with a body, shows its preview, confirms it and reads its report`, `› lists the open transfers, as a table and as JSON`, `› prints a transfer as a table of keys and values, and as the API answered it under --json`.

### `cli/transfers-table-answer`

Where `--json` is not given, when a caller runs `marfa transfers start`, `show`, `confirm` or `cancel`, the CLI MUST print the transfer as a table of keys and values, one line for each key, with a key inside another written as the outer key and the inner one joined by a dot, and an entry of a list of objects written with its place in square brackets after the list's key.

**Tests:** `cli/transfers.test.ts › prints a transfer as a table of keys and values, and as the API answered it under --json`.

### `cli/transfers-list-table`

Where `--json` is not given, when a caller runs `marfa transfers list` and a transfer is open, the CLI MUST print a table with the columns id, kind, phase, holder, yours, created and updated and a row for each open transfer.

**Tests:** `cli/transfers.test.ts › lists the open transfers, as a table and as JSON`, `› says no transfers are open when none is, and prints a row for each one that is`.

### `cli/transfers-list-none`

Where `--json` is not given, when a caller runs `marfa transfers list` and no transfer is open, the CLI MUST print `no transfers are open`.

**Tests:** `cli/transfers.test.ts › says no transfers are open when none is, and prints a row for each one that is`.

### `cli/transfers-file`

When a caller runs `marfa transfers file` with the id of a completed export, the CLI MUST send `GET /transfers/{id}/file` and write the file's bytes to the path of `--output`, or to standard output when there is none.

**Reason:** an export's file is served through its transfer, so the command line reaches it by the transfer's id.

**Tests:** `cli/transfers.test.ts › starts an export, then writes its file to a path, or to standard output, and leaves no file for a refusal`.

### `cli/transfers-file-stdout-whole`

When `marfa transfers file` is given no `--output`, the CLI MUST write nothing to standard output until the whole file has arrived and holds exactly the export's `size_bytes`.

**Reason:** standard output cannot be taken back, so a pipe would read half an export as the whole.

**Tests:** `cli/transfer-failures.test.ts › writes nothing to standard output for a file of a finished export until the whole file has arrived`.

### `cli/transfers-file-refused`

If the server refuses `GET /transfers/{id}/file`, then the CLI MUST leave no file at the path of `--output`.

**Reason:** a file moved into place only when whole is never mistaken for an export.

**Tests:** `cli/transfers.test.ts › starts an export, then writes its file to a path, or to standard output, and leaves no file for a refusal`.

### `cli/transfers-file-stdout-only`

When `marfa transfers file` is given no `--output`, the CLI MUST print nothing to standard output but the file's bytes, with or without `--json`.

**Reason:** a report beside the bytes would corrupt the file a pipe reads.

**Tests:** `cli/transfers.test.ts › starts an export, then writes its file to a path, or to standard output, and leaves no file for a refusal`.

### `cli/transfers-file-path-json`

Where `--json` is given, when `marfa transfers file` writes the file to the path of `--output`, the CLI MUST print an object with the transfer's `id`, the `path`, the file's `size_bytes` and its `mime_type`.

**Tests:** `cli/transfers.test.ts › starts an export, then writes its file to a path, or to standard output, and leaves no file for a refusal`.

### `cli/transfers-file-path-text`

Where `--json` is not given, when `marfa transfers file` writes the file to the path of `--output`, the CLI MUST print one line with the byte count, the file's media type and the path.

**Tests:** `cli/transfers.test.ts › starts an export, then writes its file to a path, or to standard output, and leaves no file for a refusal`.
