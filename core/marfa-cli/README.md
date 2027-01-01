# The `marfa` command line

`marfa` is Marfa from the command line: every operation of one instance, a working copy of a slice of it under `marfa device`, and folders that hold a slice as files under `marfa folders`.

- **Commands, options and exit codes:** `marfa --help`, and the same text in [COMMANDS.md](COMMANDS.md), which is generated from it. `marfa operations` maps each published operation to its command, but `GET /oauth/authorize`, which an app opens in a person's browser.
- **What the binary does:** the contract states it, in `conformance/spec/cli.md` (requests, profiles, credentials, output and telemetry), `device.md` (the working copy), `queue-and-verdicts.md` (the queue and its drain) and the `folder-` chapters (folders, the watch and syncing from login).
- **What it sends to a collector:** [core/TELEMETRY.md](../TELEMETRY.md).
- **What a program on the machine can read:** the [record of folder watches](FOLDER-WATCH-RECORD.md), and the server's [folder health reports](FOLDER-HEALTH.md).

This page holds the rest: the limits and timings the contract leaves to the binary, and how to run it unattended.

## Run it unattended

An agent, a script or a test runs `marfa` with no keychain prompt and no person at the screen.

- Set both `MARFA_API_URL` and `MARFA_API_KEY`. A command then reads and writes no keychain.
- Or set `MARFA_NO_KEYCHAIN=1` (also `true`, `yes` or `on`), or pass `--no-keychain`, to turn the keychain off for the run. `keys keep`, `keys forget`, `login` and `logout` then refuse with a usage error that says how to pass a key instead.
- Let a secrets manager supply the variables, as in `op run -- marfa items list` or `infisical run -- marfa items list`, or name a profile whose `key_command` prints the key.
- On macOS, `MARFA_KEYCHAIN` names a keychain file to use instead of the person's, and refuses every prompt.
- `MARFA_AUTOSTART_ROOT` names a directory that stands in for the home directory for `folders autostart`: the agent is written below it, and the command runs the `launchctl` or `systemctl` in its `bin`, never the system's. The device fixtures use it with a fake service manager, so no test installs a login agent.

## Check a folder of type definitions

Run `marfa types check FOLDER` locally or in CI to validate item type definitions using the server's registration rules. The command needs no server, key or keychain and sends no requests.

- **What it reads:** each `*.json` file directly in the folder, as the body `marfa types register --file` sends. The definition is an item type. If its `id` is a string, including an empty string, its file name must be exactly `<id>.json`. The CLI skips the name check when `id` is missing or has another type. The CLI skips subfolders and files whose name starts with a dot. It also reads file names ending in `.JSON` and applies the same name check.
- **Guidance:** the entry named exactly `<id>.md` beside `<id>.json` is the type's `guidance`, read by the code `marfa types register --file` uses (a regular file or a link to one, UTF-8, no byte-order mark, trailing whitespace removed) and judged with the registration's rules, so guidance over 1,000 characters or on an `app.*` type is refused as a server refuses it. `<id>.MD` is not that entry, on any file system. The pair is named by the definition's file name, not its `id`. The command judges the pair in one order: an `<id>.md` that cannot be read (`guidance_file_unreadable`, including a folder or a link to nothing), then a definition that also names `guidance` (`guidance_named_twice`, even if the file is empty), then white space only with no `guidance` in the definition, which means none. A `.md` file whose name before `.md` is a well-formed type identifier and that has no `.json` file of that name beside it is refused as guidance for no type; any other `.md` file, such as a `README.md`, is left alone. A `.md` file beside a `.json` file that cannot be read or parsed is reported in that file's `context`.
- **What it judges against:** the types the build ships and the folder's own types that passed, each type after the folder types it names: its `parent` and each type a table column names in `type_constraints`, except a type that names itself and the types in a loop. A type that names a type that is neither shipped nor in the folder is judged with it absent, even where an instance holds a type of that name. A file refused for any reason, its name included, supplies no type to the others, so a type that names it gets the answer a server gives for an absent type. Types that name one another in a loop cannot be registered in any order, so each is judged with the others absent, which is the answer a server gives whichever of them it is given first.
- **What it reports:** every problem in every file, each with the file, the path in the definition and the code and message a server gives for that file. The codes `file_unreadable`, `file_name_mismatch`, `guidance_file_unreadable`, `guidance_named_twice` and `guidance_file_without_definition` are the command's own, and come first. A type that names an absent type also gets a `context` line beside the server's answer: that the type is not shipped or in the folder, that it was refused in the folder, or the loop the type is in.
- **Exit codes** are 0 when every file passes the folder's checks and a server would register it, 1 when any file fails, no type files are found, or the folder cannot be listed, and 2 when the path does not resolve to a folder. With `--json`, a completed check of one or more files writes `{ok, checked, refused, files}` to standard output. A refusal also writes the standard JSON error envelope to standard error.
- **What it cannot judge:** a server also decides from what an instance holds. The command does not check that the type's `id` is free (`409 type_exists`), that the key may register it (`403 forbidden`, `403 type_not_permitted`, the `metadata.types:write` and `schema.write` permissions and the key's type map), that the key reaches the `parent` when it is not a platform type, or that the body is within the instance's request-size setting.

## Plugins

`marfa plugins install` takes a plugin's name, a `.plugin.json` bundle or a source folder, and sends the bundle to `POST /plugins`.

- **By name:** the command reads from the release that `MARFA_PLUGINS_URL` names, or from `https://github.com/withmarfa/plugins/releases/latest/download` when it is unset or empty. It first finds the release's tag: the address's last part when that is `v` and a version, such as `.../releases/download/v0.0.42`, or else the one redirect its `plugins.json` answers, as `latest` does on GitHub. It then reads `plugins.json`, `attestation.sigstore.json` and the plugin's bundle from that tag, so a release published during the install changes nothing. It names each address on standard error, sends no key, cookie or query, and follows up to five redirects for each file.
- **`--host`:** the CLI finds the one connector host the ID or name stands for before it sends the bundle, so a word that names none, or two, installs nothing. If the assignment then fails, the plugin stays installed and the error gives the `marfa plugins assign` command that finishes.
- **Who built it:** `attestation.sigstore.json` is the Sigstore bundle GitHub records when the plugins release workflow attests its files. The command checks it against the Sigstore trust root it carries, fetching nothing from Sigstore, and installs only when it proves that `.github/workflows/release.yml` of `withmarfa/plugins`, run for that tag, made `plugins.json` and the bundle with the SHA-256 of the bytes read. Every release address is held to this, `MARFA_PLUGINS_URL` included. A release with no tag, no proof (plugins releases `v0.0.13` to `v0.0.41` have none) or a proof that does not hold is refused with `plugins_unproven` (exit 1). A proof that names a Sigstore key this `marfa` does not know, or is in a newer format than it reads, gets the same code, and the refusal says to update `marfa`, because a newer one may be able to check it. A proof file larger than 128 KiB (131,072 bytes) is refused before it is read. Two refusals say how to download the bundle and install it by its path, unchecked: a release tagged exactly `v0.0.13` to `v0.0.41` that has no proof, and a release served from outside `https://github.com/withmarfa/plugins/`, such as a fork's, whose proof holds but shows another repository made it. Any other release with no proof or with a proof that does not hold, one on the plugins repository's own address included, may have been altered, and the refusal says so. A file that cannot be read is `plugins_unreachable` (exit 3), the proof included unless the release answers `404` for it. Either way nothing is sent to your server.
- **A name means the release:** an argument written as a plugin's name means the release, whatever the working folder holds. Give a local file or folder of that name as a path, such as `./tickets`; the command says so on standard error when it finds one beside it.
- **From a file or folder:** the CLI reads the bundle locally and sends it to your server. For a folder, it builds the same bundle as `marfa plugins bundle`, at `--version` or `0.0.0`, and prints the bundle's SHA-256 on standard error.
- **Fingerprint:** a new install or update records the SHA-256 of the file, the downloaded release bundle, or the bundle built from the folder. Submitting the installed version returns the fingerprint from its original install or last update.
- **`marfa plugins check`, `bundle` and `index`** need no server, key or keychain. `check` judges a source folder as installing would, with the roots a plugin may not use refused and `common.*` taken; `marfa types check` keeps judging a folder as `POST /types` does. A release builds each bundle with `bundle --version <tag>` and lists them with `index`.

## The connector host on this computer

`marfa hosts install` sets up `marfa-connector-host` on the computer it runs on, for the Marfa it is signed in to. The contract has the rules, in `conformance/spec/cli.md` under "Setting up the connector host on this computer".

- **Order:** it reads the program's status, checks that this computer can run the host, and reads and proves the release before it makes anything. Then it makes the host, runs the release's `install-host.sh` and waits until the server hears from the host.
- **The one-time link** reaches the installer as its first argument, which is the only way the installer takes it, so other programs on the computer can read it in the process list while the installer runs. It works once, and the installer uses it within that run.
- **`connector-host-setup`,** beside `profiles.toml`, is the lock that keeps two set-ups apart. While one runs, it also holds the ID of the host that it made, so that the next run can remove a host that a killed run left.
- **Your terminal** isn't the installer's: it runs in a process group of its own with no input, and Ctrl-C stops it and then removes the host.

## Limits and timings

| What                                                                   | Limit                                                                                                                                                              |
| ---------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| An answer to begin, and then to be read                                | 90 seconds each, which an operation that works before it answers needs                                                                                             |
| The connector host's installer                                         | 15 minutes, and then 60 seconds for the server to hear from the host; `marfa-connector-host uninstall` has 3 minutes                                               |
| An answer from a command that waits for the server to finish work      | No limit while the connection holds: `blobs upload` with a web address, and `backups run`, `backups restore` and `backups folder adopt`                            |
| Renewing a kept sign-in | 90 seconds in all; Ctrl-C, `SIGTERM` or `SIGHUP` waits for it and says so, and a second one ends the command at once |
| The system's check of a server's certificate, on a Mac | Given up after the connection's own limit, 10 seconds at most, as a server that can't be reached; while four given up still wait, a new connection fails at once |
| A write a drain sends with an `Idempotency-Key`                        | 5 minutes in all, from connecting to the end of the answer; a write left unanswered is counted as a failed connection                                              |
| A streamed answer, such as `events`                                    | Fails after 45 seconds of silence                                                                                                                                  |
| `marfa docs`                                                           | 10 seconds to connect, then 30 seconds each for the answer to begin and to be read                                                                                 |
| A profile's `key_command`                                              | 60 seconds; a refusal quotes the last line of its standard error, up to 200 characters                                                                             |
| A command that works a folder another process holds                    | Asks it to let go and waits up to 10 seconds, then is refused with `reading_handle`                                                                                |
| A watch that let a folder go                                           | Tries to take it back every second                                                                                                                                 |
| A `folders watch` pass that has not finished after Ctrl-C or `SIGTERM` | Left behind after 2 seconds, and the watch ends; what it had not finished stays queued or on disk                                                                  |
| `folders watch` with no directory: the registry                        | Read again every 2 seconds                                                                                                                                         |
| A listed folder that cannot be opened                                  | Tried again every 5 seconds                                                                                                                                        |
| Listed folders whose directories cannot be found                       | Reported together once the set has stayed the same for 2 seconds; each looked for again after 5 seconds, then at a wait that doubles up to 5 minutes               |
| A command at a terminal, for the person to answer macOS about the folder it set up | Waits up to 2 minutes; Ctrl-C ends the wait and the command still exits 0                                                                                          |
| A command on a directory macOS may be asking about                                 | Refused after 30 seconds                                                                                                                                           |
| A folder whose watch ended                                             | Tried again after 60 seconds                                                                                                                                       |
| A folder whose server answers as another Marfa instance                | Not watched; tried again once its key, its server or its `.marfa/folder.yaml` changes, or once an hourly read of the server's root finds the folder's own instance |
| A watch's passes that keep failing                                     | Spaced by a wait that starts at 1 second and doubles up to 5 minutes; a change on disk, a server change or the server answering again ends the wait                |
| The watch's log                                                        | Checked for size every 10 seconds                                                                                                                                  |
| A server that `marfa server run` stops                                 | Killed after 15 seconds if it has not ended, and the run's log says so                                                                                             |
| A `marfa server run` that finds another run of its install             | Waits up to 30 seconds for it to end; if it has not, starts no server and ends for the service manager to start it again                                           |
| A program that the launcher stops, on a Mac                            | Killed after 20 seconds if it has not ended; launchd gives the two of them 25 seconds                                                                              |
| A server that its stopped service left running, on a Mac               | Asked once to end by `marfa server stop`, or by a start, a restart or an upgrade before it starts another; named by its process ID after 15 seconds (exit 3)                |

## The launcher, on a Mac

launchd starts every native install of the account, and the folder watch, by one copy of `marfa`, at `~/Library/Application Support/Marfa/marfa`, as `cli.md` states under "The program launchd starts". That is the `marfa` macOS names when it asks about a disk or a folder, and in System Settings, whichever release runs.

- **A copy, never a link:** macOS names a running program by the newest of its hard links, so a second link to the file would change what it asks about.
- **When it is made again:** each command that starts an agent asks the launcher to run a program and end with that program's status. A launcher that gives another answer, or cannot run, is replaced. One that only takes long to answer is kept. A new copy is asked before it takes the launcher's place, and where it cannot run, the command leaves the launcher as it was and fails with the reason.
- **A launcher that is killed:** the program it started stays in its process group, and launchd sends `SIGTERM` to what is left of that group.
- **An agent from an earlier build** starts by the launcher from the next command that writes it: `marfa server install`, `start` or `upgrade`, or `marfa folders autostart on`.

## Syncing folders from login

`marfa folders autostart on`, `off` and `status` manage the agent that runs `folders watch` at login, as `folder-setup.md` states. These details are the binary's own:

- **Restart:** the launchd agent sets `KeepAlive` with `SuccessfulExit` false and `ThrottleInterval` 30; the systemd unit sets `Restart=on-failure` and `RestartSec=30`.
- **A failed `on`:** an `on` that failed before the service manager took the new agent is taken up by the next `on`. launchd's old agent is unloaded before the file changes, and systemd's `NeedDaemonReload` shows a unit whose file changed since it was read. A watch that began before the launcher was last replaced is started again.
- **A busy watch:** a watch that starts more than 60 passes within a minute writes one line to its log saying how many, at most once a minute. A folder at rest starts almost none.
- **A stopped watch:** when Ctrl-C or `SIGTERM` stops the watch, the last line it writes to its log names the signal and the time in UTC, and the process that sent the signal where the system reports one, as `2026-10-29T12:00:00Z folders watch stopped by SIGTERM, sent by process 4821`. A stop at the `--for` limit writes none.
- **An agent from an earlier build:** `status` says when the installed agent differs from what `on` writes now, and that running `on` again with the same options replaces it. `--json` reports it as `outdated`.
- **Another program:** a menu-bar app or any other program reads the [record of folder watches](FOLDER-WATCH-RECORD.md) and turns syncing from login on or off with this command, rather than running a second watch.
